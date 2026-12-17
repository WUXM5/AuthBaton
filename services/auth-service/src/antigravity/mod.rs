//! Antigravity desktop (2.38): accounts, hot switch, quota, banked resets, relay and warm-up.
//!
//! The desktop app keeps one sign-in in the login keychain (`login`), shared with the agy CLI. Its
//! language server takes a new one on its own on the next `HasAuthToken`, so a switch is: keep the
//! sign-in there now, write the target's, call `HasAuthToken` once (seen 12-07). The agy CLI is not
//! supported: it keeps the sign-in it started with and writes it back on renewal, so nothing is
//! switched while one runs.
//!
//! AuthBaton never sends a request to Google with an Antigravity sign-in itself (Antigravity's terms
//! forbid using its OAuth outside its own clients). Quota, banked resets, sign-in and warm-up go
//! through the desktop's own language server, or a private copy of it signed in to one account
//! (`system::Isolated`). One copy reads every other account in turn.
//!
//! Long work runs in one worker thread at a time; a sign-in, which waits for the person, has its own.
//! The window sees progress through the snapshot. Nothing here returns or logs a credential.
pub mod cloud;
pub mod external;
#[cfg(test)]
mod live_tests;
pub mod login;
pub mod relay;
pub mod store;
pub mod summary;
pub mod system;
#[cfg(test)]
mod tests;

use crate::automation::{Action, Order};
use crate::habit::{self, Auto, Habits, Snap, Span};
use crate::platform::{self, Platform, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::{Account, Claim, Latch, Plan, State, WarmMode};
use summary::Summary;
use system::{EXPIRED, Endpoint, Isolated, System};

/// How often the keychain, the desktop and agy are looked at.
const LOOK: u64 = 15;
/// Quota of the signed-in account; near its line with the relay on; the others; after a failure.
const QUOTA_CURRENT: u64 = 300;
const QUOTA_NEAR: u64 = 30;
const QUOTA_OTHER: u64 = 600;
const QUOTA_RETRY: u64 = 120;
/// Points above the line at which the signed-in account counts as near it.
const NEAR: f64 = 10.0;
/// A reset whose outcome stays unknown is sent again with the same request ID this many times.
pub const CLAIM_ATTEMPTS: u8 = 3;
/// A drag keeps the person's order this long (as Claude's).
const HOLD: u64 = 10 * 3600;
/// A window a warm-up started runs at least this long (`crate::warmup`'s rule).
const SHORTEST: u64 = 5 * 3600 - 600 - 120;
const SHORT: Duration = Duration::from_secs(30);
const TAKE: Duration = Duration::from_secs(10);
const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);
const WARM_WAIT: Duration = Duration::from_secs(90);
const WARM_POLL: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(3)
};
const WARM_PROMPT: &str = "Reply with the single word: ready";
const AGY: &str = "agy 正在运行：它会把旧登录写回去。先退出 agy 再换号";
const AGY_LEAVE: &str = "agy 正在运行：它会把旧登录写回去。先退出 agy，再让桌面离开这个账号";
const AGY_SIGN_IN: &str = "agy 正在运行：它会把旧登录写回去。先退出 agy，再重新登录这个账号";
const EXTERNAL_ONLY_RESET: &str = "这个外部账号只能用重置卡；要换上，先把它改成「可换上本机」";
const RECORDS_SHOWN: usize = 20;

/// One action from the window (`accounts.antigravity`).
pub struct Command<'a> {
    pub action: &'a str,
    pub account: Option<&'a str>,
    pub label: Option<&'a str>,
    pub enabled: Option<bool>,
    pub auto: Option<bool>,
    pub hour: Option<u8>,
    pub ids: Option<&'a [String]>,
    pub rule: Option<RuleInput>,
    pub reset_id: Option<&'a str>,
    pub drag: bool,
    pub confirm: bool,
}

/// An account's relay rule as the window sends it, whole.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleInput {
    pub participate: bool,
    pub order: Order,
    pub below: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    Person,
    Auto,
}

#[derive(Clone, Debug, PartialEq)]
enum Job {
    Quota(Vec<String>),
    LeaveRelay(String),
    Switch {
        to: String,
        by: By,
    },
    Import,
    Claim {
        account: String,
        reset: String,
        trigger: String,
    },
    Warm {
        account: String,
        groups: Vec<String>,
        by: By,
        span: Option<Span>,
    },
    /// A pass over the personal cloud (`cloud::round`); the person's 同步到云端 and 从认证中心移除.
    CloudSync,
    CloudPut(String),
    CloudRemove(String),
    /// A pass over the external sources' accounts (`external::round`).
    External,
    /// 移除: the account and its sign-in; the desktop signed in with it signs out.
    Remove(String),
}

/// How the desktop leaves an account that goes while it is signed in with it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leave {
    /// To the next account it may use; signed out when there is none.
    Next,
    Out,
}

/// Who the shared sign-in belongs to.
#[derive(Clone, Debug, PartialEq)]
enum Signed {
    Out,
    Known(String),
    /// A sign-in no account here has; its email when it names one.
    Unknown(Option<String>),
    Unreadable,
}

#[derive(Clone, Debug)]
struct Look {
    installed: bool,
    desktop: Option<Endpoint>,
    agy: bool,
    signed: Signed,
}

#[derive(Clone)]
struct Quota {
    summary: Summary,
    checked_at: u64,
}

#[derive(Clone)]
struct Operation {
    kind: &'static str,
    account: Option<String>,
    running: bool,
    ok: Option<bool>,
    message: Option<String>,
    active_turns: Option<usize>,
    /// Signing in: the page the person opens.
    login_url: Option<String>,
}

#[derive(Default)]
struct Live {
    look: Option<Look>,
    /// The keychain value last looked at, hashed, so an unchanged one is not compared again.
    seen: Option<[u8; 32]>,
    quota: HashMap<String, Quota>,
    errors: HashMap<String, String>,
    due: HashMap<String, u64>,
    operation: Option<Operation>,
    board: HashMap<String, Auto>,
    relay_after: u64,
    claim_after: u64,
    /// Cards an automatic rule already tried this run.
    tried: HashSet<String>,
    notice: Option<&'static str>,
    /// Accounts whose sign-in was saved since the last cloud round looked; all of them at start.
    dirty: HashSet<String>,
    /// The directory read the last cloud round went by.
    cloud_seen: Option<u64>,
    /// Cloud accounts that could not be taken, at the version tried.
    passed: HashMap<String, u64>,
    /// External accounts whose sign-in the source did not give: the version tried, and until when
    /// it is not asked for again; and why.
    external_passed: HashMap<String, (u64, u64)>,
    external_errors: HashMap<String, String>,
}

struct Shared {
    root: PathBuf,
    system: Box<dyn System>,
    state: Mutex<State>,
    live: Mutex<Live>,
    stop: AtomicBool,
    cancel: AtomicBool,
    /// The personal cloud while this Mac is paired with one.
    cloud: Mutex<Option<cloud::Link>>,
    /// The external sources' Antigravity accounts; `None` until the service first said.
    external: Mutex<Option<external::Link>>,
    /// Held while a look reads the shared sign-in and while a switch or a sign-out replaces it, so a
    /// look never stores what one of them replaced.
    signing: Mutex<()>,
}

pub struct Runtime {
    shared: Option<Arc<Shared>>,
    look: Option<JoinHandle<()>>,
    work: Option<JoinHandle<()>>,
    login: Option<JoinHandle<()>>,
    pending: Option<Job>,
    next_look: u64,
    next_cloud: u64,
    next_external: u64,
}

impl Runtime {
    /// Inert: tests and a service whose Antigravity file could not be read.
    pub fn off() -> Runtime {
        Runtime {
            shared: None,
            look: None,
            work: None,
            login: None,
            pending: None,
            next_look: 0,
            next_cloud: 0,
            next_external: 0,
        }
    }

    pub fn start(root: &Path, home: &Path, platform: Platform) -> Runtime {
        let runs = root.join("antigravity").join("runs");
        // Private servers a stopped service left; they may hold a copy of a sign-in.
        let _ = std::fs::remove_dir_all(&runs);
        Runtime::with(
            root,
            Box::new(system::Mac {
                platform,
                home: home.to_path_buf(),
                runs,
            }),
        )
    }

    fn with(root: &Path, system: Box<dyn System>) -> Runtime {
        let Ok(state) = store::load(root) else {
            return Runtime::off();
        };
        let live = Live {
            dirty: state.accounts.iter().map(|a| a.id.clone()).collect(),
            ..Live::default()
        };
        Runtime {
            shared: Some(Arc::new(Shared {
                root: root.to_path_buf(),
                system,
                state: Mutex::new(state),
                live: Mutex::new(live),
                stop: AtomicBool::new(false),
                cancel: AtomicBool::new(false),
                cloud: Mutex::new(None),
                external: Mutex::new(None),
                signing: Mutex::new(()),
            })),
            ..Runtime::off()
        }
    }

    pub fn tick(&mut self, now: u64, habits: impl FnOnce() -> Habits) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        for slot in [&mut self.look, &mut self.work, &mut self.login] {
            if slot.as_ref().is_some_and(JoinHandle::is_finished) {
                let _ = slot.take().map(JoinHandle::join);
            }
        }
        if self.look.is_none() && now >= self.next_look {
            self.next_look = now + LOOK;
            let worker = shared.clone();
            self.look = Some(std::thread::spawn(move || look(&worker)));
        }
        if self.work.is_some() {
            return;
        }
        let job = match self.pending.take() {
            Some(job) => Some(job),
            None if now >= self.next_cloud && cloud::due(&shared) => {
                self.next_cloud = now + cloud::EVERY;
                Some(Job::CloudSync)
            }
            None if now >= self.next_external && external::due(&shared, now) => {
                self.next_external = now + external::EVERY;
                Some(Job::External)
            }
            None => plan(&shared, now, habits),
        };
        if let Some(job) = job {
            let worker = shared.clone();
            self.work = Some(std::thread::spawn(move || run(&worker, job, now)));
        }
    }

    pub fn stop(&mut self) {
        let Some(shared) = &self.shared else {
            return;
        };
        shared.stop.store(true, Ordering::Release);
        shared.cancel.store(true, Ordering::Release);
        for handle in [self.look.take(), self.work.take(), self.login.take()]
            .into_iter()
            .flatten()
        {
            let _ = handle.join();
        }
    }

    /// The personal cloud as the service's last directory read saw it; `None` once unpaired.
    pub fn set_cloud(&self, link: Option<cloud::Link>, now: u64) {
        let Some(shared) = &self.shared else {
            return;
        };
        let off = link.is_none();
        *shared.cloud.lock().unwrap() = link;
        if off {
            cloud::leave(shared, now);
        }
    }

    /// The external sources' Antigravity accounts as the service last read them; replaced only when
    /// they changed.
    pub fn set_external(&self, entries: Vec<external::Entry>, fetch: external::Fetch) {
        let Some(shared) = &self.shared else {
            return;
        };
        let mut link = shared.external.lock().unwrap();
        if link.as_ref().is_none_or(|l| l.entries != entries) {
            *link = Some(external::Link { entries, fetch });
        }
    }

    /// The source and account an Antigravity account here came from, as `<source>:<account_ref>`.
    pub fn external_key(&self, id: &str) -> Option<String> {
        let state = self.shared.as_ref()?.state.lock().unwrap();
        state.account(id).ok()?.external.as_ref().map(|x| x.key())
    }

    /// Whether lowering the external account `key` moves something the person sees: the desktop is
    /// signed in with it, or the relay goes through it.
    pub fn external_in_use(&self, key: &str) -> bool {
        let Some(shared) = &self.shared else {
            return false;
        };
        let held = current(shared);
        let state = shared.state.lock().unwrap();
        state.accounts.iter().any(|a| {
            a.external.as_ref().is_some_and(|x| x.key() == key)
                && (a.rule.participate || held.as_deref() == Some(a.id.as_str()))
        })
    }

    /// When the directory read the cloud link went by started.
    pub fn cloud_checked(&self) -> Option<u64> {
        let shared = self.shared.as_ref()?;
        let link = shared.cloud.lock().unwrap();
        link.as_ref().map(|l| l.checked_at)
    }

    /// The managed account the desktop is signed in with, from the last look (usage attribution).
    pub fn current_account(&self) -> Option<String> {
        current(self.shared.as_ref()?)
    }

    pub fn busy(&self) -> bool {
        self.work.is_some() || self.pending.is_some() || self.login.is_some()
    }

    pub fn command(&mut self, command: Command<'_>, now: u64) -> Result<()> {
        let shared = self.shared.clone().ok_or("Antigravity 账号没有启动")?;
        let id = || command.account.ok_or("缺少 Antigravity 账号");
        match command.action {
            "import" => self.queue(&shared, Job::Import, "import", None)?,
            "login" => self.start_login(&shared, now)?,
            "login_cancel" => shared.cancel.store(true, Ordering::Release),
            "switch" => {
                confirmed(command.confirm)?;
                let id = id()?;
                let account = shared.state.lock().unwrap().account(id)?.clone();
                if account.needs_login {
                    return Err("这个账号的登录已失效，请先重新登录");
                }
                if !account.switchable() {
                    return Err(EXTERNAL_ONLY_RESET);
                }
                self.queue(
                    &shared,
                    Job::Switch {
                        to: id.into(),
                        by: By::Person,
                    },
                    "switch",
                    Some(id),
                )?
            }
            "refresh" => {
                let ids: Vec<String> = {
                    let state = shared.state.lock().unwrap();
                    match command.account {
                        Some(id) => vec![state.account(id)?.id.clone()],
                        None => state.accounts.iter().map(|a| a.id.clone()).collect(),
                    }
                };
                if ids.is_empty() {
                    return Err("还没有 Antigravity 账号");
                }
                self.queue(&shared, Job::Quota(ids), "refresh", command.account)?
            }
            "claim" => {
                confirmed(command.confirm)?;
                let id = id()?;
                let reset = command.reset_id.ok_or("缺少重置卡")?;
                let usable = shared.live.lock().unwrap().quota.get(id).is_some_and(|q| {
                    q.summary
                        .resets
                        .iter()
                        .any(|r| r.id == reset && r.claimable && r.count > 0)
                });
                if !usable {
                    return Err("这张重置卡现在不能用，请先刷新额度");
                }
                self.queue(
                    &shared,
                    Job::Claim {
                        account: id.into(),
                        reset: reset.into(),
                        trigger: "person".into(),
                    },
                    "claim",
                    Some(id),
                )?
            }
            "warm" => {
                let id = id()?;
                shared.state.lock().unwrap().account(id)?;
                let groups = shared
                    .live
                    .lock()
                    .unwrap()
                    .quota
                    .get(id)
                    .map(|q| five_groups(&q.summary))
                    .unwrap_or_default();
                if groups.is_empty() {
                    return Err("这个账号没有 5 小时额度，或还没查到额度");
                }
                self.queue(
                    &shared,
                    Job::Warm {
                        account: id.into(),
                        groups,
                        by: By::Person,
                        span: None,
                    },
                    "warm",
                    Some(id),
                )?
            }
            "remove" => {
                confirmed(command.confirm)?;
                let id = id()?;
                {
                    let state = shared.state.lock().unwrap();
                    let account = state.account(id)?;
                    if state.claims.iter().any(|c| c.account == id) {
                        return Err("这个账号有一张重置卡还没确认结果，确认后再移除");
                    }
                    // It would come back from the cloud; there it goes with 从认证中心移除.
                    if account.cloud.is_some() {
                        return Err("这个账号同步在个人云端，请用「从认证中心移除」");
                    }
                    if account.external.is_some() {
                        return Err(
                            "这个账号来自外部来源：把它改成「只看」，这台 Mac 上的这份就会删掉",
                        );
                    }
                }
                self.leaving(&shared, id)?;
                self.queue(&shared, Job::Remove(id.into()), "remove", Some(id))?
            }
            "cloud_put" | "cloud_remove" => {
                confirmed(command.confirm)?;
                let id = id()?;
                let account = shared.state.lock().unwrap().account(id)?.clone();
                if account.external.is_some() {
                    return Err("外部来源的账号不和个人云端同步");
                }
                if command.action == "cloud_remove" {
                    self.leaving(&shared, id)?;
                }
                if shared.cloud.lock().unwrap().is_none() {
                    return Err("个人云端还没读到账号列表，请稍后再试");
                }
                let (job, kind) = if command.action == "cloud_put" {
                    (Job::CloudPut(id.into()), "cloud_put")
                } else {
                    (Job::CloudRemove(id.into()), "cloud_remove")
                };
                self.queue(&shared, job, kind, Some(id))?
            }
            "rule" if command.rule.is_some_and(|r| !r.participate) => {
                let id = id()?;
                let state = shared.state.lock().unwrap();
                let leaving = state.relay.enabled && state.account(id)?.rule.participate;
                drop(state);
                if leaving {
                    self.queue(&shared, Job::LeaveRelay(id.into()), "leave_relay", Some(id))?;
                } else {
                    edit(&shared, &command, now)?;
                }
            }
            "dismiss" => {
                let mut live = shared.live.lock().unwrap();
                if live.operation.as_ref().is_some_and(|o| !o.running) {
                    live.operation = None;
                }
            }
            _ => edit(&shared, &command, now)?,
        }
        Ok(())
    }

    /// The desktop can leave `id` now: it is not signed in with it, or agy is not running.
    fn leaving(&self, shared: &Shared, id: &str) -> Result<()> {
        let live = shared.live.lock().unwrap();
        match live.look.as_ref() {
            Some(look) if look.agy && look.signed == Signed::Known(id.into()) => Err(AGY_LEAVE),
            _ => Ok(()),
        }
    }

    /// One person's job at a time; it waits for a background round to end.
    fn queue(
        &mut self,
        shared: &Shared,
        job: Job,
        kind: &'static str,
        account: Option<&str>,
    ) -> Result<()> {
        let mut live = shared.live.lock().unwrap();
        if self.pending.is_some() || live.operation.as_ref().is_some_and(|o| o.running) {
            return Err("上一项 Antigravity 操作还没完成");
        }
        live.operation = Some(Operation {
            kind,
            active_turns: None,
            account: account.map(str::to_string),
            running: true,
            ok: None,
            message: None,
            login_url: None,
        });
        self.pending = Some(job);
        Ok(())
    }

    fn start_login(&mut self, shared: &Arc<Shared>, now: u64) -> Result<()> {
        if self.login.is_some() {
            return Err("上一次登录还没结束");
        }
        if !shared.system.installed() {
            return Err("这台 Mac 上没有 Antigravity 桌面版");
        }
        shared.cancel.store(false, Ordering::Release);
        {
            let mut live = shared.live.lock().unwrap();
            if live.operation.as_ref().is_some_and(|o| o.running) {
                return Err("上一项 Antigravity 操作还没完成");
            }
            live.operation = Some(Operation {
                kind: "login",
                active_turns: None,
                account: None,
                running: true,
                ok: None,
                message: None,
                login_url: None,
            });
        }
        let worker = shared.clone();
        self.login = Some(std::thread::spawn(move || {
            let result = sign_in_new(&worker, now);
            let account = result.as_ref().ok().map(|(id, _)| id.clone());
            finish(
                &worker,
                "login",
                account.as_deref(),
                result.map(|(_, m)| m),
                now,
            );
        }));
        Ok(())
    }

    pub fn snapshot(&self, now: u64) -> Value {
        let Some(shared) = &self.shared else {
            return Value::Null;
        };
        let link = shared.external.lock().unwrap();
        let state = shared.state.lock().unwrap();
        let live = shared.live.lock().unwrap();
        let look = live.look.as_ref();
        let entry = |x: &store::External| {
            link.as_ref()
                .and_then(|l| l.entries.iter().find(|e| e.key() == x.key()))
        };
        let current = match look.map(|l| &l.signed) {
            Some(Signed::Known(id)) => Some(id.clone()),
            _ => None,
        };
        let queue = queue_ids(&state, &live, now);
        let next = current
            .as_deref()
            .map(|id| relay::next(id, &candidates(&state, &live, &queue), now));
        // The relay would switch from this account now, and has nowhere to: each other one is at
        // its line.
        let depleted = next == Some(relay::Next::Depleted)
            && state.relay.enabled
            && look.is_some_and(|l| !l.agy)
            && current
                .as_deref()
                .and_then(|id| state.account(id).ok())
                .is_some_and(|a| a.rule.participate && a.rule.order.switches());
        let next = match next {
            Some(relay::Next::To(id)) => Some(id),
            _ => None,
        };
        let accounts: Vec<Value> = state
            .accounts
            .iter()
            .map(|a| {
                let quota = live.quota.get(&a.id);
                json!({
                    "id": a.id,
                    "email": a.email,
                    "name": a.name,
                    "label": a.label(),
                    "added_at": a.added_at,
                    "current": current.as_deref() == Some(a.id.as_str()),
                    "needs_login": a.needs_login,
                    "rule": {"participate": a.rule.participate, "order": a.rule.order, "below": a.rule.below},
                    "latch": a.latch,
                    "quota": quota.map(|q| json!({
                        "checked_at": q.checked_at,
                        "groups": q.summary.groups,
                        "resets": q.summary.resets,
                    })),
                    "quota_error": live.errors.get(&a.id),
                    "warmup": warm_view(a, quota, live.board.get(&a.id), now),
                    "cloud": a.cloud.as_ref().map(|c| json!({"id": c.id, "origin": c.origin})),
                    "external": a.external.as_ref().map(|x| external::view(entry(x), x)),
                })
            })
            .collect();
        let unknown = match look.map(|l| &l.signed) {
            Some(Signed::Unknown(email)) => Some(email.clone().unwrap_or_default()),
            _ => None,
        };
        let operation = live.operation.as_ref().map(|o| {
            json!({"kind": o.kind, "account": o.account, "running": o.running, "ok": o.ok,
                   "message": o.message, "login_url": o.login_url, "active_turns":o.active_turns})
        });
        let records: Vec<Value> = state
            .records
            .iter()
            .rev()
            .take(RECORDS_SHOWN)
            .map(|r| json!({"at": r.at, "kind": r.kind, "account": r.account, "ok": r.ok, "message": r.message}))
            .collect();
        json!({
            "looked": look.is_some(),
            "installed": look.is_some_and(|l| l.installed),
            "desktop_running": look.is_some_and(|l| l.desktop.is_some()),
            "agy_running": look.is_some_and(|l| l.agy),
            "signed_out": look.is_some_and(|l| l.signed == Signed::Out),
            "unreadable": look.is_some_and(|l| l.signed == Signed::Unreadable),
            "current": current,
            // The group the relay, the queue's order and warm-up go by; the others are only shown.
            "main": relay::MAIN,
            "unknown_login": unknown,
            "accounts": accounts,
            // An external source's accounts no account here stands for.
            "external": external::rows(link.as_ref(), &state, &live),
            "relay": {
                "enabled": state.relay.enabled,
                "auto_order": state.relay.auto_order,
                "hold_until": state.relay.hold_until.filter(|t| *t > now),
                "queue": queue,
                "next": next,
                "depleted": depleted,
            },
            "operation": operation,
            "records": records,
            "busy": self.busy(),
            "notice": live.notice,
        })
    }
}

fn confirmed(confirm: bool) -> Result<()> {
    confirm.then_some(()).ok_or("需要确认")
}

/// The quick changes: they only touch the state file.
fn edit(shared: &Shared, command: &Command<'_>, now: u64) -> Result<()> {
    let mut state = shared.state.lock().unwrap();
    let id = command.account.ok_or("缺少 Antigravity 账号");
    match command.action {
        "rename" => {
            let name = command.label.map(str::trim).filter(|n| !n.is_empty());
            if name.is_some_and(|n| n.chars().count() > 64) {
                return Err("名称太长");
            }
            state.account_mut(id?)?.name = name.map(str::to_string);
        }
        "rule" => {
            let rule = command.rule.ok_or("缺少接力规则")?;
            if rule.below > 99 {
                return Err("见底线要在 0–99% 之间");
            }
            let account = state.account_mut(id?)?;
            if rule.participate && !account.switchable() {
                return Err(EXTERNAL_ONLY_RESET);
            }
            account.rule = store::Rule {
                participate: rule.participate,
                order: rule.order,
                below: rule.below,
            };
        }
        "relay" => {
            let on = command.enabled.ok_or("缺少自动接力开关")?;
            if on {
                confirmed(command.confirm)?;
            }
            state.relay.enabled = on;
        }
        "auto_order" => state.relay.auto_order = command.enabled.ok_or("缺少自动排序开关")?,
        "resume" => state.relay.hold_until = None,
        "order" => {
            let ids = command.ids.ok_or("缺少顺序")?;
            let mut sorted = ids.to_vec();
            sorted.sort();
            let mut have: Vec<String> = state.accounts.iter().map(|a| a.id.clone()).collect();
            have.sort();
            if sorted != have {
                return Err("顺序和账号对不上，请刷新后再试");
            }
            state
                .accounts
                .sort_by_key(|a| ids.iter().position(|i| *i == a.id));
            if command.drag {
                state.relay.hold_until = Some(now + HOLD);
            }
        }
        "warmup" => {
            let on = command.enabled.ok_or("缺少预热开关")?;
            let account = state.account_mut(id?)?;
            if on && !account.switchable() {
                return Err(EXTERNAL_ONLY_RESET);
            }
            account.warmup.mode = match (on, command.auto) {
                (false, _) => WarmMode::Off,
                (true, Some(true)) => WarmMode::Auto,
                (true, _) => {
                    let hour = command.hour.unwrap_or(account.warmup.hour);
                    if hour > 23 {
                        return Err("预热时间要在 0–23 点之间");
                    }
                    account.warmup.hour = hour;
                    WarmMode::Hour
                }
            };
        }
        _ => return Err("不支持的 Antigravity 操作"),
    }
    store::save(&shared.root, &state)
}

/// Reads the keychain, the desktop and agy.
fn look(shared: &Shared) {
    let _signing = shared.signing.lock().unwrap();
    let system = &*shared.system;
    let installed = system.installed();
    let desktop = system.desktop();
    let agy = system.agy_running();
    let signed = match system.read_login() {
        Ok(None) => Signed::Out,
        Err(_) => Signed::Unreadable,
        Ok(Some(raw)) => {
            let hash: [u8; 32] = Sha256::digest(&raw).into();
            match login::decode(&raw) {
                Err(_) => Signed::Unreadable,
                Ok(credential) => {
                    let email = login::email(&credential);
                    let known = email.as_deref().and_then(|e| {
                        shared
                            .state
                            .lock()
                            .unwrap()
                            .by_email(e)
                            .map(|a| a.id.clone())
                    });
                    match known {
                        Some(id) => {
                            let changed = shared.live.lock().unwrap().seen != Some(hash);
                            // The desktop renewed or signed in again: keep its newest copy.
                            if changed && keep(shared, &id, &credential).is_ok() {
                                shared.live.lock().unwrap().seen = Some(hash);
                            }
                            Signed::Known(id)
                        }
                        None => Signed::Unknown(email),
                    }
                }
            }
        }
    };
    shared.live.lock().unwrap().look = Some(Look {
        installed,
        desktop,
        agy,
        signed,
    });
}

/// Saves a sign-in into its account's Vault entry unless it is already there.
fn keep(shared: &Shared, id: &str, credential: &Value) -> Result<()> {
    let key = store::vault_key(id);
    if shared.system.vault_read(&key)?.as_ref() != Some(credential) {
        shared.system.vault_write(&key, credential)?;
        shared.live.lock().unwrap().dirty.insert(id.into());
    }
    Ok(())
}

/// What runs next when nothing is running: an unknown reset, the relay, a card about to expire, a
/// warm-up, then quota that is due.
fn plan(shared: &Shared, now: u64, habits: impl FnOnce() -> Habits) -> Option<Job> {
    let mut state = shared.state.lock().unwrap();
    let mut guard = shared.live.lock().unwrap();
    let live = &mut *guard;
    let look = live.look.clone()?;
    if !look.installed {
        return None;
    }
    if let Some(claim) = state.claims.first().cloned() {
        // A reading taken since shows whether the card is still there.
        let gone = live.quota.get(&claim.account).is_some_and(|q| {
            q.checked_at > claim.started_at
                && !q
                    .summary
                    .resets
                    .iter()
                    .any(|r| r.id == claim.reset_id && r.claimable && r.count > 0)
        });
        if gone {
            state.claims.retain(|c| *c != claim);
            state.record(
                now,
                "reset",
                Some(&claim.account),
                true,
                "这张重置卡已不在可用列表里，不再重试".into(),
            );
            save(shared, &state, live);
        } else if now >= live.claim_after {
            return Some(Job::Claim {
                account: claim.account,
                reset: claim.reset_id,
                trigger: claim.trigger,
            });
        }
    }
    if state.relay.enabled && !look.agy && now >= live.relay_after {
        if let Some(job) = relay_job(&state, live, &look, now) {
            return Some(job);
        }
        // 可用重置卡: only the person spends its cards.
        for account in state.accounts.iter().filter(|a| a.switchable()) {
            let Some(quota) = fresh(live, &account.id, now) else {
                continue;
            };
            if let Some(card) = relay::expiring(account, &quota.summary, now)
                .filter(|card| !live.tried.contains(card))
            {
                live.tried.insert(card.clone());
                return Some(Job::Claim {
                    account: account.id.clone(),
                    reset: card,
                    trigger: "expiring".into(),
                });
            }
        }
    }
    let autos = state
        .accounts
        .iter()
        .any(|a| a.warmup.mode == WarmMode::Auto);
    live.board = if autos {
        let queue = if state.relay.enabled {
            queue_ids(&state, live, now)
        } else {
            vec![]
        };
        board(&state, &habits(), &queue, now)
    } else {
        HashMap::new()
    };
    let mut wanted = vec![];
    for account in state.accounts.iter().filter(|a| !a.needs_login) {
        let Some(quota) = live.quota.get(&account.id) else {
            continue;
        };
        for key in five_groups(&quota.summary) {
            let plan = account.warmup.plans.get(&key).cloned().unwrap_or_default();
            match warm_step(
                account,
                &plan,
                &key,
                quota,
                live.board.get(&account.id),
                now,
            ) {
                Some(crate::warmup::Step::Send(_)) => {
                    let span = live
                        .board
                        .get(&account.id)
                        .and_then(|b| b.current(now))
                        .cloned();
                    return Some(Job::Warm {
                        account: account.id.clone(),
                        groups: vec![key],
                        by: By::Auto,
                        span: span.filter(|_| account.warmup.mode == WarmMode::Auto),
                    });
                }
                Some(crate::warmup::Step::Wait) | Some(crate::warmup::Step::Query(_))
                    if plan.tried.is_none_or(|t| now >= t + crate::warmup::LAG) =>
                {
                    wanted.push(account.id.clone());
                }
                _ => {}
            }
        }
    }
    let due: Vec<String> = state
        .accounts
        .iter()
        .filter(|a| !a.needs_login)
        .filter(|a| wanted.contains(&a.id) || live.due.get(&a.id).is_none_or(|t| now >= *t))
        .map(|a| a.id.clone())
        .collect();
    if due.is_empty() {
        return None;
    }
    for id in &due {
        live.due.insert(id.clone(), now + QUOTA_RETRY);
    }
    Some(Job::Quota(due))
}

fn save(shared: &Shared, state: &State, live: &mut Live) {
    live.notice = store::save(&shared.root, state)
        .err()
        .map(|_| "Antigravity 账号文件保存失败");
}

fn fresh<'a>(live: &'a Live, id: &str, now: u64) -> Option<&'a Quota> {
    live.quota
        .get(id)
        .filter(|q| now.saturating_sub(q.checked_at) <= relay::FRESH)
}

fn queue_ids(state: &State, live: &Live, now: u64) -> Vec<String> {
    let readings: HashMap<String, crate::auto_order::Reading> = live
        .quota
        .iter()
        .filter_map(|(id, q)| {
            let group = q.summary.group(relay::MAIN)?;
            Some((id.clone(), group.reading(q.checked_at)))
        })
        .collect();
    let automatic = state.relay.auto_order && state.relay.hold_until.is_none_or(|t| now >= t);
    let ready = |id: &str| {
        state
            .account(id)
            .is_ok_and(|a| !a.needs_login && a.switchable())
    };
    relay::queue(
        &state.accounts,
        &readings,
        ready,
        &state.rates,
        automatic,
        now,
    )
}

fn candidates<'a>(state: &'a State, live: &'a Live, queue: &[String]) -> Vec<relay::Candidate<'a>> {
    queue
        .iter()
        .filter_map(|id| {
            let account = state.account(id).ok()?;
            let quota = live.quota.get(id);
            Some(relay::Candidate {
                id: &account.id,
                rule: account.rule,
                ready: !account.needs_login && account.switchable(),
                summary: quota.map(|q| &q.summary),
                checked_at: quota.map(|q| q.checked_at),
            })
        })
        .collect()
}

fn relay_job(state: &State, live: &Live, look: &Look, now: u64) -> Option<Job> {
    let Signed::Known(id) = &look.signed else {
        return None;
    };
    // A reset whose outcome is not known yet decides nothing more for this account.
    if state.claims.iter().any(|c| c.account == *id) {
        return None;
    }
    let quota = fresh(live, id, now)?;
    let action = {
        let queue = queue_ids(state, live, now);
        let current = state.account(id).ok()?;
        relay::act(
            current,
            &quota.summary,
            &candidates(state, live, &queue),
            now,
        )
    };
    match action {
        Action::Reset(card) => Some(Job::Claim {
            account: id.clone(),
            reset: card,
            trigger: "relay".into(),
        }),
        Action::Switch(to) => Some(Job::Switch { to, by: By::Auto }),
        Action::None => None,
    }
}

/// The group to warm: Gemini, while its five-hour window applies. The other groups are not warmed.
fn five_groups(summary: &Summary) -> Vec<String> {
    summary
        .groups
        .iter()
        .filter(|g| {
            g.key == relay::MAIN && g.window(summary::Span::Five).is_some_and(|w| !w.disabled)
        })
        .map(|g| g.key.clone())
        .collect()
}

/// What one group's warm-up chain does now (Claude's rules, `crate::warmup::decide`).
fn warm_step(
    account: &Account,
    plan: &Plan,
    key: &str,
    quota: &Quota,
    auto: Option<&Auto>,
    now: u64,
) -> Option<crate::warmup::Step> {
    let settled = plan.sent.is_none_or(|sent| now >= sent + SHORTEST);
    let day = match account.warmup.mode {
        WarmMode::Off => return None,
        WarmMode::Hour => {
            crate::warmup::slot(account.warmup.hour, now).filter(|d| now < d + crate::warmup::SPAN)
        }
        WarmMode::Auto => auto.and_then(|a| a.current(now)).map(|s| s.start),
    }
    .filter(|_| settled);
    if plan.failures >= crate::warmup::ATTEMPTS && plan.tried.is_some_and(|t| now < t + 5 * 3600) {
        return None;
    }
    if plan.failures > 0 && plan.tried.is_some_and(|t| now < t + crate::warmup::RETRY) {
        return None;
    }
    let group = quota.summary.group(key)?;
    let five = group.window(summary::Span::Five)?;
    // A window known to run past now needs no reading until it ends.
    let end = five.resets_at.filter(|e| *e > quota.checked_at);
    if end.is_some_and(|e| now < e + 60) {
        return Some(crate::warmup::Step::Rest);
    }
    let week = group.window(summary::Span::Week);
    let reading = crate::warmup::Reading {
        checked_at: quota.checked_at,
        resets_at: five.resets_at,
        weekly: week.map(|w| w.remaining),
        week_resets_at: week.and_then(|w| w.resets_at),
    };
    Some(crate::warmup::decide(
        day,
        now,
        plan.tried,
        Some(&reading),
        f64::from(account.rule.below),
    ))
}

/// Automatic warm-up's spans: the relay queue's order, then the other automatic accounts, each
/// day laid out from the person's working hours (`crate::habit`).
fn board(state: &State, habits: &Habits, queue: &[String], now: u64) -> HashMap<String, Auto> {
    let autos: Vec<&Account> = state
        .accounts
        .iter()
        .filter(|a| a.warmup.mode == WarmMode::Auto && !a.needs_login)
        .collect();
    let mut order: Vec<String> = queue
        .iter()
        .filter(|id| autos.iter().any(|a| a.id == **id))
        .cloned()
        .collect();
    let rest: Vec<String> = autos
        .iter()
        .filter(|a| !order.contains(&a.id))
        .map(|a| a.id.clone())
        .collect();
    order.extend(rest);
    let today = habit::day_of(now).0;
    let count = order.len();
    let mut board = HashMap::new();
    for (rank, id) in order.iter().enumerate() {
        let fixed = autos
            .iter()
            .find(|a| a.id == *id)
            .and_then(|a| a.warmup.fixed.clone());
        let spans: Vec<Span> = (today - 1..=today + 1)
            .map(|day| {
                if let Some(fixed) = fixed.clone().filter(|f| f.day == day) {
                    return fixed;
                }
                let habit = habits.of(day);
                let layout = habit::layout(habit, count);
                let next = habit::layout(habits.of(day + 1), count);
                let start = layout.starts[rank];
                Span {
                    day,
                    start: habit::at(day, start),
                    stop: habit::stop(day, habit, start, next.starts[rank]),
                    rank,
                    count,
                    step: if rank == 0 {
                        0
                    } else {
                        start - layout.starts[rank - 1]
                    },
                    snap: if rank == 0 { layout.snap } else { Snap::None },
                    alone: false,
                    queued: queue.contains(id),
                }
            })
            .collect();
        let explain = spans
            .iter()
            .find(|s| s.stop >= now)
            .map(|s| habit::explain(s, habits.of(s.day), now))
            .unwrap_or_default();
        board.insert(
            id.clone(),
            Auto {
                spans,
                skipped: false,
                explain,
            },
        );
    }
    board
}

fn warm_view(account: &Account, quota: Option<&Quota>, auto: Option<&Auto>, now: u64) -> Value {
    let resets_at = quota.and_then(|q| {
        five_groups(&q.summary)
            .iter()
            .filter_map(|k| q.summary.group(k)?.window(summary::Span::Five)?.resets_at)
            .filter(|t| *t > now)
            .min()
    });
    let next = match account.warmup.mode {
        WarmMode::Off => None,
        WarmMode::Hour => crate::warmup::Plan {
            hour: account.warmup.hour,
            ..Default::default()
        }
        .next(now, resets_at),
        WarmMode::Auto => auto.and_then(|a| a.next(now, resets_at)),
    };
    let last = account
        .warmup
        .plans
        .values()
        .filter(|p| p.tried.is_some())
        .max_by_key(|p| p.tried);
    json!({
        "mode": account.warmup.mode,
        "hour": account.warmup.hour,
        "next": next,
        "explain": auto.map(|a| a.explain.clone()).filter(|e| !e.is_empty()),
        "last": last.map(|p| json!({"at": p.tried, "ok": p.last_ok, "message": p.last_message})),
    })
}

/// Runs one job in the worker thread and records how it went.
fn run(shared: &Shared, job: Job, now: u64) {
    match job {
        Job::LeaveRelay(id) => {
            let result = leave_relay(shared, &id, now);
            finish(shared, "leave_relay", Some(&id), result, now);
        }
        Job::Quota(ids) => {
            let person = person(shared, "refresh");
            let result = quota_round(shared, &ids, now);
            if person {
                finish(
                    shared,
                    "refresh",
                    None,
                    result.map(|_| "额度已刷新".into()),
                    now,
                );
            }
        }
        Job::Import => {
            let result = import(shared, now);
            finish(shared, "import", None, result, now);
        }
        Job::Switch { to, by } => {
            let from = current(shared);
            let result = switch(shared, &to, by, now);
            let ok = result.is_ok();
            if by == By::Person {
                finish(shared, "switch", Some(&to), result, now);
            } else {
                let label = |id: &Option<String>| {
                    id.as_deref()
                        .and_then(|id| {
                            shared
                                .state
                                .lock()
                                .unwrap()
                                .account(id)
                                .ok()
                                .map(|a| a.label().to_string())
                        })
                        .unwrap_or_default()
                };
                let message = match &result {
                    Ok(_) => format!("{} 见底，换到 {}", label(&from), label(&Some(to.clone()))),
                    Err(e) => format!("换到 {} 没成：{e}", label(&Some(to.clone()))),
                };
                let mut state = shared.state.lock().unwrap();
                state.record(now, "relay", Some(&to), ok, message);
                let mut live = shared.live.lock().unwrap();
                save(shared, &state, &mut live);
                if !ok {
                    live.relay_after = now + QUOTA_RETRY;
                }
            }
        }
        Job::Claim {
            account,
            reset,
            trigger,
        } => {
            let result = claim(shared, &account, &reset, &trigger, now);
            if trigger == "person" {
                finish(shared, "claim", Some(&account), result, now);
            } else if let Err(e) = result {
                let mut state = shared.state.lock().unwrap();
                state.record(
                    now,
                    "reset",
                    Some(&account),
                    false,
                    format!("自动用重置卡没成：{e}"),
                );
                let mut live = shared.live.lock().unwrap();
                save(shared, &state, &mut live);
            }
        }
        Job::Warm {
            account,
            groups,
            by,
            span,
        } => {
            let (ok, message) = warm(shared, &account, &groups, by, span, now);
            if by == By::Person {
                end(shared, "warm", Some(&account), ok, message, now);
            }
        }
        Job::CloudSync => cloud::round(shared, now),
        Job::CloudPut(id) => {
            let result = cloud::send_up(shared, &id);
            finish(shared, "cloud_put", Some(&id), result, now);
        }
        Job::CloudRemove(id) => {
            let result = cloud::remove(shared, &id, now);
            finish(shared, "cloud_remove", None, result, now);
        }
        Job::External => external::round(shared, now),
        Job::Remove(id) => {
            let result = remove(shared, &id, now);
            finish(shared, "remove", None, result, now);
        }
    }
}

/// 移除: the account and its sign-in. The desktop signed in with it signs out (12-09: the person
/// removes what this Mac may use).
fn remove(shared: &Shared, id: &str, now: u64) -> Result<String> {
    let email = shared.state.lock().unwrap().account(id)?.email.clone();
    let left = leave(shared, id, Leave::Out, now)?;
    delete(shared, id)?;
    Ok(match left {
        Some(how) => format!("已移除 {email}；{how}"),
        None => format!("已移除 {email}"),
    })
}

/// Takes the desktop off `id` when it is signed in with it, and says how. Never while agy runs: it
/// would write the old sign-in back.
fn leave(shared: &Shared, id: &str, how: Leave, now: u64) -> Result<Option<String>> {
    if current(shared).as_deref() != Some(id) {
        return Ok(None);
    }
    if shared.system.agy_running() {
        return Err(AGY_LEAVE);
    }
    if how == Leave::Next
        && let Some((to, label)) = next_usable(shared, id, now)
        && switch(shared, &to, By::Auto, now).is_ok()
    {
        return Ok(Some(format!("桌面换到了 {label}")));
    }
    sign_out(shared)?;
    Ok(Some("桌面已退出登录".into()))
}

/// The account the desktop goes to when it leaves `except`: the relay's next, else any other it may
/// use. An external account its source no longer lends here is going too, so it is none.
fn next_usable(shared: &Shared, except: &str, now: u64) -> Option<(String, String)> {
    let link = shared.external.lock().unwrap();
    let state = shared.state.lock().unwrap();
    let live = shared.live.lock().unwrap();
    let lent = |a: &Account| {
        a.external.as_ref().is_none_or(|x| {
            link.as_ref().is_some_and(|l| {
                l.entries
                    .iter()
                    .any(|e| e.lent && e.mode == "switch" && e.key() == x.key())
            })
        })
    };
    queue_ids(&state, &live, now)
        .iter()
        .filter_map(|id| state.account(id).ok())
        .chain(state.accounts.iter())
        .find(|a| a.id != except && !a.needs_login && a.switchable() && lent(a))
        .map(|a| (a.id.clone(), a.label().to_string()))
}

/// Deletes the shared sign-in and tells the desktop, which then shows itself signed out.
fn sign_out(shared: &Shared) -> Result<()> {
    let _signing = shared.signing.lock().unwrap();
    let system = &*shared.system;
    system.clear_login()?;
    if let Some(at) = system.desktop() {
        let _ = system.call(&at, "HasAuthToken", &json!({}), SHORT);
    }
    let mut live = shared.live.lock().unwrap();
    live.seen = None;
    if let Some(look) = live.look.as_mut() {
        look.signed = Signed::Out;
    }
    Ok(())
}

/// Deletes an account and its saved sign-in.
fn delete(shared: &Shared, id: &str) -> Result<()> {
    let key = shared.state.lock().unwrap().account(id)?.vault_key();
    shared.system.vault_delete(&key)?;
    let mut state = shared.state.lock().unwrap();
    state.accounts.retain(|a| a.id != id);
    state.rates.remove(id);
    state.claims.retain(|c| c.account != id);
    store::save(&shared.root, &state)?;
    let mut live = shared.live.lock().unwrap();
    live.errors.remove(id);
    live.quota.remove(id);
    live.due.remove(id);
    live.dirty.remove(id);
    live.board.remove(id);
    Ok(())
}

/// Whether the running operation is the person's of this kind.
fn person(shared: &Shared, kind: &str) -> bool {
    shared
        .live
        .lock()
        .unwrap()
        .operation
        .as_ref()
        .is_some_and(|o| o.running && o.kind == kind)
}

fn finish(
    shared: &Shared,
    kind: &'static str,
    account: Option<&str>,
    result: Result<String>,
    now: u64,
) {
    let (ok, message) = match result {
        Ok(m) => (true, m),
        Err(m) => (false, m.to_string()),
    };
    end(shared, kind, account, ok, message, now);
}

fn end(
    shared: &Shared,
    kind: &'static str,
    account: Option<&str>,
    ok: bool,
    message: String,
    now: u64,
) {
    let mut state = shared.state.lock().unwrap();
    if kind != "refresh" {
        state.record(now, kind, account, ok, message.clone());
    }
    let mut live = shared.live.lock().unwrap();
    save(shared, &state, &mut live);
    if let Some(operation) = live.operation.as_mut().filter(|o| o.kind == kind) {
        // A sign-in learns its account only as it ends; the window names it next.
        if let Some(account) = account {
            operation.account = Some(account.into());
        }
        operation.running = false;
        operation.ok = Some(ok);
        operation.message = Some(message);
        operation.login_url = None;
    }
}

fn current(shared: &Shared) -> Option<String> {
    match shared.live.lock().unwrap().look.as_ref().map(|l| &l.signed) {
        Some(Signed::Known(id)) => Some(id.clone()),
        _ => None,
    }
}

/// An account's email and saved sign-in.
fn credential(shared: &Shared, id: &str) -> Result<(String, Value)> {
    let account = shared.state.lock().unwrap().account(id)?.clone();
    let credential = shared
        .system
        .vault_read(&account.vault_key())?
        .filter(|c| login::refresh_token(c).is_some())
        .ok_or("这个账号没有保存的登录，请重新登录")?;
    Ok((account.email, credential))
}

/// The email of the account a language server is signed in to.
fn email_of(system: &dyn System, at: &Endpoint) -> Result<String> {
    let status = system.call(at, "GetUserStatus", &json!({}), SHORT)?;
    status
        .pointer("/userStatus/email")
        .and_then(Value::as_str)
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or("Antigravity 没有说明登录的是哪个账号")
}

/// Waits until a language server answers as `email`.
fn wait_for(system: &dyn System, at: &Endpoint, email: &str, wait: Duration) -> Result<bool> {
    let deadline = Instant::now() + wait;
    loop {
        match email_of(system, at) {
            Ok(e) if e == email => return Ok(true),
            Err(e) if e == EXPIRED => return Err(e),
            _ => {}
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Gives a private server one account's sign-in and waits until it is that account.
fn take(
    system: &dyn System,
    server: &mut dyn Isolated,
    email: &str,
    credential: &Value,
) -> Result<()> {
    server.put(credential)?;
    let at = server.endpoint();
    system.call(&at, "HasAuthToken", &json!({}), SHORT)?;
    if wait_for(system, &at, email, TAKE)? {
        Ok(())
    } else {
        Err("Antigravity 没有换上这个账号的登录")
    }
}

/// A private server renewed the sign-in it was given: keep the renewed one.
fn keep_renewed(shared: &Shared, server: &dyn Isolated, id: &str, given: &Value) {
    if let Ok(Some(saved)) = server.saved()
        && saved != *given
        && login::refresh_token(&saved).is_some()
        && login::email(&saved) == login::email(given)
    {
        if shared
            .system
            .vault_write(&store::vault_key(id), &saved)
            .is_ok()
        {
            shared.live.lock().unwrap().dirty.insert(id.into());
        }
    }
}

fn quota_call(system: &dyn System, at: &Endpoint) -> Result<Summary> {
    summary::parse(&system.call(
        at,
        "RetrieveUserQuotaSummary",
        &json!({"forceRefresh": true}),
        SHORT,
    )?)
}

/// Reads quota: the signed-in account from the desktop when it runs, the rest through one private
/// server, an account at a time.
fn quota_round(shared: &Shared, ids: &[String], now: u64) -> Result<()> {
    let system = &*shared.system;
    let mut rest = ids.to_vec();
    let desktop = system
        .desktop()
        .and_then(|at| Some((email_of(system, &at).ok()?, at)));
    if let Some((email, at)) = desktop {
        // Not inside the condition: a guard there would live through the block, and `store` locks.
        let id = shared
            .state
            .lock()
            .unwrap()
            .by_email(&email)
            .map(|a| a.id.clone());
        if let Some(id) = id.filter(|id| rest.contains(id))
            && let Ok(summary) = quota_call(system, &at)
        {
            store(shared, &id, summary, now);
            rest.retain(|r| *r != id);
        }
    }
    if rest.is_empty() {
        return Ok(());
    }
    let mut server = match system.isolate(None) {
        Ok(server) => server,
        Err(e) => {
            for id in &rest {
                failed(shared, id, e, now);
            }
            return Err(e);
        }
    };
    let mut last = Ok(());
    for id in &rest {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let read = (|| {
            let (email, given) = credential(shared, id)?;
            take(system, &mut *server, &email, &given)?;
            let summary = quota_call(system, &server.endpoint())?;
            keep_renewed(shared, &*server, id, &given);
            Ok(summary)
        })();
        match read {
            Ok(summary) => store(shared, id, summary, now),
            Err(e) => {
                failed(shared, id, e, now);
                last = Err(e);
            }
        }
    }
    last
}

fn failed(shared: &Shared, id: &str, error: &'static str, now: u64) {
    let mut state = shared.state.lock().unwrap();
    let mut live = shared.live.lock().unwrap();
    live.errors.insert(id.into(), error.into());
    live.due.insert(id.into(), now + QUOTA_RETRY);
    if error == EXPIRED {
        if let Ok(account) = state.account_mut(id) {
            account.needs_login = true;
        }
        save(shared, &state, &mut live);
    }
}

/// Keeps a reading: Gemini's burn feeds the automatic order, a recovered account's episode ends.
fn store(shared: &Shared, id: &str, summary: Summary, now: u64) {
    let mut state = shared.state.lock().unwrap();
    let mut guard = shared.live.lock().unwrap();
    let live = &mut *guard;
    if let Some(old) = live.quota.get(id)
        && let (Some(before), Some(after)) =
            (old.summary.group(relay::MAIN), summary.group(relay::MAIN))
    {
        state
            .rates
            .entry(id.into())
            .or_default()
            .record(&before.reading(old.checked_at), &after.reading(now));
    }
    let signed_in = live
        .look
        .as_ref()
        .is_some_and(|l| l.signed == Signed::Known(id.into()));
    let relay_on = state.relay.enabled;
    if let Ok(account) = state.account_mut(id) {
        account.needs_login = false;
        if account.latch.is_some() && relay::recovered(&summary, account.rule.below) {
            account.latch = None;
        }
        let near = relay_on
            && account.rule.participate
            && relay::low(&summary, account.rule.below.saturating_add(NEAR as u8));
        let wait = match (signed_in, near) {
            (true, true) => QUOTA_NEAR,
            (true, false) => QUOTA_CURRENT,
            _ => QUOTA_OTHER,
        };
        live.due.insert(id.into(), now + wait);
    }
    live.errors.remove(id);
    live.quota.insert(
        id.into(),
        Quota {
            summary,
            checked_at: now,
        },
    );
    save(shared, &state, live);
}

/// Adds or updates the account a sign-in belongs to; the Vault first, so an account never lacks
/// its sign-in. Returns its ID and whether it is new.
fn upsert(shared: &Shared, email: &str, credential: &Value, now: u64) -> Result<(String, bool)> {
    let known = shared
        .state
        .lock()
        .unwrap()
        .by_email(email)
        .map(|a| a.id.clone());
    let (id, new) = match known {
        Some(id) => (id, false),
        None => (platform::random_id()?, true),
    };
    keep(shared, &id, credential)?;
    let mut state = shared.state.lock().unwrap();
    if new {
        state.accounts.push(Account {
            id: id.clone(),
            email: email.into(),
            added_at: now,
            ..Default::default()
        });
    } else if let Ok(account) = state.account_mut(&id) {
        account.needs_login = false;
    }
    store::save(&shared.root, &state)?;
    drop(state);
    let mut live = shared.live.lock().unwrap();
    live.due.insert(id.clone(), 0);
    live.errors.remove(&id);
    Ok((id, new))
}

/// The sign-in in the keychain now, kept in its account (added when new).
fn absorb(shared: &Shared, now: u64) -> Result<Option<(String, bool)>> {
    let Some(raw) = shared.system.read_login()? else {
        return Ok(None);
    };
    let credential =
        login::decode(&raw).map_err(|_| "钥匙串里的 Antigravity 登录读不出，没有改动")?;
    let email = login::email(&credential).ok_or("读不出当前 Antigravity 登录的邮箱，没有改动")?;
    upsert(shared, &email, &credential, now).map(Some)
}

fn import(shared: &Shared, now: u64) -> Result<String> {
    let (id, new) = absorb(shared, now)?.ok_or("Antigravity 现在没有登录")?;
    let email = shared.state.lock().unwrap().account(&id)?.email.clone();
    if let Some(look) = shared.live.lock().unwrap().look.as_mut() {
        look.signed = Signed::Known(id);
    }
    Ok(if new {
        format!("已添加 {email}")
    } else {
        format!("已更新 {email} 的登录")
    })
}

fn relay_handoff(state: &State, live: &Live, id: &str, now: u64) -> Result<Option<String>> {
    let queue = queue_ids(state, live, now);
    let rows = candidates(state, live, &queue);
    match relay::next(id, &rows, now) {
        relay::Next::To(to) => Ok(Some(to)),
        relay::Next::Unknown
            if rows
                .iter()
                .any(|r| r.id != id && r.ready && r.rule.participate) =>
        {
            Err("尚未查到其他账号的 Gemini 可用额度，请稍后重试")
        }
        _ => Ok(None),
    }
}

fn running_turns(all: &Value) -> Result<usize> {
    let unknown = "无法确认 Antigravity 对话状态，请稍后重试";
    let mut count = 0;
    for summary in all["trajectorySummaries"]
        .as_object()
        .ok_or(unknown)?
        .values()
    {
        match summary["status"].as_str() {
            Some("CASCADE_RUN_STATUS_IDLE") => {}
            Some("CASCADE_RUN_STATUS_RUNNING" | "CASCADE_RUN_STATUS_BUSY") => count += 1,
            _ => return Err(unknown),
        }
    }
    Ok(count)
}

fn leave_relay(shared: &Shared, id: &str, now: u64) -> Result<String> {
    look(shared);
    let (target, desktop, email) = {
        let mut state = shared.state.lock().unwrap();
        let mut live = shared.live.lock().unwrap();
        let current = live.look.as_ref().ok_or("尚未确认当前登录")?.clone();
        if current.signed == Signed::Unreadable {
            return Err("无法确认 Antigravity 当前登录，请稍后重试");
        }
        if !state.relay.enabled || current.signed != Signed::Known(id.into()) {
            state.account_mut(id)?.rule.participate = false;
            store::save(&shared.root, &state)?;
            return Ok("已移出自动接力".into());
        }
        if current.agy {
            return Err(AGY_LEAVE);
        }
        let target = relay_handoff(&state, &live, id, now).inspect_err(|_| {
            for a in &state.accounts {
                if a.id != id && a.rule.participate {
                    live.due.insert(a.id.clone(), now);
                }
            }
        })?;
        (target, current.desktop, state.account(id)?.email.clone())
    };
    if let Some(to) = target {
        return switch_login(shared, &to, By::Person, now, Some(id));
    }
    if let Some(at) = desktop {
        let system = &*shared.system;
        if email_of(system, &at)? != email {
            return Err("桌面登录已变化，请重新移出");
        }
        let all = system.call(&at, "GetAllCascadeTrajectories", &json!({}), SHORT)?;
        let active = running_turns(&all)?;
        if active > 0 {
            if let Some(op) = shared.live.lock().unwrap().operation.as_mut() {
                op.active_turns = Some(active);
            }
            return Err("请先在 Antigravity 停止当前回合，再移出账号");
        }
    }
    let mut state = shared.state.lock().unwrap();
    state.account_mut(id)?.rule.participate = false;
    store::save(&shared.root, &state)?;
    Ok("已移出自动接力，保留当前登录".into())
}

fn switch(shared: &Shared, to: &str, by: By, now: u64) -> Result<String> {
    switch_login(shared, to, by, now, None)
}

/// Keeps the sign-in there now, writes the target's, and tells the desktop's language server.
fn switch_login(
    shared: &Shared,
    to: &str,
    by: By,
    now: u64,
    leaving: Option<&str>,
) -> Result<String> {
    let _signing = shared.signing.lock().unwrap();
    let system = &*shared.system;
    if system.agy_running() {
        return Err(AGY);
    }
    let (email, target) = credential(shared, to)?;
    let from = absorb(shared, now)?;
    if let Some(id) = leaving {
        let state = shared.state.lock().unwrap();
        if from.as_ref().is_none_or(|(old, _)| old != id)
            || !state.relay.enabled
            || !state.account(id)?.rule.participate
            || relay_handoff(&state, &shared.live.lock().unwrap(), id, now)?.as_deref() != Some(to)
        {
            return Err("账号或队列已变化，请重新移出");
        }
    }
    if let Some((id, new)) = &from {
        if *new {
            let label = shared.state.lock().unwrap().account(id)?.email.clone();
            shared.state.lock().unwrap().record(
                now,
                "import",
                Some(id),
                true,
                format!("换号前把没存的登录 {label} 存成了新账号"),
            );
        }
        if id == to {
            return Ok("已经是这个账号".into());
        }
    }
    system.write_login(login::encode(&target)?.as_bytes())?;
    let mut message = format!("已换到 {email}");
    if let Some(at) = system.desktop() {
        let _ = system.call(&at, "HasAuthToken", &json!({}), SHORT);
        if !wait_for(system, &at, &email, TAKE).unwrap_or(false) {
            if leaving.is_some() {
                return Err("登录已写入，尚未确认桌面换号成功，原账号仍在队列里");
            }
            message = format!("已写入 {email} 的登录；桌面还没换过来，最晚在它下次续期时换上");
        }
    }
    {
        let mut state = shared.state.lock().unwrap();
        if let Some(id) = leaving {
            state.account_mut(id)?.rule.participate = false;
        }
        if by == By::Auto
            && let Some((old, _)) = &from
            && let Ok(account) = state.account_mut(old)
        {
            account.latch = Some(Latch::Switched);
        }
        let mut live = shared.live.lock().unwrap();
        save(shared, &state, &mut live);
        if let Some(look) = live.look.as_mut() {
            look.signed = Signed::Known(to.into());
        }
        live.due.insert(to.into(), now);
    }
    Ok(message)
}

/// Uses one banked reset, with a request ID saved before it is sent so a retry cannot use two.
fn claim(shared: &Shared, account: &str, reset: &str, trigger: &str, now: u64) -> Result<String> {
    let system = &*shared.system;
    // A claim made here has not gone out yet; one found here may have, before a restart too.
    let (request_id, new) = {
        let mut state = shared.state.lock().unwrap();
        let known = state
            .claims
            .iter()
            .find(|c| c.account == account && c.reset_id == reset)
            .map(|c| c.request_id.clone());
        match known {
            Some(id) => (id, false),
            None => {
                let id = platform::random_id()?;
                state.claims.push(Claim {
                    account: account.into(),
                    reset_id: reset.into(),
                    request_id: id.clone(),
                    started_at: now,
                    trigger: trigger.into(),
                    attempts: 0,
                });
                // The relay's one reset of this low episode, saved with the claim before it goes
                // out.
                if trigger == "relay"
                    && let Ok(a) = state.account_mut(account)
                {
                    a.latch = Some(Latch::Reset);
                }
                store::save(&shared.root, &state)?;
                (id, true)
            }
        }
    };
    let mut sent = false;
    let outcome = (|| {
        let (email, given) = credential(shared, account)?;
        let mut server = system.isolate(Some(&given))?;
        take(system, &mut *server, &email, &given)?;
        sent = true;
        let reply = system.call(
            &server.endpoint(),
            "ClaimBankedQuotaReset",
            &json!({"resetId": reset, "requestId": request_id}),
            SHORT,
        )?;
        keep_renewed(shared, &*server, account, &given);
        Ok(reply)
    })();
    let mut state = shared.state.lock().unwrap();
    let mut live = shared.live.lock().unwrap();
    let result = match outcome {
        Ok(reply) => {
            state
                .claims
                .retain(|c| !(c.account == account && c.reset_id == reset));
            let summary = reply
                .pointer("/response/quotaSummary")
                .or_else(|| reply.get("quotaSummary"))
                .and_then(|s| summary::parse(s).ok());
            if trigger != "person" {
                state.record(
                    now,
                    "reset",
                    Some(account),
                    true,
                    match trigger {
                        "expiring" => "重置卡 30 分钟内到期，自动用了 1 张".into(),
                        _ => "见底，自动用了 1 张重置卡".into(),
                    },
                );
            }
            save(shared, &state, &mut live);
            drop(live);
            drop(state);
            match summary {
                Some(summary) => store(shared, account, summary, now),
                None => {
                    shared.live.lock().unwrap().due.insert(account.into(), now);
                }
            }
            return Ok("已用 1 张重置卡".into());
        }
        Err(e) => e,
    };
    if result == EXPIRED
        && let Ok(a) = state.account_mut(account)
    {
        a.needs_login = true;
    }
    let mine = |c: &Claim| c.account == account && c.reset_id == reset;
    if new && !sent {
        // It never went out: no outcome to wait for, no card spent and no reset of this episode.
        // The rule that asked for it looks again after a while.
        state.claims.retain(|c| !mine(c));
        if trigger == "relay"
            && let Ok(a) = state.account_mut(account)
        {
            a.latch = None;
        }
        if trigger == "expiring" {
            live.tried.remove(reset);
        }
        if trigger != "person" {
            live.relay_after = now + QUOTA_RETRY;
        }
    } else if let Some(entry) = state.claims.iter_mut().find(|c| mine(c)) {
        entry.attempts += 1;
        if entry.attempts >= CLAIM_ATTEMPTS {
            state.claims.retain(|c| !mine(c));
        }
    }
    live.claim_after = now + QUOTA_RETRY;
    save(shared, &state, &mut live);
    Err(result)
}

/// The cheapest model of a group: the language server's own list, by the group's model names.
fn model_for(status: &Value, group: &summary::Group) -> Option<String> {
    let configs = status
        .pointer("/userStatus/cascadeModelConfigData/clientModelConfigs")?
        .as_array()?;
    let mut matching: Vec<(&str, &str)> = configs
        .iter()
        .filter_map(|c| {
            Some((
                c["label"].as_str()?,
                c.pointer("/modelOrAlias/model")?.as_str()?,
            ))
        })
        .filter(|(label, _)| {
            let label = label.to_ascii_lowercase();
            group
                .models
                .iter()
                .any(|m| label.starts_with(&m.to_ascii_lowercase()))
        })
        .filter(|(_, model)| {
            !model.is_empty() && model.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .collect();
    matching.sort_by_key(|(label, _)| {
        if label.contains("(Low)") {
            0
        } else if !label.contains('(') {
            1
        } else {
            2
        }
    });
    matching.first().map(|(_, model)| model.to_string())
}

/// Starts each group's five-hour window with one short conversation in a private server, and
/// waits until the quota shows it counting.
fn warm(
    shared: &Shared,
    account: &str,
    groups: &[String],
    by: By,
    span: Option<Span>,
    now: u64,
) -> (bool, String) {
    let system = &*shared.system;
    type Outcome = std::result::Result<&'static str, &'static str>;
    type Attempt = Result<(Summary, Vec<(String, Outcome)>)>;
    let attempt = (|| -> Attempt {
        let (email, given) = credential(shared, account)?;
        let mut server = system.isolate(Some(&given))?;
        take(system, &mut *server, &email, &given)?;
        let at = server.endpoint();
        let status = system.call(&at, "GetUserStatus", &json!({}), SHORT)?;
        let mut latest = quota_call(system, &at)?;
        let mut outcomes = vec![];
        for key in groups {
            let outcome = (|| {
                let group = latest.group(key).ok_or("这个账号没有这组额度")?.clone();
                let before = group
                    .window(summary::Span::Five)
                    .ok_or("这组额度没有 5 小时窗口")?
                    .clone();
                if before.resets_at.is_some_and(|t| t > now) {
                    return Ok("5 小时窗口本来就在计时");
                }
                let model = model_for(&status, &group).ok_or("找不到这组额度里能用来预热的模型")?;
                server.converse(&model, WARM_PROMPT)?;
                let deadline = Instant::now() + WARM_WAIT;
                loop {
                    std::thread::sleep(WARM_POLL);
                    if let Ok(after) = quota_call(system, &at) {
                        latest = after;
                        let started = latest
                            .group(key)
                            .and_then(|g| g.window(summary::Span::Five))
                            .is_some_and(|w| {
                                w.remaining + 0.001 < before.remaining
                                    || (w.resets_at.is_some() && w.resets_at != before.resets_at)
                            });
                        if started {
                            return Ok("5 小时窗口已开始计时");
                        }
                    }
                    if Instant::now() >= deadline {
                        return Err("发出了预热对话，但没看到 5 小时窗口开始计时");
                    }
                }
            })();
            outcomes.push((key.clone(), outcome));
        }
        keep_renewed(shared, &*server, account, &given);
        Ok((latest, outcomes))
    })();
    let outcomes = match attempt {
        Ok((latest, outcomes)) => {
            store(shared, account, latest, now);
            outcomes
        }
        Err(e) => {
            if e == EXPIRED {
                failed(shared, account, e, now);
            }
            groups.iter().map(|k| (k.clone(), Err(e))).collect()
        }
    };
    let mut state = shared.state.lock().unwrap();
    let names: HashMap<String, String> = shared
        .live
        .lock()
        .unwrap()
        .quota
        .get(account)
        .map(|q| {
            q.summary
                .groups
                .iter()
                .map(|g| (g.key.clone(), g.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut messages = vec![];
    let mut all_ok = true;
    if let Ok(entry) = state.account_mut(account) {
        for (key, outcome) in &outcomes {
            let name = names.get(key).cloned().unwrap_or_else(|| key.clone());
            let plan = entry.warmup.plans.entry(key.clone()).or_default();
            plan.tried = Some(now);
            plan.last_ok = Some(outcome.is_ok());
            let text = match outcome {
                Ok(m) | Err(m) => format!("{name}：{m}"),
            };
            plan.last_message = Some(text.clone());
            if by == By::Auto {
                match outcome {
                    Ok(_) => {
                        plan.sent = Some(now);
                        plan.failures = 0;
                    }
                    Err(_) => plan.failures = plan.failures.saturating_add(1),
                }
            }
            all_ok &= outcome.is_ok();
            messages.push(text);
        }
        if by == By::Auto
            && all_ok
            && let Some(span) =
                span.filter(|s| entry.warmup.fixed.as_ref().is_none_or(|f| f.day != s.day))
        {
            entry.warmup.fixed = Some(span);
        }
    }
    let message = messages.join("；");
    if by == By::Auto {
        state.record(now, "warmup", Some(account), all_ok, message.clone());
    }
    let mut live = shared.live.lock().unwrap();
    save(shared, &state, &mut live);
    (all_ok, message)
}

/// Signs in a new account in a private server: the page goes to the window, the person signs in
/// in their browser, and the server comes back to its own loopback address.
fn sign_in_new(shared: &Shared, now: u64) -> Result<(String, String)> {
    let system = &*shared.system;
    let server = system.isolate(None)?;
    let at = server.endpoint();
    let finished = std::thread::scope(|scope| {
        let call = scope.spawn(|| system.call(&at, "Login", &json!({}), LOGIN_WAIT));
        let mut cancelled = false;
        while !call.is_finished() {
            if !cancelled && shared.cancel.load(Ordering::Acquire) {
                cancelled = true;
                let _ = system.call(&at, "CancelLogin", &json!({}), SHORT);
            }
            if let Ok(session) = system.call(&at, "GetLoginSession", &json!({}), SHORT) {
                let url = session["authUrl"]
                    .as_str()
                    .filter(|u| u.starts_with("https://accounts.google.com/"))
                    .map(str::to_string);
                if let Some(operation) = shared.live.lock().unwrap().operation.as_mut()
                    && operation.kind == "login"
                    && operation.running
                    && url.is_some()
                {
                    operation.login_url = url;
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let result = call.join().unwrap_or(Err("登录中断了"));
        if cancelled {
            Err("已取消登录")
        } else {
            result
        }
    });
    finished?;
    // The server writes the sign-in as the call returns.
    let deadline = Instant::now() + Duration::from_secs(5);
    let saved = loop {
        if let Some(saved) = server
            .saved()?
            .filter(|c| login::refresh_token(c).is_some())
        {
            break saved;
        }
        if Instant::now() >= deadline {
            return Err("登录没有完成");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let email = match login::email(&saved) {
        Some(email) => email,
        None => email_of(system, &at)?,
    };
    // The desktop signed in with this account takes the new sign-in too: the copy it holds is kept
    // into the account at the next switch or start, over this one. Never while agy runs. A keychain
    // that cannot be read is not known to hold this account, and the sign-in is saved all the same.
    let _signing = shared.signing.lock().unwrap();
    let held = system
        .read_login()
        .ok()
        .flatten()
        .and_then(|raw| login::decode(&raw).ok())
        .and_then(|held| login::email(&held))
        .is_some_and(|held| held == email);
    if held {
        if system.agy_running() {
            return Err(AGY_SIGN_IN);
        }
        system.write_login(login::encode(&saved)?.as_bytes())?;
        if let Some(at) = system.desktop() {
            let _ = system.call(&at, "HasAuthToken", &json!({}), SHORT);
        }
    }
    let (id, new) = upsert(shared, &email, &saved, now)?;
    let message = if new {
        format!("已添加 {email}")
    } else {
        format!("已更新 {email} 的登录")
    };
    Ok((id, message))
}
