//! Seamless same-Team account switching for Claude Desktop's Code tab (native Bun direct-swap).
//!
//! Architecture:
//! - A tiny vouched managed Mod (`integrations/claude-desktop-relay/`) is installed into
//!   `/Library/Application Support/ClaudeCode/authbaton-desktop-relay/` and registered in
//!   `/Library/Application Support/ClaudeCode/managed-settings.json` with
//!   `"parentSettingsBehavior": "merge"` via an explicit user-confirmed macOS admin prompt.
//! - Requests stay on Claude Desktop's own built-in Bun engine (100% native BoringSSL TLS, HTTP,
//!   proxy, and connection-pool fingerprint; 0 MB bundle bloat; tracks every Desktop upgrade).
//! - Only when `CLAUDE_CODE_ENTRYPOINT === 'claude-desktop'`, the Mod intercepts engine
//!   `POST /v1/messages` and the model requests under it (skipping `/count_tokens` and
//!   `/batches`), leases a short-lived same-Team OAuth
//!   `access_token` (never `refresh_token`) + `account_uuid` over `<root>/claude-desktop-relay.sock`
//!   (0600, same-UID, identical security boundary to `pi.sock`), swaps `Authorization` and
//!   top-level `metadata.user_id.account_uuid` in place, and hands the request back to Claude's
//!   built-in `next()` fetch.
//! - On 429, concurrent requests share the rejected accounts and a small first wave on each
//!   new account. Each hook retries through the eligible same-Team queue within one deadline.
//! - A 401 never reaches Claude Code: it would not retry a request whose credential a Mod changed,
//!   the turn would end on an authentication error, and the Desktop would then expire its own
//!   sign-in (12-10). A login that is renewed has its earlier access token refused at once, so the
//!   Mod reports the 401 with the lease's `gen` and leases again naming it: `/v1/lease` never
//!   hands a refused token out again, waits for the one that replaces it, then moves the request to
//!   the next eligible same-Team member, or blocks the request without borrowing Desktop's login.
//! - The selected account may have no token to lend at all: its login cannot be read, its access ran
//!   out before the next came in, or it has to be signed in again (`Missing`). It stays the selected
//!   one and is treated as a refused one is: wait, then the queue, then stop (12-22: such a request
//!   was stopped at once, or went out on the Desktop's other login). Only when the Desktop is signed
//!   in with that very account does its own request go out.
//! - A request that is stopped comes back with the reason in words, and leaves a line in the log.
//! - Fail-Open: whenever AuthBaton is stopped, disabled, or refuses cross-Team traffic, `/v1/lease`
//!   returns `active: false` (or is unreachable) and the Mod immediately returns `next(e)`.
//! - In a terminal session (`cli`, `sdk-cli`) the Mod changes no request. Such a session follows the
//!   default login, which may be the access-only copy of a login renewed elsewhere (a cloud row, an
//!   external row): a renewal refuses the earlier access at once, and the copy in the native store
//!   is replaced only later. Claude Code reads the store again after a 401 and sends the request
//!   once more, within a second. So the Mod reports a 401 there on `POST /v1/refused` and hands it
//!   back as it came once the reply is in; the reply waits, `WAIT_NATIVE` at most, until that copy
//!   has been brought up to date. Neither a credential nor an account crosses the socket on this
//!   route, in either direction.
//! - Once an account's quota is used up the API may go on answering for a short while (a grace) and
//!   says so in headers of a 200. Claude Code then has the model wrap up, and nothing moved the
//!   session on, since only a 429 did (12-29). The Mod reports such an answer. In the Code tab the
//!   account is left as after a 429 when another can take the next request; in a terminal session
//!   `POST /v1/grace` waits for whether the default login moves (`Accounts::tick_native_grace`).
//!   Only then does the Mod leave those headers out. With nowhere to go the session is told.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const EMBED_MARKETPLACE_JSON: &str =
    include_str!("../../../integrations/claude-desktop-relay/.claude-plugin/marketplace.json");
const EMBED_PLUGIN_JSON: &str =
    include_str!("../../../integrations/claude-desktop-relay/authbaton/.claude-plugin/plugin.json");
const EMBED_HOOKS_JSON: &str =
    include_str!("../../../integrations/claude-desktop-relay/authbaton/hooks/hooks.json");
const EMBED_REGISTER_TS: &str =
    include_str!("../../../integrations/claude-desktop-relay/authbaton/hooks/register.ts");

const MANAGED_DIR: &str = "/Library/Application Support/ClaudeCode";
const MARKETPLACE_NAME: &str = "authbaton-desktop-relay";
const PLUGIN_ID: &str = "authbaton@authbaton-desktop-relay";
const VERSION_FILE: &str = ".authbaton-version";

const MAX_REQUEST_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 8 * 1024;
const MAX_CONCURRENT_CONNS: usize = 32;
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
/// Only pace the start of a handoff. A slow or lost response must not hold up the whole queue.
const PROBE_WINDOW: Duration = Duration::from_millis(1500);
/// How long a lease waits for the token that replaces a refused or a missing one: a renewal that is
/// under way lands within a second or two. With another account to move to the request moves after
/// the first; with none it stops, so it waits out the second.
const WAIT_WITH_BACKUP: Duration = Duration::from_secs(4);
const WAIT_ALONE: Duration = Duration::from_secs(15);
/// How long the report of a refused terminal request waits for the native store to be brought up
/// to date: one lease from the cloud or the source and one write, a second or two. Past this the
/// 401 goes back to Claude Code as it is. The report of one answered out of the grace waits as long
/// for one quota query and the switch after it.
pub const WAIT_NATIVE: Duration = Duration::from_secs(15);
/// Reports that may wait at once. Each holds one of the socket's connections, which the Code tab's
/// leases need too; a report past this many goes back unanswered.
const REFUSED_WAITERS: usize = 24;
const OVERRIDE_ACTIVE_TTL: Duration = Duration::from_secs(60);
const LOG_ROTATE_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InstallState {
    #[default]
    NotInstalled,
    Installed,
    NeedsUpdate,
    BlockedRemote,
}

impl InstallState {
    pub fn as_str(self) -> &'static str {
        match self {
            InstallState::NotInstalled => "not_installed",
            InstallState::Installed => "installed",
            InstallState::NeedsUpdate => "needs_update",
            InstallState::BlockedRemote => "blocked_remote",
        }
    }
}

#[derive(Clone)]
pub struct RelayAccount {
    pub id: String,
    pub label: String,
    pub account_uuid: String,
    pub org_uuid: String,
    pub access_token: String,
}

impl Drop for RelayAccount {
    fn drop(&mut self) {
        zero_string(&mut self.access_token);
    }
}

impl RelayAccount {
    /// Names this token to the Mod without being it: a lease carries it, and the report of a 401
    /// and the lease after one send it back.
    fn generation(&self) -> String {
        format!("{:x}", Sha256::digest(self.access_token.as_bytes()))[..12].to_string()
    }
}

fn zero_string(s: &mut String) {
    // SAFETY: writing zeroes into the string's UTF-8 buffer produces valid UTF-8 NUL bytes.
    unsafe {
        for byte in s.as_bytes_mut() {
            std::ptr::write_volatile(byte, 0);
        }
    }
    s.clear();
}

#[derive(Clone, Default)]
pub struct RelaySyncInput {
    pub enabled: bool,
    pub manual: bool,
    /// Set when `active` comes without a token.
    pub missing: Option<Missing>,
    /// Why there is no account to move to, as a sentence; empty while `fallbacks` has any.
    pub note: String,
    pub fable_low: Vec<String>,
    pub desktop_account_uuid: Option<String>,
    pub desktop_org_uuid: Option<String>,
    pub desktop_label: Option<String>,
    /// The selected account. Its token is empty while there is none to lend.
    pub active: Option<RelayAccount>,
    pub fallbacks: Vec<RelayAccount>,
}

/// Why the selected account has no token to lend now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// It has to be signed in again: waiting brings nothing.
    SignIn,
    /// It may come back by itself, and what is known of why.
    Soon(&'static str),
}

#[derive(Debug, Clone)]
pub enum RelayEvent {
    Switched {
        to_id: String,
    },
    Observed {
        account_id: String,
        model: Option<String>,
        /// Used percent of the five-hour and the seven-day window, from the response's headers.
        used: Option<[f64; 2]>,
        /// When the request was sent.
        at: u64,
        limited: bool,
    },
    Unauthorized {
        account_id: String,
    },
}

/// For a new destination, let one real request through, then two, then the rest. No extra API
/// requests. The tickets distinguish these responses from earlier traffic on the same account.
struct Probes {
    until: Instant,
    pending: Vec<u64>,
    accepted: usize,
}

#[derive(Default)]
struct SharedState {
    enabled: bool,
    /// The current login was explicitly selected outside the relay. Only a quota
    /// rejection may take it into the queue, never a 401 or a prior cooldown.
    manual: bool,
    /// The selected account has had no token to lend since then.
    missing: Option<(String, Instant, Missing)>,
    note: String,
    fable_low: Vec<String>,
    install_state: InstallState,
    desktop_account_uuid: Option<String>,
    desktop_org_uuid: Option<String>,
    desktop_label: Option<String>,
    active: Option<RelayAccount>,
    fallbacks: Vec<RelayAccount>,
    /// Set briefly after a 429 failover before `Accounts::tick()` activates the new native account.
    override_active: Option<(String, Instant)>,
    /// The native login Accounts is currently writing on behalf of a successful handoff.
    following: Option<String>,
    cooldowns: HashMap<String, Instant>,
    probes: HashMap<String, Probes>,
    next_probe: u64,
    /// The token of an account that the API refused (401), and when that was first reported.
    refused: HashMap<String, (String, Instant)>,
    last_switch_at: Option<u64>,
    last_error: Option<String>,
}

enum Lease<'a> {
    Give(&'a RelayAccount, bool),
    Wait,
    /// The Desktop's own login is the selected account: its request goes out as it is.
    Desktop,
    None,
}

impl SharedState {
    fn manual_primary(&self) -> Option<&RelayAccount> {
        self.active.as_ref().filter(|_| self.manual)
    }

    fn manual_exhausted(&self) -> bool {
        self.manual_primary().is_some_and(|a| self.cooling(&a.id))
    }

    fn cooling(&self, id: &str) -> bool {
        self.cooldowns
            .get(id)
            .is_some_and(|until| Instant::now() < *until)
    }

    /// Called under the same lock as candidate selection. A waiting caller holds neither a
    /// credential nor a connection and must recheck the live queue on each lease.
    fn coordinate(&mut self, id: &str, now: Instant, reply: &mut Value) {
        let handoff = self
            .effective_active()
            .is_some_and(|a| a.id != id && self.cooling(&a.id));
        if handoff {
            self.probes.entry(id.into()).or_insert_with(|| Probes {
                until: now + PROBE_WINDOW,
                pending: Vec::new(),
                accepted: 0,
            });
        }
        let Some(probes) = self.probes.get_mut(id) else {
            return;
        };
        if now >= probes.until {
            return;
        }
        let width = if probes.accepted == 0 { 1 } else { 2 };
        if probes.pending.len() >= width || probes.pending.len() + probes.accepted >= 3 {
            *reply = json!({"waiting":true});
            return;
        }
        self.next_probe += 1;
        probes.pending.push(self.next_probe);
        reply["probe"] = json!(self.next_probe);
    }

    fn finish_probe(&mut self, id: &str, ticket: u64, success: bool, headroom: bool) -> bool {
        let Some(probes) = self.probes.get_mut(id) else {
            return false;
        };
        let Some(pos) = probes.pending.iter().position(|t| *t == ticket) else {
            return false;
        };
        probes.pending.swap_remove(pos);
        if success {
            probes.accepted += 1;
            if headroom || probes.accepted == 3 {
                self.probes.remove(id);
            }
        }
        true
    }

    /// `id` answered out of the grace that follows a used-up quota. When a new request can go on
    /// with another account, or a manual login's 429 will, `id` is left as after a 429. With
    /// nowhere to go nothing changes: the session is to hear that little is left.
    fn leave_in_grace(&mut self, id: &str, fable: bool) -> bool {
        let now = Instant::now();
        let earlier = self
            .cooldowns
            .insert(id.to_owned(), now + RATE_LIMIT_COOLDOWN);
        let moves = matches!(self.lease(&[], None, now, fable),
            Lease::Give(next, backup) if next.id != id || backup);
        if moves {
            self.probes.remove(id);
        } else if let Some(until) = earlier {
            self.cooldowns.insert(id.to_owned(), until);
        } else {
            self.cooldowns.remove(id);
        }
        moves
    }

    fn same_team(&self) -> Option<bool> {
        let active = self.effective_active()?;
        if let Some(desk_org) = self.desktop_org_uuid.as_deref() {
            return Some(active.org_uuid == desk_org);
        }
        if let Some(desk_acct) = self.desktop_account_uuid.as_deref()
            && desk_acct == active.account_uuid
        {
            return Some(true);
        }
        None
    }

    fn effective_active(&self) -> Option<&RelayAccount> {
        if let Some((override_id, until)) = &self.override_active
            && Instant::now() < *until
        {
            if let Some(a) = self.active.as_ref().filter(|a| a.id == *override_id) {
                return Some(a);
            }
            if let Some(f) = self.fallbacks.iter().find(|a| a.id == *override_id) {
                return Some(f);
            }
        }
        self.active.as_ref()
    }

    fn is_relay_active(&self) -> bool {
        self.enabled
            && matches!(
                self.install_state,
                InstallState::Installed | InstallState::NeedsUpdate
            )
            && self.same_team() == Some(true)
            && self.effective_active().is_some()
    }

    /// When the token this account holds now was reported refused.
    fn refused_at(&self, account: &RelayAccount) -> Option<Instant> {
        self.refused
            .get(&account.id)
            .filter(|(generation, _)| *generation == account.generation())
            .map(|(_, at)| *at)
    }

    /// Records a refused token, unless the account has another one by now.
    fn refuse(&mut self, id: &str, generation: &str) {
        let held = self
            .active
            .iter()
            .chain(&self.fallbacks)
            .any(|a| a.id == id && (a.access_token.is_empty() || a.generation() == generation));
        if held && self.refused.get(id).is_none_or(|(g, _)| g != generation) {
            self.refused
                .insert(id.into(), (generation.into(), Instant::now()));
        }
    }

    /// Why this account has no token now, and since when.
    fn missing(&self, account: &RelayAccount) -> Option<(Instant, Missing)> {
        self.missing
            .as_ref()
            .filter(|(id, _, _)| *id == account.id)
            .map(|(_, since, why)| (*since, *why))
    }

    fn lendable(&self, account: &RelayAccount) -> bool {
        !account.access_token.is_empty() && self.refused_at(account).is_none()
    }

    /// Since when a lease waits for this account's next token; none when there is one, or when
    /// only a new sign-in brings it.
    fn waited_since(&self, account: &RelayAccount) -> Option<Instant> {
        match self.missing(account) {
            Some((since, Missing::Soon(_))) => Some(
                self.refused
                    .get(&account.id)
                    .map_or(since, |(_, at)| since.min(*at)),
            ),
            Some((_, Missing::SignIn)) => None,
            None => self.refused_at(account),
        }
    }

    fn desktop_serves(&self) -> bool {
        self.is_relay_active()
            && self.effective_active().is_some_and(|a| {
                self.missing(a).is_some()
                    && !self.cooling(&a.id)
                    && self.desktop_account_uuid.as_deref() == Some(a.account_uuid.as_str())
            })
    }

    /// What a request that must stop comes back with: a code for the log, and the words shown in
    /// Claude: what is wrong with the selected account, why no other takes over, what to do.
    fn stopped(&self, fable: bool) -> Option<(&'static str, String)> {
        let head = self.effective_active()?;
        let name = &head.label;
        const ELSE: &str = "请稍后重试，或在 AuthBaton 换到别的账号。";
        let (code, what, then) = match self.missing(head) {
            Some((_, Missing::SignIn)) => (
                "sign_in",
                format!("{name} 需要重新登录。"),
                format!("请在 AuthBaton 重新登录 {name}，或换到别的账号。"),
            ),
            Some((_, Missing::Soon(why))) => (
                "missing",
                format!("暂时拿不到 {name} 的登录：{why}。"),
                ELSE.into(),
            ),
            None if self.refused_at(head).is_some() => (
                "refused",
                format!("{name} 的登录被拒，还没等到新的登录。"),
                format!("请稍后重试；如果一直这样，在 AuthBaton 重新登录 {name}，或换到别的账号。"),
            ),
            None if self.cooling(&head.id) => {
                ("limited", format!("{name} 刚被限额。"), ELSE.into())
            }
            None => ("unavailable", format!("{name} 现在不能用。"), ELSE.into()),
        };
        let others = if self.manual_primary().is_some_and(|a| a.id == head.id) {
            "它是手动换上的，只有额度用完才会自动换号。"
        } else if !self.note.is_empty() {
            &self.note
        } else if fable
            && self
                .fallbacks
                .iter()
                .all(|a| self.fable_low.contains(&a.id))
        {
            "队列里其他账号的 Fable 额度都已见底，可以换个模型再发。"
        } else {
            "队列里的其他账号现在也不能用。"
        };
        Some((code, format!("{what}{others}{then}")))
    }

    /// Who a request is leased, in relay order; a refused token is never leased again. While the
    /// account first in line holds one, or has none, a request that has not moved past it
    /// (`named`: it met the refusal itself) waits for the token that comes next. After that it
    /// gets the next account, as a 429 gives it. With none left a managed request must stop.
    fn lease(
        &self,
        exclude: &[String],
        named: Option<&str>,
        now: Instant,
        fable: bool,
    ) -> Lease<'_> {
        if exclude.is_empty() && named.is_none() && self.desktop_serves() {
            return Lease::Desktop;
        }
        // A retry from before a manual switch must not borrow the new, private login.
        if self.fallbacks.is_empty()
            && (!exclude.is_empty() || named.is_some())
            && !self
                .active
                .as_ref()
                .is_some_and(|a| Some(a.id.as_str()) == named)
        {
            return Lease::None;
        }
        let mut ordered = self.ordered(exclude);
        if fable {
            ordered.retain(|a| !self.fable_low.contains(&a.id));
        }
        let Some(head) = ordered.first() else {
            return Lease::None;
        };
        // A 401 retry names the old account but can have an empty exclusion list.
        // It may renew that account, never borrow a newly selected private login.
        if self.manual_primary().is_some_and(|a| a.id == head.id)
            && named.is_some_and(|id| id != head.id)
        {
            return Lease::None;
        }
        let usable: Vec<&RelayAccount> = ordered
            .iter()
            .copied()
            .filter(|a| self.lendable(a))
            .collect();
        // The one waited for is the selected one, or the stand-in for it the request was refused on.
        let awaited = named
            .filter(|_| !self.lendable(head))
            .and_then(|id| ordered.iter().copied().find(|a| a.id == id))
            .unwrap_or(head);
        if let Some(at) = self.waited_since(awaited)
            && (exclude.is_empty() || named == Some(awaited.id.as_str()))
        {
            let patience = if usable.is_empty() {
                WAIT_ALONE
            } else {
                WAIT_WITH_BACKUP
            };
            if now < at + patience {
                return Lease::Wait;
            }
        }
        match usable.first() {
            Some(account) => {
                // Only advertise the possibility of a retry. Never lease a backup
                // on the first request or while renewing the manual login.
                let manual_backup = self.manual_primary().is_some_and(|a| a.id == account.id)
                    && self.fallbacks.iter().any(|a| {
                        a.org_uuid == account.org_uuid
                            && !self.cooling(&a.id)
                            && self.lendable(a)
                            && (!fable || !self.fable_low.contains(&a.id))
                    });
                Lease::Give(account, usable.len() > 1 || manual_backup)
            }
            None => Lease::None,
        }
    }

    /// Never recycle a recently rejected backup at the end of another request's queue.
    fn ordered(&self, exclude: &[String]) -> Vec<&RelayAccount> {
        if !self.is_relay_active() {
            return Vec::new();
        }
        let Some(primary) = self.effective_active() else {
            return Vec::new();
        };
        if self.manual_primary().is_some_and(|a| a.id == primary.id) {
            if exclude.is_empty() {
                return vec![primary];
            }
            if !exclude.contains(&primary.id) || !self.manual_exhausted() {
                return Vec::new();
            }
        }
        let target_org = primary.org_uuid.as_str();
        let mut all: Vec<&RelayAccount> = Vec::new();
        all.push(primary);
        if let Some(active) = self.active.as_ref()
            && !self.manual
            && active.id != primary.id
            && active.org_uuid == target_org
        {
            all.push(active);
        }
        for f in &self.fallbacks {
            if f.id != primary.id
                && f.org_uuid == target_org
                && !all.iter().any(|existing| existing.id == f.id)
            {
                all.push(f);
            }
        }
        all.retain(|a| !exclude.contains(&a.id) && !self.cooling(&a.id));
        // An independent request can still use the current login when there is no alternative
        // (including when automatic relay is off). Its 429 ends the request without a retry.
        if all.is_empty() && exclude.is_empty() {
            all.push(primary);
        }
        all
    }
}

struct BrokerContext {
    state: RwLock<SharedState>,
    events: Mutex<VecDeque<RelayEvent>>,
    relayed_count: AtomicU64,
    active_conns: AtomicUsize,
    /// Leases waiting for the token that replaces a refused one.
    waiting: AtomicUsize,
    /// A lease was answered without the selected account, which has no token.
    missed: AtomicBool,
    /// Reports of a refused terminal request, counted as they come in; each waits for an answer.
    refused_asked: AtomicU64,
    /// The last of them answered: the native store was brought up to date after it came in.
    refused_settled: AtomicU64,
    /// Reports of a terminal request answered out of the grace, the last of them answered, and
    /// whether the default login moves on.
    grace_asked: AtomicU64,
    grace_settled: AtomicU64,
    grace_moves: AtomicBool,
    /// Reports from terminal sessions, of either kind, waiting for their answer now.
    refused_waiting: AtomicUsize,
    log_path: PathBuf,
    log_lock: Mutex<()>,
}

impl BrokerContext {
    fn push_event(&self, event: RelayEvent) {
        let mut queue = self.events.lock().unwrap();
        if queue.len() >= 128 {
            queue.pop_front();
        }
        queue.push_back(event);
    }

    fn write_diag_log(&self, entry: &Value) {
        let _guard = self.log_lock.lock().unwrap();
        if let Some(parent) = self.log_path.parent() {
            let _ = fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent);
        }
        if let Ok(meta) = fs::metadata(&self.log_path)
            && meta.len() >= LOG_ROTATE_BYTES
        {
            let rotated = self.log_path.with_extension("log.1");
            let _ = fs::rename(&self.log_path, rotated);
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.log_path)
        {
            let _ = writeln!(file, "{entry}");
        }
    }
}

enum AdminOp {
    Install { auto_enable: bool },
    Uninstall,
}

struct AdminJob {
    op: AdminOp,
    handle: JoinHandle<Result<(), String>>,
}

/// No broker lock is held while the native store is written. Clear the marker even if writing
/// fails or the selection is no longer eligible.
pub struct NativeFollow(Arc<BrokerContext>);

impl Drop for NativeFollow {
    fn drop(&mut self) {
        self.0.state.write().unwrap().following = None;
    }
}

pub struct Runtime {
    enabled: bool,
    root: Option<PathBuf>,
    home: Option<PathBuf>,
    sock_path: Option<PathBuf>,
    ctx: Option<Arc<BrokerContext>>,
    stop: Arc<AtomicBool>,
    listener_thread: Option<JoinHandle<()>>,
    admin_job: Option<AdminJob>,
    last_install_check: Option<Instant>,
    auto_enable_ready: bool,
}

impl Runtime {
    /// Inert runtime for tests: never binds a socket or touches `/Library/Application Support/ClaudeCode`.
    pub fn off() -> Self {
        Self {
            enabled: false,
            root: None,
            home: None,
            sock_path: None,
            ctx: None,
            stop: Arc::new(AtomicBool::new(false)),
            listener_thread: None,
            admin_job: None,
            last_install_check: None,
            auto_enable_ready: false,
        }
    }

    /// Starts the dedicated Unix socket accept thread under `<root>/claude-desktop-relay.sock`.
    pub fn start(root: &Path, home: &Path) -> Self {
        let desktop_dir = root.join("claude-desktop");
        if fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&desktop_dir)
            .is_err()
        {
            return Self::off();
        }
        let sock_path = root.join("claude-desktop-relay.sock");
        let Ok(listener) = crate::platform::bind_socket(&sock_path) else {
            return Self::off();
        };
        if listener.set_nonblocking(true).is_err() {
            return Self::off();
        }
        let remote_settings = home.join(".claude/remote-settings.json");
        let install_state = inspect_install_state_at(Path::new(MANAGED_DIR), &remote_settings);
        let ctx = Arc::new(BrokerContext {
            state: RwLock::new(SharedState {
                install_state,
                ..SharedState::default()
            }),
            events: Mutex::new(VecDeque::new()),
            relayed_count: AtomicU64::new(0),
            active_conns: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            missed: AtomicBool::new(false),
            refused_asked: AtomicU64::new(0),
            refused_settled: AtomicU64::new(0),
            grace_asked: AtomicU64::new(0),
            grace_settled: AtomicU64::new(0),
            grace_moves: AtomicBool::new(false),
            refused_waiting: AtomicUsize::new(0),
            log_path: desktop_dir.join("relay.log"),
            log_lock: Mutex::new(()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_ctx = ctx.clone();
        let handle = std::thread::spawn(move || accept_loop(listener, thread_ctx, thread_stop));
        Self {
            enabled: true,
            root: Some(root.to_path_buf()),
            home: Some(home.to_path_buf()),
            sock_path: Some(sock_path),
            ctx: Some(ctx),
            stop,
            listener_thread: Some(handle),
            admin_job: None,
            last_install_check: Some(Instant::now()),
            auto_enable_ready: false,
        }
    }

    /// The account a Code-tab request goes out on now (usage attribution): the first candidate
    /// whose token has not been refused, as `/v1/lease` without exclusions gives. None while
    /// seamless switching is off or lends nothing, when the Desktop's own request goes out.
    pub fn leased_id(&self) -> Option<String> {
        let state = self.ctx.as_ref()?.state.read().ok()?;
        if state.desktop_serves() {
            return None;
        }
        state
            .ordered(&[])
            .into_iter()
            .find(|account| state.lendable(account))
            .map(|account| account.id.clone())
    }

    pub fn is_active_runtime(&self) -> bool {
        self.enabled && self.ctx.is_some()
    }

    pub fn begin_follow(&self, id: &str) -> Option<NativeFollow> {
        let ctx = self.ctx.as_ref()?;
        let mut state = ctx.state.write().unwrap();
        if state.following.is_some()
            || !state.is_relay_active()
            || state.cooling(id)
            || !state.effective_active().is_some_and(|a| a.id == id)
            || !state.fallbacks.iter().any(|a| a.id == id)
        {
            return None;
        }
        state.following = Some(id.into());
        Some(NativeFollow(ctx.clone()))
    }

    /// A card was used on `id`: it is no longer out of quota, and requests that moved on from it
    /// meanwhile come back.
    pub fn refilled(&self, id: &str) {
        let Some(ctx) = &self.ctx else {
            return;
        };
        let mut state = ctx.state.write().unwrap();
        state.cooldowns.remove(id);
        if state.active.as_ref().is_some_and(|a| a.id == id) {
            state.override_active = None;
        }
    }

    /// A lease is waiting for the token that replaces a refused one.
    pub fn waiting(&self) -> bool {
        self.ctx
            .as_ref()
            .is_some_and(|ctx| ctx.waiting.load(Ordering::Relaxed) > 0)
    }

    /// Whether a lease went without the selected account's token since this was last asked.
    pub fn take_missed(&self) -> bool {
        self.ctx
            .as_ref()
            .is_some_and(|ctx| ctx.missed.swap(false, Ordering::Relaxed))
    }

    /// A runtime with its shared state and no socket, for tests of what `Accounts` does with it.
    #[cfg(test)]
    pub fn detached() -> Self {
        let ctx = BrokerContext {
            state: RwLock::new(SharedState {
                install_state: InstallState::Installed,
                ..SharedState::default()
            }),
            events: Mutex::new(VecDeque::new()),
            relayed_count: AtomicU64::new(0),
            active_conns: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            missed: AtomicBool::new(false),
            refused_asked: AtomicU64::new(0),
            refused_settled: AtomicU64::new(0),
            grace_asked: AtomicU64::new(0),
            grace_settled: AtomicU64::new(0),
            grace_moves: AtomicBool::new(false),
            refused_waiting: AtomicUsize::new(0),
            log_path: std::env::temp_dir().join("authbaton-detached-relay.log"),
            log_lock: Mutex::new(()),
        };
        let mut runtime = Self::off();
        runtime.enabled = true;
        runtime.ctx = Some(Arc::new(ctx));
        runtime
    }

    /// As the Mod's report of a refused terminal request comes in: the ticket it waits on.
    #[cfg(test)]
    pub fn report_refused(&self) -> u64 {
        let ctx = self.ctx.as_ref().unwrap();
        ctx.refused_asked.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The latest report of a refused terminal request, while any is unanswered.
    pub fn refused_pending(&self) -> Option<u64> {
        let ctx = self.ctx.as_ref()?;
        let asked = ctx.refused_asked.load(Ordering::Acquire);
        (asked > ctx.refused_settled.load(Ordering::Acquire)).then_some(asked)
    }

    /// Answers every such report up to `ticket`.
    pub fn settle_refused(&self, ticket: u64) {
        if let Some(ctx) = &self.ctx {
            ctx.refused_settled.fetch_max(ticket, Ordering::AcqRel);
        }
    }

    /// The latest report of a terminal request answered out of the grace, while any is unanswered.
    pub fn grace_pending(&self) -> Option<u64> {
        let ctx = self.ctx.as_ref()?;
        let asked = ctx.grace_asked.load(Ordering::Acquire);
        (asked > ctx.grace_settled.load(Ordering::Acquire)).then_some(asked)
    }

    /// Answers every such report up to `ticket`: whether the default login moves on.
    pub fn settle_grace(&self, ticket: u64, moves: bool) {
        if let Some(ctx) = &self.ctx {
            ctx.grace_moves.store(moves, Ordering::Release);
            ctx.grace_settled.fetch_max(ticket, Ordering::AcqRel);
        }
    }

    pub fn refresh_install_state(&mut self) -> InstallState {
        let Some(ctx) = &self.ctx else {
            return InstallState::NotInstalled;
        };
        let Some(home) = &self.home else {
            return InstallState::NotInstalled;
        };
        let remote_settings = home.join(".claude/remote-settings.json");
        let state = inspect_install_state_at(Path::new(MANAGED_DIR), &remote_settings);
        ctx.state.write().unwrap().install_state = state;
        self.last_install_check = Some(Instant::now());
        state
    }

    pub fn start_install(&mut self, auto_enable: bool) -> Result<(), &'static str> {
        let Some(root) = self.root.clone() else {
            return Err("Claude 桌面无感换号服务未启动");
        };
        if self.ctx.is_none() {
            return Err("Claude 桌面无感换号服务未启动");
        }
        if self.admin_job.is_some() {
            return Err("正在安装或卸载插件，请稍候");
        }
        let state = self.refresh_install_state();
        if state == InstallState::BlockedRemote {
            return Err("当前组织启用了云端托管配置，无法使用本机插件注册");
        }
        if let Some(ctx) = &self.ctx {
            ctx.state.write().unwrap().last_error = None;
        }
        let stage_parent = root.join("claude-desktop");
        let handle = std::thread::spawn(move || run_admin_install(&stage_parent));
        self.admin_job = Some(AdminJob {
            op: AdminOp::Install { auto_enable },
            handle,
        });
        Ok(())
    }

    pub fn start_uninstall(&mut self) -> Result<(), &'static str> {
        let Some(root) = self.root.clone() else {
            return Err("Claude 桌面无感换号服务未启动");
        };
        let Some(ctx) = &self.ctx else {
            return Err("Claude 桌面无感换号服务未启动");
        };
        if self.admin_job.is_some() {
            return Err("正在安装或卸载插件，请稍候");
        }
        {
            let mut state = ctx.state.write().unwrap();
            state.enabled = false;
            state.active = None;
            state.fallbacks.clear();
            state.override_active = None;
            state.probes.clear();
            state.last_error = None;
        }
        let stage_parent = root.join("claude-desktop");
        let handle = std::thread::spawn(move || run_admin_uninstall(&stage_parent));
        self.admin_job = Some(AdminJob {
            op: AdminOp::Uninstall,
            handle,
        });
        Ok(())
    }

    /// Updates runtime state from `Accounts`. When disabled, drops all in-memory tokens immediately.
    pub fn sync(&mut self, input: RelaySyncInput) {
        let Some(ctx) = &self.ctx else {
            return;
        };
        let mut state = ctx.state.write().unwrap();
        state.enabled = input.enabled;
        let now = Instant::now();
        state.cooldowns.retain(|_, until| *until > now);
        let changed = input.active.as_ref().map(|a| &a.id) != state.active.as_ref().map(|a| &a.id)
            || input.manual != state.manual;
        // While the native login catches up to B, requests may already be trying C or using it.
        // Only an independent change of selection invalidates that progress.
        let new_selection = changed
            && (input.manual
                || !input
                    .active
                    .as_ref()
                    .is_some_and(|a| state.following.as_ref() == Some(&a.id)));
        state.probes.retain(|id, p| {
            input.enabled
                && now < p.until + RATE_LIMIT_COOLDOWN
                && (input
                    .active
                    .as_ref()
                    .is_some_and(|a| &a.id == id && !input.manual)
                    || (!new_selection && input.fallbacks.iter().any(|a| &a.id == id)))
        });
        if input.manual
            && changed
            && let Some(a) = &input.active
        {
            state.cooldowns.remove(&a.id);
        }
        state.manual = input.manual;
        // How long it has been missing goes on from one look to the next, whatever the reason.
        let since = state.missing.take().map(|(id, since, _)| (id, since));
        state.missing = input
            .active
            .as_ref()
            .filter(|_| input.enabled)
            .zip(input.missing)
            .map(|(a, why)| {
                let since = since
                    .filter(|(id, _)| *id == a.id)
                    .map_or(now, |(_, at)| at);
                (a.id.clone(), since, why)
            });
        state.note = input.note;
        state.fable_low = input.fable_low;
        state.desktop_account_uuid = input.desktop_account_uuid;
        state.desktop_org_uuid = input.desktop_org_uuid;
        state.desktop_label = input.desktop_label;
        if input.enabled {
            if let Some((override_id, _)) = &state.override_active
                && (new_selection || !input.fallbacks.iter().any(|a| a.id == *override_id))
            {
                state.override_active = None;
            }
            state.active = input.active;
            state.fallbacks = input.fallbacks;
            // None for one without a token now: the refused one may be what it comes back with.
            let held: Vec<(String, Option<String>)> = state
                .active
                .iter()
                .chain(&state.fallbacks)
                .map(|a| {
                    let generation = (!a.access_token.is_empty()).then(|| a.generation());
                    (a.id.clone(), generation)
                })
                .collect();
            state.refused.retain(|id, (generation, _)| {
                held.iter()
                    .any(|(i, g)| i == id && g.as_ref().is_none_or(|g| g == generation))
            });
        } else {
            state.active = None;
            state.fallbacks.clear();
            state.override_active = None;
            state.cooldowns.clear();
            state.refused.clear();
        }
    }

    /// Polls background admin jobs and periodic install-state inspection.
    /// Returns `true` once if an install job with `auto_enable` just succeeded.
    pub fn poll(&mut self) -> bool {
        if self
            .admin_job
            .as_ref()
            .is_some_and(|j| j.handle.is_finished())
        {
            let job = self.admin_job.take().unwrap();
            let result = job
                .handle
                .join()
                .unwrap_or_else(|_| Err("插件配置过程异常中断".to_string()));
            let install_state = self.refresh_install_state();
            if let Some(ctx) = &self.ctx {
                let mut state = ctx.state.write().unwrap();
                match result {
                    Ok(()) => {
                        state.last_error = None;
                        if matches!(job.op, AdminOp::Install { auto_enable: true })
                            && install_state == InstallState::Installed
                        {
                            self.auto_enable_ready = true;
                        }
                    }
                    Err(msg) => {
                        state.last_error = (msg != ADMIN_CANCELLED).then_some(msg);
                    }
                }
            }
        }
        if self.ctx.is_some()
            && self
                .last_install_check
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
        {
            self.refresh_install_state();
        }
        std::mem::take(&mut self.auto_enable_ready)
    }

    pub fn drain_events(&mut self) -> Vec<RelayEvent> {
        let Some(ctx) = &self.ctx else {
            return Vec::new();
        };
        let mut queue = ctx.events.lock().unwrap();
        queue.drain(..).collect()
    }

    pub fn snapshot(&self, config_enabled: bool) -> Value {
        let Some(ctx) = &self.ctx else {
            return json!({
                "enabled": false,
                "install_state": "not_installed",
                "state": "off",
                "message": "Claude 桌面 Code 无感换号未启用",
                "active_label": Value::Null,
                "same_team": Value::Null,
                "busy": false,
                "last_error": Value::Null,
                "relayed_count": 0,
                "last_switch_at": Value::Null,
            });
        };
        let state = ctx.state.read().unwrap();
        let busy_kind = self.admin_job.as_ref().map(|j| match j.op {
            AdminOp::Install { .. } => "installing",
            AdminOp::Uninstall => "uninstalling",
        });
        let same_team = state.same_team();
        let active_label = state.effective_active().map(|a| a.label.clone());
        let (phase, message) = if let Some(kind) = busy_kind {
            if kind == "installing" {
                (
                    "installing",
                    "正在安装系统插件，请在系统弹窗输入管理员密码…".to_string(),
                )
            } else {
                (
                    "uninstalling",
                    "正在卸载系统插件，请在系统弹窗输入管理员密码…".to_string(),
                )
            }
        } else if state.install_state == InstallState::BlockedRemote {
            (
                "blocked_remote",
                "当前组织启用了云端托管策略，无法使用本机插件无感换号".to_string(),
            )
        } else if let Some(err) = state.last_error.as_ref() {
            ("error", err.clone())
        } else if !config_enabled {
            (
                "off",
                if state.install_state == InstallState::NeedsUpdate {
                    "系统插件有新版本，开启时会自动更新".to_string()
                } else {
                    "同 Team 账号不重启桌面、对话不中断".to_string()
                },
            )
        } else if state.install_state == InstallState::NotInstalled {
            ("error", "系统插件未安装，请重新开启完成安装".to_string())
        } else if same_team == Some(false) {
            (
                "team_mismatch",
                "当前选中的 Claude 账号与桌面不在同一 Team，已自动回退官方登录".to_string(),
            )
        } else if state.is_relay_active() {
            let label = active_label.as_deref().unwrap_or("当前账号");
            ("active", format!("已开启 · 当前账号 {label}"))
        } else if state.effective_active().is_none() {
            (
                "waiting_account",
                "请先登录至少一个同 Team 的 Code 账号，即可无感换号".to_string(),
            )
        } else {
            (
                "waiting_account",
                "等待识别同 Team 的 Claude 桌面账号，暂时回退默认登录".to_string(),
            )
        };
        json!({
            "enabled": config_enabled,
            "install_state": state.install_state.as_str(),
            "state": phase,
            "message": message,
            "active_label": active_label,
            "same_team": same_team,
            "busy": busy_kind.is_some(),
            "last_error": state.last_error,
            "relayed_count": ctx.relayed_count.load(Ordering::Relaxed),
            "last_switch_at": state.last_switch_at,
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(ctx) = &self.ctx {
            let mut state = ctx.state.write().unwrap();
            state.enabled = false;
            state.active = None;
            state.fallbacks.clear();
            state.override_active = None;
            state.cooldowns.clear();
            state.probes.clear();
        }
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        if let Some(job) = self.admin_job.take() {
            let _ = job.handle.join();
        }
        if let Some(path) = self.sock_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

// ------------------------------------------------------------------------ Mod version & installation

pub fn mod_version() -> String {
    let mut hasher = Sha256::new();
    for piece in [
        EMBED_MARKETPLACE_JSON,
        EMBED_PLUGIN_JSON,
        EMBED_HOOKS_JSON,
        EMBED_REGISTER_TS,
    ] {
        hasher.update(piece.as_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())[..12].to_string()
}

pub fn inspect_install_state_at(managed_dir: &Path, remote_settings: &Path) -> InstallState {
    if let Ok(raw) = fs::read_to_string(remote_settings)
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
        && !map.is_empty()
    {
        return InstallState::BlockedRemote;
    }
    let settings_path = managed_dir.join("managed-settings.json");
    let relay_dir = managed_dir.join(MARKETPLACE_NAME);
    let register_ts = relay_dir.join("authbaton/hooks/register.ts");
    let Ok(settings_raw) = fs::read_to_string(&settings_path) else {
        return InstallState::NotInstalled;
    };
    let Ok(Value::Object(settings)) = serde_json::from_str::<Value>(&settings_raw) else {
        return InstallState::NotInstalled;
    };
    let has_mkt = settings
        .get("extraKnownMarketplaces")
        .and_then(Value::as_object)
        .is_some_and(|m| m.contains_key(MARKETPLACE_NAME));
    let has_plugin = settings
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .and_then(|m| m.get(PLUGIN_ID))
        .and_then(Value::as_bool)
        == Some(true);
    if !has_mkt || !has_plugin || !register_ts.is_file() {
        return InstallState::NotInstalled;
    }
    let merge_ok = settings
        .get("parentSettingsBehavior")
        .and_then(Value::as_str)
        == Some("merge");
    let installed_version = fs::read_to_string(relay_dir.join(VERSION_FILE))
        .ok()
        .map(|s| s.trim().to_string());
    if merge_ok && installed_version.as_deref() == Some(mod_version().as_str()) {
        InstallState::Installed
    } else {
        InstallState::NeedsUpdate
    }
}

fn merge_managed_settings(existing: Option<&str>, marketplace_path: &str) -> Result<String, String> {
    let mut root: Map<String, Value> = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => serde_json::from_str::<Value>(text)
            .map_err(|_| "现有的 managed-settings.json 格式无效，未覆盖".to_string())?
            .as_object()
            .cloned()
            .ok_or_else(|| "现有的 managed-settings.json 不是 JSON 对象，未覆盖".to_string())?,
        None => Map::new(),
    };
    root.entry("parentSettingsBehavior".to_string())
        .or_insert_with(|| Value::String("merge".to_string()));
    let marketplaces = root
        .entry("extraKnownMarketplaces".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(mkt_map) = marketplaces.as_object_mut() else {
        return Err("managed-settings.json 中的 extraKnownMarketplaces 格式无效".to_string());
    };
    mkt_map.insert(
        MARKETPLACE_NAME.to_string(),
        json!({
            "source": {
                "source": "directory",
                "path": marketplace_path,
            }
        }),
    );
    let enabled = root
        .entry("enabledPlugins".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(enabled_map) = enabled.as_object_mut() else {
        return Err("managed-settings.json 中的 enabledPlugins 格式无效".to_string());
    };
    enabled_map.insert(PLUGIN_ID.to_string(), Value::Bool(true));
    let mut out = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|_| "无法序列化 managed-settings.json".to_string())?;
    out.push('\n');
    Ok(out)
}

fn unmerge_managed_settings(existing: &str) -> Result<Option<String>, String> {
    let trimmed = existing.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut root = serde_json::from_str::<Value>(trimmed)
        .map_err(|_| "现有的 managed-settings.json 格式无效，未修改".to_string())?
        .as_object()
        .cloned()
        .ok_or_else(|| "现有的 managed-settings.json 不是 JSON 对象，未修改".to_string())?;
    if let Some(mkt_map) = root
        .get_mut("extraKnownMarketplaces")
        .and_then(Value::as_object_mut)
    {
        mkt_map.remove(MARKETPLACE_NAME);
        if mkt_map.is_empty() {
            root.remove("extraKnownMarketplaces");
        }
    }
    if let Some(enabled_map) = root
        .get_mut("enabledPlugins")
        .and_then(Value::as_object_mut)
    {
        enabled_map.remove(PLUGIN_ID);
        if enabled_map.is_empty() {
            root.remove("enabledPlugins");
        }
    }
    let only_merge = root.len() == 1
        && root
            .get("parentSettingsBehavior")
            .and_then(Value::as_str)
            == Some("merge");
    if root.is_empty() || only_merge {
        return Ok(None);
    }
    let mut out = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|_| "无法序列化 managed-settings.json".to_string())?;
    out.push('\n');
    Ok(Some(out))
}

struct StageCleanup(PathBuf);
impl Drop for StageCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_staged_mod(stage_dir: &Path) -> Result<(), String> {
    let mkt = stage_dir.join(MARKETPLACE_NAME);
    let mkt_meta = mkt.join(".claude-plugin");
    let plugin_meta = mkt.join("authbaton/.claude-plugin");
    let hooks_dir = mkt.join("authbaton/hooks");
    for dir in [&mkt_meta, &plugin_meta, &hooks_dir] {
        fs::create_dir_all(dir).map_err(|_| "无法创建插件暂存目录".to_string())?;
    }
    fs::write(mkt_meta.join("marketplace.json"), EMBED_MARKETPLACE_JSON)
        .map_err(|_| "无法写入 marketplace.json".to_string())?;
    fs::write(plugin_meta.join("plugin.json"), EMBED_PLUGIN_JSON)
        .map_err(|_| "无法写入 plugin.json".to_string())?;
    fs::write(hooks_dir.join("hooks.json"), EMBED_HOOKS_JSON)
        .map_err(|_| "无法写入 hooks.json".to_string())?;
    fs::write(hooks_dir.join("register.ts"), EMBED_REGISTER_TS)
        .map_err(|_| "无法写入 register.ts".to_string())?;
    fs::write(mkt.join(VERSION_FILE), format!("{}\n", mod_version()))
        .map_err(|_| "无法写入插件版本标记".to_string())?;
    Ok(())
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

// The one line macOS lets an app add under "AuthBaton 想要进行更改。" in its administrator password prompt (12-01).
const INSTALL_PROMPT: &str = "为 Claude 桌面安装 Code 无感换号插件到系统目录，可随时卸载。";
const UNINSTALL_PROMPT: &str = "从系统目录卸载 Claude 桌面的 Code 无感换号插件。";
// 取消 in that prompt changes nothing and is not reported: no error line, no second prompt, 无感换号 stays off (12-01).
const ADMIN_CANCELLED: &str = "已取消管理员授权，未修改系统文件";

fn run_osascript_admin(shell_script: &str, prompt: &str) -> Result<(), String> {
    let output = Command::new("/usr/bin/osascript")
        .env_clear()
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges",
            "-e",
            "end run",
            "--",
            shell_script,
            prompt,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| "无法唤起 macOS 管理员授权窗口".to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("User canceled") || stderr.contains("(-128)") {
        Err(ADMIN_CANCELLED.to_string())
    } else {
        Err("系统目录写入未完成，请重试管理员授权".to_string())
    }
}

/// The lines that put a staged managed-settings.json in place of `target`: copied beside it,
/// given to root when asked, made readable, then moved over it.
fn settings_step(staged: &Path, target: &str, with_chown: bool) -> String {
    let tmp = sh_quote(&format!("{target}.tmp"));
    let chown = if with_chown {
        format!("/usr/sbin/chown root:wheel {tmp}\n")
    } else {
        String::new()
    };
    format!(
        "/bin/cp {src} {tmp}\n\
         {chown}\
         /bin/chmod 0644 {tmp}\n\
         /bin/mv {tmp} {dst}",
        src = sh_quote(&staged.to_string_lossy()),
        dst = sh_quote(target),
    )
}

fn build_install_script(
    managed_dir: &str,
    staged_mkt: &Path,
    staged_settings: &Path,
    with_chown: bool,
) -> String {
    let target_mkt = format!("{managed_dir}/{MARKETPLACE_NAME}");
    let target_mkt_tmp = format!("{target_mkt}.tmp");
    let target_settings = format!("{managed_dir}/managed-settings.json");
    let chown_mkt = if with_chown {
        format!("/usr/sbin/chown -R root:wheel {}\n", sh_quote(&target_mkt_tmp))
    } else {
        String::new()
    };
    format!(
        "set -e\n\
         /bin/mkdir -p {managed}\n\
         /bin/rm -rf {mkt_tmp}\n\
         /bin/cp -R {src_mkt} {mkt_tmp}\n\
         {chown_mkt}\
         /bin/chmod -R a+rX,go-w {mkt_tmp}\n\
         /bin/rm -rf {mkt}\n\
         /bin/mv {mkt_tmp} {mkt}\n\
         {settings}",
        managed = sh_quote(managed_dir),
        mkt_tmp = sh_quote(&target_mkt_tmp),
        src_mkt = sh_quote(&staged_mkt.to_string_lossy()),
        mkt = sh_quote(&target_mkt),
        settings = settings_step(staged_settings, &target_settings, with_chown),
    )
}

fn build_uninstall_script(
    managed_dir: &str,
    staged_settings: Option<&Path>,
    with_chown: bool,
) -> String {
    let target_mkt = format!("{managed_dir}/{MARKETPLACE_NAME}");
    let target_settings = format!("{managed_dir}/managed-settings.json");
    let settings = if let Some(staged) = staged_settings {
        settings_step(staged, &target_settings, with_chown)
    } else {
        format!(
            "/bin/rm -f {dst}\n\
             /bin/rmdir {managed} 2>/dev/null || true",
            dst = sh_quote(&target_settings),
            managed = sh_quote(managed_dir),
        )
    };
    format!(
        "set -e\n\
         /bin/rm -rf {mkt}\n\
         {settings}",
        mkt = sh_quote(&target_mkt),
    )
}

fn run_admin_install(stage_parent: &Path) -> Result<(), String> {
    let stage_dir = stage_parent.join(format!("relay-stage-install-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&stage_dir)
        .map_err(|_| "无法创建插件安装暂存目录".to_string())?;
    let _cleanup = StageCleanup(stage_dir.clone());
    write_staged_mod(&stage_dir)?;

    let managed_settings_path = Path::new(MANAGED_DIR).join("managed-settings.json");
    let existing = match fs::read_to_string(&managed_settings_path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err("无法读取现有 managed-settings.json".to_string()),
    };
    let target_mkt = format!("{MANAGED_DIR}/{MARKETPLACE_NAME}");
    let merged = merge_managed_settings(existing.as_deref(), &target_mkt)?;
    let staged_settings = stage_dir.join("managed-settings.json");
    fs::write(&staged_settings, merged)
        .map_err(|_| "无法写入暂存 managed-settings.json".to_string())?;

    let staged_mkt = stage_dir.join(MARKETPLACE_NAME);
    let script = build_install_script(MANAGED_DIR, &staged_mkt, &staged_settings, true);
    run_osascript_admin(&script, INSTALL_PROMPT)
}

fn run_admin_uninstall(stage_parent: &Path) -> Result<(), String> {
    let stage_dir = stage_parent.join(format!("relay-stage-uninstall-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&stage_dir)
        .map_err(|_| "无法创建插件卸载暂存目录".to_string())?;
    let _cleanup = StageCleanup(stage_dir.clone());

    let managed_settings_path = Path::new(MANAGED_DIR).join("managed-settings.json");
    let remaining_settings = match fs::read_to_string(&managed_settings_path) {
        Ok(text) => unmerge_managed_settings(&text)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err("无法读取现有 managed-settings.json".to_string()),
    };

    let staged_settings = if let Some(json_text) = remaining_settings {
        let path = stage_dir.join("managed-settings.json");
        fs::write(&path, json_text)
            .map_err(|_| "无法写入卸载后配置暂存文件".to_string())?;
        Some(path)
    } else {
        None
    };

    let script = build_uninstall_script(MANAGED_DIR, staged_settings.as_deref(), true);
    run_osascript_admin(&script, UNINSTALL_PROMPT)
}

// ------------------------------------------------------------------------ Local Unix socket broker

struct ConnGuard(Arc<BrokerContext>);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.active_conns.fetch_sub(1, Ordering::Relaxed);
    }
}

fn accept_loop(listener: UnixListener, ctx: Arc<BrokerContext>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                if ctx.active_conns.fetch_add(1, Ordering::Relaxed) >= MAX_CONCURRENT_CONNS {
                    ctx.active_conns.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let worker_ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _guard = ConnGuard(worker_ctx.clone());
                    let _ = handle_connection(stream, &worker_ctx);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[derive(Deserialize, Default)]
struct LeaseRequest {
    /// Only clients which understand the wait reply and can return a probe ticket opt in.
    #[serde(default)]
    coordinate: bool,
    /// Remaining time when a 401 renewal follows a 429 in the same hook.
    #[serde(default)]
    remaining_ms: Option<u64>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    exclude: Vec<String>,
    /// The lease this request used before, whose token got a 401.
    #[serde(default)]
    refused: Option<Refused>,
}

#[derive(Deserialize)]
struct Refused {
    id: String,
    #[serde(default)]
    r#gen: String,
}

struct Waiting<'a>(&'a AtomicUsize);
impl<'a> Waiting<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The Mod also sends `switched_from`, the label it moved away from, which nothing here reads.
#[derive(Deserialize)]
struct OutcomeRequest {
    id: String,
    status: u16,
    #[serde(default)]
    probe: Option<u64>,
    /// Which model request it was: `messages`, `thread` or `other`. The Mod sends it from 2.0.8.
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    ms: Option<u64>,
    #[serde(default)]
    uid_rewritten: bool,
    #[serde(default)]
    switched: bool,
    #[serde(default)]
    rl_status: Option<String>,
    #[serde(default)]
    rl_5h: Option<f64>,
    #[serde(default)]
    rl_7d: Option<f64>,
    /// The `gen` of the lease the request went out on.
    #[serde(default)]
    r#gen: Option<String>,
    /// The answer came out of the grace that follows a used-up quota. Sent from 2.0.9.
    #[serde(default)]
    grace: bool,
}

enum Route {
    Lease,
    Outcome,
    Refused,
    Grace,
}

/// The kind of terminal session a report came from, all that is noted of it.
fn terminal_entry(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["entry"].as_str().map(str::to_string))
        .filter(|e| matches!(e.as_str(), "cli" | "sdk-cli"))
}

fn handle_connection(mut stream: UnixStream, ctx: &BrokerContext) -> io::Result<()> {
    // An accepted socket inherits the listener's non-blocking flag on macOS.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    crate::platform::same_user(&stream)?;

    let (status, payload) = match read_request(&mut stream) {
        Ok((Route::Lease, body)) => {
            let req = if body.is_empty() {
                LeaseRequest::default()
            } else {
                match serde_json::from_slice::<LeaseRequest>(&body) {
                    Ok(r) => r,
                    Err(_) => {
                        return write_json_reply(
                            &mut stream,
                            "400 Bad Request",
                            &json!({"error": "invalid lease request"}),
                        );
                    }
                }
            };
            let named = req.refused.as_ref().filter(|r| !r.r#gen.is_empty());
            if let Some(refused) = named {
                ctx.state
                    .write()
                    .unwrap()
                    .refuse(&refused.id, &refused.r#gen);
            }
            let named = named.map(|r| r.id.as_str());
            let fable = req
                .model
                .as_deref()
                .is_some_and(|m| m.to_ascii_lowercase().contains("fable"));
            // The requests that end here: one that moves on from a 429 has that answer to give.
            let last = req.exclude.is_empty() || named.is_some();
            let started = Instant::now();
            let mut waiting = None;
            let mut reason = None;
            let mut without;
            let reply = loop {
                {
                    let mut state = ctx.state.write().unwrap();
                    let now = Instant::now();
                    without = matches!(state.missing, Some((_, _, Missing::Soon(_))));
                    match state.lease(&req.exclude, named, now, fable) {
                        Lease::Give(account, has_fallback) => {
                            let id = account.id.clone();
                            let mut reply = json!({
                                "active": true,
                                "id": account.id,
                                "label": account.label,
                                "account_uuid": account.account_uuid,
                                "access_token": account.access_token,
                                "has_fallback": has_fallback,
                                "gen": account.generation(),
                            });
                            if req.coordinate {
                                state.coordinate(&id, now, &mut reply);
                            }
                            break reply;
                        }
                        Lease::Desktop => break json!({"active":false,"blocked":false}),
                        Lease::Wait
                            if req
                                .remaining_ms
                                .is_none_or(|ms| started.elapsed() < Duration::from_millis(ms)) => {
                        }
                        Lease::None | Lease::Wait => {
                            let blocked = state.is_relay_active();
                            let mut reply = json!({"active":false,"blocked":blocked});
                            if blocked
                                && last
                                && let Some((code, words)) = state.stopped(fable)
                            {
                                reason = Some(code);
                                reply["message"] = json!(words);
                            }
                            break reply;
                        }
                    }
                }
                waiting.get_or_insert_with(|| Waiting::new(&ctx.waiting));
                std::thread::sleep(Duration::from_millis(25));
            };
            if without {
                ctx.missed.store(true, Ordering::Relaxed);
            }
            if let Some(reason) = reason {
                ctx.write_diag_log(&json!({
                    "at": unix_secs(),
                    "path": "/v1/lease",
                    "blocked": true,
                    "reason": reason,
                    "model": req.model.filter(|m| m.len() <= 128),
                    "waited_ms": started.elapsed().as_millis() as u64,
                }));
            }
            ("200 OK", reply)
        }
        Ok((Route::Outcome, body)) => match serde_json::from_slice::<OutcomeRequest>(&body) {
            Ok(outcome) if !outcome.id.is_empty() && outcome.id.len() <= 128 => {
                let (promoted, moves) = apply_outcome(ctx, outcome);
                (
                    "200 OK",
                    json!({"ok": true, "promoted": promoted, "moves": moves}),
                )
            }
            _ => ("400 Bad Request", json!({"error": "invalid outcome"})),
        },
        Ok((Route::Refused, body)) => {
            // Answered by `Accounts::tick_native_refused`, so the session that was refused reads
            // the login again no sooner than the native store holds the one in force.
            let entry = terminal_entry(&body);
            let started = Instant::now();
            let waiter = Waiting::new(&ctx.refused_waiting);
            let settled = ctx.refused_waiting.load(Ordering::Relaxed) <= REFUSED_WAITERS && {
                let ticket = ctx.refused_asked.fetch_add(1, Ordering::AcqRel) + 1;
                await_settled(&ctx.refused_settled, ticket, WAIT_NATIVE)
            };
            drop(waiter);
            ctx.write_diag_log(&json!({
                "at": unix_secs(),
                "path": "/v1/refused",
                "entry": entry,
                "ms": started.elapsed().as_millis() as u64,
                "settled": settled,
            }));
            ("200 OK", json!({"settled": settled}))
        }
        Ok((Route::Grace, body)) => {
            // Answered by `Accounts::tick_native_grace`.
            let entry = terminal_entry(&body);
            let started = Instant::now();
            let waiter = Waiting::new(&ctx.refused_waiting);
            let moves = ctx.refused_waiting.load(Ordering::Relaxed) <= REFUSED_WAITERS && {
                let ticket = ctx.grace_asked.fetch_add(1, Ordering::AcqRel) + 1;
                await_settled(&ctx.grace_settled, ticket, WAIT_NATIVE)
                    && ctx.grace_moves.load(Ordering::Acquire)
            };
            drop(waiter);
            ctx.write_diag_log(&json!({
                "at": unix_secs(),
                "path": "/v1/grace",
                "entry": entry,
                "ms": started.elapsed().as_millis() as u64,
                "moves": moves,
            }));
            ("200 OK", json!({"moves": moves}))
        }
        Err(code) => (code, json!({"error": code})),
    };
    write_json_reply(&mut stream, status, &payload)
}

/// Waits for the answer to a terminal session's report; false when none came in time.
fn await_settled(settled: &AtomicU64, ticket: u64, patience: Duration) -> bool {
    let started = Instant::now();
    loop {
        if settled.load(Ordering::Acquire) >= ticket {
            return true;
        }
        if started.elapsed() >= patience {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Whether this answer made its account the one in use, and whether a session answered out of the
/// grace goes on with another account.
fn apply_outcome(ctx: &BrokerContext, outcome: OutcomeRequest) -> (bool, bool) {
    let model = outcome.model.filter(|m| m.len() <= 128);
    let kind = outcome
        .kind
        .filter(|k| matches!(k.as_str(), "messages" | "thread" | "other"));
    let primary_used = match (outcome.rl_5h, outcome.rl_7d) {
        (Some(a), Some(b)) => Some((a.max(b) * 100.0).clamp(0.0, 100.0)),
        (Some(a), None) | (None, Some(a)) => Some((a * 100.0).clamp(0.0, 100.0)),
        (None, None) => None,
    };

    if outcome.status > 0 && outcome.status != 429 {
        ctx.relayed_count.fetch_add(1, Ordering::Relaxed);
    }

    let success = (200..300).contains(&outcome.status);
    let mut promoted = false;
    let mut moves = false;
    if outcome.probe.is_some()
        || outcome.grace
        || matches!(outcome.status, 401 | 429)
        || (success && outcome.switched)
    {
        let mut state = ctx.state.write().unwrap();
        let handoff = if let Some(ticket) = outcome.probe {
            // When both windows are below 90% a single successful probe is sufficient.
            let headroom = outcome.rl_5h.is_some()
                && outcome.rl_7d.is_some()
                && primary_used.is_some_and(|used| used < 90.0);
            state.finish_probe(&outcome.id, ticket, success, headroom)
                && state
                    .effective_active()
                    .is_some_and(|a| state.cooling(&a.id))
        } else {
            outcome.switched
        };
        if outcome.status == 401
            && let Some(generation) = outcome.r#gen.as_deref().filter(|g| !g.is_empty())
        {
            state.refuse(&outcome.id, generation);
        }
        // A bare rate limit may be transient. It still prompts a fresh quota check, but only
        // quota evidence unlocks a manual login's in-request retry.
        if outcome.status == 429
            && (!state.manual_primary().is_some_and(|a| a.id == outcome.id)
                || primary_used.is_some_and(|used| used >= 100.0)
                || outcome.rl_status.as_deref() == Some("rejected"))
        {
            state.probes.remove(&outcome.id);
            state
                .cooldowns
                .insert(outcome.id.clone(), Instant::now() + RATE_LIMIT_COOLDOWN);
        }

        if success && outcome.grace {
            let fable = model
                .as_deref()
                .is_some_and(|m| m.to_ascii_lowercase().contains("fable"));
            moves = state.leave_in_grace(&outcome.id, fable);
        }

        // A new request may have joined a handoff on its first lease. Its success also counts.
        // Promote once, never on a late success after another request has seen a rejection.
        if success
            && handoff
            && state.is_relay_active()
            && !state.cooling(&outcome.id)
            // Only a selected account that ran out or was refused is left for good. Standing in for
            // one without a token moves nothing, nor does an answer that comes after it is back.
            && state.effective_active().is_some_and(|a| {
                a.id != outcome.id && (state.cooling(&a.id) || state.refused_at(a).is_some())
            })
            && (!state.manual || state.manual_exhausted())
            && state
                .fallbacks
                .iter()
                .any(|a| a.id == outcome.id && state.lendable(a))
        {
            state.override_active =
                Some((outcome.id.clone(), Instant::now() + OVERRIDE_ACTIVE_TTL));
            state.last_switch_at = Some(unix_secs());
            promoted = true;
            drop(state);
            ctx.push_event(RelayEvent::Switched {
                to_id: outcome.id.clone(),
            });
        }
    }

    if outcome.status == 401 {
        ctx.push_event(RelayEvent::Unauthorized {
            account_id: outcome.id.clone(),
        });
    } else if primary_used.is_some() || outcome.status == 429 || model.is_some() {
        let percent = |used: f64| (used * 100.0).clamp(0.0, 100.0);
        ctx.push_event(RelayEvent::Observed {
            account_id: outcome.id.clone(),
            model: model.clone(),
            // One window alone does not tell how much the account has left.
            used: outcome
                .rl_5h
                .zip(outcome.rl_7d)
                .map(|(five, week)| [percent(five), percent(week)]),
            at: unix_secs().saturating_sub(outcome.ms.unwrap_or(0).div_ceil(1000)),
            limited: outcome.status == 429 || outcome.grace,
        });
    }

    ctx.write_diag_log(&json!({
        "at": unix_secs(),
        "path": "/v1/messages",
        "kind": kind,
        "model": model,
        "status": outcome.status,
        "ms": outcome.ms.unwrap_or(0),
        "switched": outcome.switched,
        "uid_rewritten": outcome.uid_rewritten,
        "rl_status": outcome.rl_status,
        "rl_5h": outcome.rl_5h,
        "rl_7d": outcome.rl_7d,
        "grace": outcome.grace.then_some(if moves { "moved" } else { "kept" }),
    }));
    (promoted, moves)
}

fn read_request(stream: &mut UnixStream) -> Result<(Route, Vec<u8>), &'static str> {
    const BAD: &str = "400 Bad Request";
    let mut reader = BufReader::new(stream.take(MAX_REQUEST_BYTES as u64));
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(|_| BAD)? == 0 {
        return Err(BAD);
    }
    let mut parts = line.split_whitespace();
    if parts.next() != Some("POST") {
        return Err("405 Method Not Allowed");
    }
    let route = match parts.next() {
        Some("/v1/lease") => Route::Lease,
        Some("/v1/outcome") => Route::Outcome,
        Some("/v1/refused") => Route::Refused,
        Some("/v1/grace") => Route::Grace,
        _ => return Err("404 Not Found"),
    };
    let mut length: Option<usize> = None;
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|_| BAD)? == 0 {
            return Err(BAD);
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().map_err(|_| BAD)?);
        }
    }
    let len = length.unwrap_or(0);
    if len > MAX_BODY_BYTES {
        return Err("413 Content Too Large");
    }
    let mut body = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut body).map_err(|_| BAD)?;
    }
    Ok((route, body))
}

fn write_json_reply(stream: &mut UnixStream, status: &str, body: &Value) -> io::Result<()> {
    let payload = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )?;
    stream.flush()
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ------------------------------------------------------------------------ Tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "authbaton-direct-swap-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn exchange(ctx: &BrokerContext, path: &str, body: &Value) -> Value {
        let payload = body.to_string();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: authbaton\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let (mut client, server) = UnixStream::pair().unwrap();
        client.write_all(req.as_bytes()).unwrap();
        handle_connection(server, ctx).unwrap();
        let mut raw = String::new();
        client.read_to_string(&mut raw).unwrap();
        let (_, json_part) = raw.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(json_part).unwrap()
    }

    #[test]
    fn managed_settings_merge_and_unmerge_preserve_user_keys() {
        let existing = r#"{"customPolicy": true, "enabledPlugins": {"other@mkt": true}}"#;
        let merged = merge_managed_settings(
            Some(existing),
            "/Library/Application Support/ClaudeCode/authbaton-desktop-relay",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["customPolicy"], true);
        assert_eq!(parsed["parentSettingsBehavior"], "merge");
        assert_eq!(parsed["enabledPlugins"]["other@mkt"], true);
        assert_eq!(parsed["enabledPlugins"][PLUGIN_ID], true);

        let after = unmerge_managed_settings(&merged).unwrap().unwrap();
        let parsed_after: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(parsed_after["customPolicy"], true);
        assert_eq!(parsed_after["enabledPlugins"]["other@mkt"], true);
        assert!(parsed_after["enabledPlugins"].get(PLUGIN_ID).is_none());
        assert!(parsed_after.get("extraKnownMarketplaces").is_none());

        let fresh = merge_managed_settings(
            None,
            "/Library/Application Support/ClaudeCode/authbaton-desktop-relay",
        )
        .unwrap();
        assert!(unmerge_managed_settings(&fresh).unwrap().is_none());
    }

    #[test]
    fn install_state_detects_remote_block_missing_and_version_drift() {
        let dir = temp_dir("install-state");
        let managed = dir.join("ClaudeCode");
        let remote = dir.join("remote-settings.json");

        fs::write(&remote, "{}").unwrap();
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::NotInstalled
        );

        write_staged_mod(&managed).unwrap();
        let settings = merge_managed_settings(
            None,
            &managed.join(MARKETPLACE_NAME).to_string_lossy(),
        )
        .unwrap();
        fs::write(managed.join("managed-settings.json"), &settings).unwrap();
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::Installed
        );

        fs::write(
            managed.join(MARKETPLACE_NAME).join(VERSION_FILE),
            "oldhash\n",
        )
        .unwrap();
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::NeedsUpdate
        );

        fs::write(&remote, r#"{"managedPolicy": true}"#).unwrap();
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::BlockedRemote
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_and_uninstall_scripts_complete_full_closed_loop() {
        let dir = temp_dir("install-uninstall-loop");
        let managed = dir.join("ClaudeCode");
        let managed_str = managed.to_string_lossy().to_string();
        let remote = dir.join("remote-settings.json");
        fs::write(&remote, "{}").unwrap();
        let stage = dir.join("stage");
        fs::create_dir_all(&stage).unwrap();

        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::NotInstalled
        );
        write_staged_mod(&stage).unwrap();
        let target_mkt = format!("{managed_str}/{MARKETPLACE_NAME}");
        let merged = merge_managed_settings(None, &target_mkt).unwrap();
        let staged_settings = stage.join("managed-settings.json");
        fs::write(&staged_settings, &merged).unwrap();
        let install_sh = build_install_script(
            &managed_str,
            &stage.join(MARKETPLACE_NAME),
            &staged_settings,
            false,
        );
        assert!(Command::new("/bin/sh").arg("-c").arg(&install_sh).status().unwrap().success());
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::Installed
        );
        assert_eq!(
            fs::metadata(managed.join("managed-settings.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );

        let existing = fs::read_to_string(managed.join("managed-settings.json")).unwrap();
        assert!(unmerge_managed_settings(&existing).unwrap().is_none());
        let uninstall_sh = build_uninstall_script(&managed_str, None, false);
        assert!(Command::new("/bin/sh").arg("-c").arg(&uninstall_sh).status().unwrap().success());
        assert!(!managed.exists());
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::NotInstalled
        );

        // Preserve user's other keys on uninstall.
        fs::create_dir_all(&managed).unwrap();
        fs::write(
            managed.join("managed-settings.json"),
            r#"{"cleanupPeriodDays": 365, "enabledPlugins": {"other@corp": true}}"#,
        )
        .unwrap();
        let existing2 = fs::read_to_string(managed.join("managed-settings.json")).unwrap();
        let merged2 = merge_managed_settings(Some(&existing2), &target_mkt).unwrap();
        fs::write(&staged_settings, &merged2).unwrap();
        assert!(Command::new("/bin/sh").arg("-c").arg(&install_sh).status().unwrap().success());
        let after_install = fs::read_to_string(managed.join("managed-settings.json")).unwrap();
        let remaining = unmerge_managed_settings(&after_install).unwrap().unwrap();
        let staged_rem = stage.join("managed-settings-rem.json");
        fs::write(&staged_rem, &remaining).unwrap();
        let uninstall_preserve = build_uninstall_script(&managed_str, Some(&staged_rem), false);
        assert!(Command::new("/bin/sh").arg("-c").arg(&uninstall_preserve).status().unwrap().success());
        let final_settings: Value = serde_json::from_str(
            &fs::read_to_string(managed.join("managed-settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(final_settings["cleanupPeriodDays"], 365);
        assert_eq!(final_settings["enabledPlugins"]["other@corp"], true);
        assert!(final_settings["enabledPlugins"].get(PLUGIN_ID).is_none());
        assert_eq!(
            inspect_install_state_at(&managed, &remote),
            InstallState::NotInstalled
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_team_enforcement_blocks_cross_team_and_allows_same_team() {
        let mut st = SharedState {
            enabled: true,
            install_state: InstallState::Installed,
            desktop_org_uuid: Some("org-team-1".into()),
            active: Some(RelayAccount {
                id: "a1".into(),
                label: "账号A".into(),
                account_uuid: "acct-1".into(),
                org_uuid: "org-team-1".into(),
                access_token: "synthetic-tok-a".into(),
            }),
            ..SharedState::default()
        };
        assert_eq!(st.same_team(), Some(true));
        assert!(st.is_relay_active());

        st.active.as_mut().unwrap().org_uuid = "org-other-2".into();
        assert_eq!(st.same_team(), Some(false));
        assert!(!st.is_relay_active());
        assert!(st.ordered(&[]).is_empty());
    }

    #[test]
    fn lease_and_outcome_handle_failover_cooldown_401_and_fail_open_without_leaking_secrets() {
        let dir = temp_dir("lease-outcome");
        let log_path = dir.join("relay.log");
        let ctx = BrokerContext {
            state: RwLock::new(SharedState {
                enabled: true,
                install_state: InstallState::Installed,
                desktop_org_uuid: Some("org-same".into()),
                active: Some(RelayAccount {
                    id: "acct-a".into(),
                    label: "主号 A".into(),
                    account_uuid: "uuid-a".into(),
                    org_uuid: "org-same".into(),
                    access_token: "synthetic-secret-a".into(),
                }),
                fallbacks: vec![RelayAccount {
                    id: "acct-b".into(),
                    label: "备用 B".into(),
                    account_uuid: "uuid-b".into(),
                    org_uuid: "org-same".into(),
                    access_token: "synthetic-secret-b".into(),
                }],
                ..SharedState::default()
            }),
            events: Mutex::new(VecDeque::new()),
            relayed_count: AtomicU64::new(0),
            active_conns: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            missed: AtomicBool::new(false),
            refused_asked: AtomicU64::new(0),
            refused_settled: AtomicU64::new(0),
            grace_asked: AtomicU64::new(0),
            grace_settled: AtomicU64::new(0),
            grace_moves: AtomicBool::new(false),
            refused_waiting: AtomicUsize::new(0),
            log_path: log_path.clone(),
            log_lock: Mutex::new(()),
        };

        // 1. Initial lease returns Account A with has_fallback: true
        let lease1 = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(lease1["active"], true);
        assert_eq!(lease1["id"], "acct-a");
        assert_eq!(lease1["account_uuid"], "uuid-a");
        assert_eq!(lease1["access_token"], "synthetic-secret-a");
        assert_eq!(lease1["has_fallback"], true);

        // 2. Report 429 for Account A -> puts A in cooldown and leases Account B next
        let out429 = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-a", "status": 429, "model": "claude-fable-5-2", "rl_5h": 1.0}),
        );
        assert_eq!(out429["ok"], true);

        let lease2 = exchange(&ctx, "/v1/lease", &json!({"exclude": ["acct-a"]}));
        assert_eq!(lease2["active"], true);
        assert_eq!(lease2["id"], "acct-b");
        assert_eq!(lease2["access_token"], "synthetic-secret-b");
        assert_eq!(lease2["has_fallback"], false);

        // 3. Report 200 switched outcome for B -> updates override_active + emits Switched event
        let out200 = exchange(
            &ctx,
            "/v1/outcome",
            &json!({
                "id": "acct-b", "status": 200, "kind": "thread", "model": "claude-fable-5-2",
                "ms": 420, "uid_rewritten": true, "switched": true,
                "switched_from": "主号 A", "rl_status": "allowed", "rl_5h": 0.12
            }),
        );
        assert_eq!(out200["ok"], true);
        assert_eq!(ctx.relayed_count.load(Ordering::Relaxed), 1);

        // Subsequent lease (empty exclude) immediately returns B (override_active)
        let lease3 = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(lease3["id"], "acct-b");

        // 4. Report 401 -> emits Unauthorized event
        let _ = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-b", "status": 401, "kind": "/v1/messages/threads/msg_1/messages"}),
        );
        let events: Vec<RelayEvent> = ctx.events.lock().unwrap().drain(..).collect();
        assert!(events.iter().any(|e| matches!(e, RelayEvent::Switched { to_id } if to_id == "acct-b")));
        assert!(events.iter().any(|e| matches!(e, RelayEvent::Unauthorized { account_id } if account_id == "acct-b")));

        // 5. Disabled or cross-Team -> Fail-Open active: false
        ctx.state.write().unwrap().enabled = false;
        let lease_off = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(lease_off["active"], false);
        assert!(lease_off.get("access_token").is_none());

        // 6. Diagnostics log never contains credentials or UUIDs
        let log_text = fs::read_to_string(&log_path).unwrap();
        assert!(log_text.contains("\"switched\":true"));
        // The kind of request is one of three words, never a path.
        assert!(log_text.contains("\"kind\":\"thread\""));
        assert!(!log_text.contains("msg_1"));
        assert!(!log_text.contains("synthetic-secret"));
        assert!(!log_text.contains("uuid-a"));
        assert!(!log_text.contains("uuid-b"));
        assert!(!log_text.contains("org-same"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_code_only_a_quota_429_can_start_a_one_way_handoff() {
        let dir = temp_dir("manual-code");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "b")]);
        ctx.state.write().unwrap().manual = true;
        let first = || exchange(&ctx, "/v1/lease", &json!({}));
        let retry = || exchange(&ctx, "/v1/lease", &json!({"exclude":["acct-a"]}));
        assert_eq!(first()["id"], "acct-a");
        assert_eq!(first()["has_fallback"], true);
        assert_eq!(retry()["active"], false);
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-a","status":429,"rl_5h":0.97}),
        );
        assert_eq!(retry()["active"], false);
        assert_eq!(first()["id"], "acct-a");
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-b","status":200,"switched":true}),
        );
        assert!(ctx.state.read().unwrap().override_active.is_none());
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-a","status":429,"rl_status":"rejected"}),
        );
        assert_eq!(retry()["id"], "acct-b");
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-b","status":503,"switched":true}),
        );
        assert_eq!(first()["id"], "acct-a");
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-b","status":200,"switched":true}),
        );
        assert_eq!(first()["id"], "acct-b");
        assert_eq!(first()["has_fallback"], false);
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude":["acct-b"]}))["active"],
            false
        );
        let switches = ctx
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, RelayEvent::Switched {to_id} if to_id=="acct-b"))
            .count();
        assert_eq!(switches, 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_code_401_cannot_use_the_queue_and_a_new_selection_ignores_old_cooldowns() {
        let dir = temp_dir("manual-code-401");
        let ctx = relay_ctx(&dir, vec![]);
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-a","status":429,"rl_7d":1.0}),
        );
        let mut runtime = runtime_over(ctx.clone());
        runtime.sync(RelaySyncInput {
            enabled: true,
            manual: true,
            desktop_org_uuid: Some("org-same".into()),
            active: Some(relay_account("acct-a", "synthetic-secret-a")),
            fallbacks: vec![relay_account("acct-b", "b")],
            ..Default::default()
        });
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude":["acct-a"]}))["active"],
            false
        );
        let prior = json!({"refused":{"id":"previous","gen":"old"}});
        assert_eq!(exchange(&ctx, "/v1/lease", &prior)["active"], false);
        let generation = refuse_first_lease(&ctx);
        age(&ctx, "acct-a", WAIT_ALONE);
        let named = json!({"refused":{"id":"acct-a","gen":generation}});
        assert_eq!(exchange(&ctx, "/v1/lease", &named)["blocked"], true);
        assert!(runtime.leased_id().is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn relay_leave_first_fable_request_already_skips_members_at_their_fable_line() {
        let dir = temp_dir("first-fable");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "b")]);
        ctx.state.write().unwrap().fable_low.push("acct-b".into());
        let next = exchange(
            &ctx,
            "/v1/lease",
            &json!({"exclude":["acct-a"],"model":"claude-fable-5-2"}),
        );
        assert_eq!(next["active"], false);
        let other = exchange(
            &ctx,
            "/v1/lease",
            &json!({"exclude":["acct-a"],"model":"other"}),
        );
        assert_eq!(other["id"], "acct-b");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relay_leave_ignores_failed_or_late_success_and_never_borrows_a_private_login() {
        let dir = temp_dir("late-relay");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "b")]);
        for status in [0, 403, 500] {
            exchange(
                &ctx,
                "/v1/outcome",
                &json!({"id":"acct-b","status":status,"switched":true}),
            );
        }
        ctx.state.write().unwrap().fallbacks.clear();
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-b","status":200,"switched":true}),
        );
        assert!(ctx.state.read().unwrap().override_active.is_none());
        assert!(
            !ctx.events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, RelayEvent::Switched { .. }))
        );
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude":["acct-b"]}))["active"],
            false
        );
        assert_eq!(exchange(&ctx, "/v1/lease", &json!({}))["id"], "acct-a");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_retries_share_one_probe_per_empty_backup_and_promote_once() {
        let dir = temp_dir("burst");
        let ctx = relay_ctx(
            &dir,
            (1..=6)
                .map(|i| relay_account(&format!("b{i}"), "b"))
                .collect(),
        );
        let lease = |body: Value| exchange(&ctx, "/v1/lease", &body);
        let report = |body: Value| exchange(&ctx, "/v1/outcome", &body);
        for _ in 0..20 {
            let first = lease(json!({"coordinate":true}));
            assert_eq!(first["id"], "acct-a");
            assert!(first.get("probe").is_none());
        }
        report(json!({"id":"acct-a","status":429}));
        for i in 1..=6 {
            let replies = std::thread::scope(|s| {
                let threads: Vec<_> = (0..20)
                    .map(|_| s.spawn(|| lease(json!({"coordinate":true,"exclude":["acct-a"]}))))
                    .collect();
                threads
                    .into_iter()
                    .map(|t| t.join().unwrap())
                    .collect::<Vec<_>>()
            });
            let id = format!("b{i}");
            assert_eq!(
                replies
                    .iter()
                    .filter(|r| **r == json!({"waiting":true}))
                    .count(),
                19
            );
            let probe = replies.iter().find(|r| r["active"] == true).unwrap();
            assert_eq!(probe["id"], id);
            assert_eq!(probe["has_fallback"], i < 6);
            assert!(probe["probe"].is_number());
            assert_eq!(lease(json!({"coordinate":true})), json!({"waiting":true}));
            // A pre-2.0.6 client cannot participate in the protocol.
            assert_eq!(lease(json!({}))["id"], id);
            if i < 6 {
                report(json!({"id":id,"status":429,"probe":probe["probe"]}));
                assert_eq!(
                    report(json!({"id":id,"status":200,"switched":true}))["promoted"],
                    false
                );
            } else {
                let ok =
                    json!({"id":id,"status":200,"probe":probe["probe"],"rl_5h":0.5,"rl_7d":0.7});
                assert_eq!(report(ok.clone())["promoted"], true);
                assert_eq!(report(ok)["promoted"], false);
                for _ in 0..20 {
                    let winner = lease(json!({"coordinate":true}));
                    assert_eq!(winner["id"], id);
                    assert!(winner.get("probe").is_none());
                }
            }
        }
        assert_eq!(
            ctx.events
                .lock()
                .unwrap()
                .iter()
                .filter(|e| matches!(e, RelayEvent::Switched { .. }))
                .count(),
            1
        );
        assert_eq!(ctx.waiting.load(Ordering::Relaxed), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_rejection_in_the_second_wave_wins_over_a_late_success() {
        let dir = temp_dir("second-wave");
        let ctx = relay_ctx(&dir, vec![relay_account("b", "b"), relay_account("c", "c")]);
        let lease = || {
            exchange(
                &ctx,
                "/v1/lease",
                &json!({"coordinate":true,"exclude":["acct-a"]}),
            )
        };
        let report = |body: Value| exchange(&ctx, "/v1/outcome", &body);
        report(json!({"id":"acct-a","status":429}));
        let first = lease();
        report(json!({"id":"b","status":200,"probe":first["probe"],"rl_5h":0.99,"rl_7d":0.1}));
        let (left, right) = (lease(), lease());
        assert_ne!(left["probe"], right["probe"]);
        assert_eq!(lease()["waiting"], true);
        report(json!({"id":"b","status":429,"probe":left["probe"]}));
        let runtime = runtime_over(ctx.clone());
        assert!(runtime.begin_follow("b").is_none());
        let last = lease();
        assert_eq!(last["id"], "c");
        report(json!({"id":"c","status":200,"probe":last["probe"]}));
        report(json!({"id":"b","status":200,"switched":true,"probe":right["probe"]}));
        assert_eq!(lease()["id"], "c");
        report(json!({"id":"c","status":429}));
        assert_eq!(lease()["blocked"], true);
        ctx.state
            .write()
            .unwrap()
            .cooldowns
            .insert("b".into(), Instant::now());
        assert_eq!(lease()["id"], "b");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn landing_an_earlier_native_switch_keeps_the_next_probe_and_its_winner() {
        for already_served in [false, true] {
            let dir = temp_dir("overlap");
            let ctx = relay_ctx(&dir, vec![relay_account("b", "b"), relay_account("c", "c")]);
            let mut runtime = runtime_over(ctx.clone());
            let retry = || {
                exchange(
                    &ctx,
                    "/v1/lease",
                    &json!({"coordinate":true,"exclude":["acct-a"]}),
                )
            };
            let report = |body: Value| exchange(&ctx, "/v1/outcome", &body);
            report(json!({"id":"acct-a","status":429}));
            report(json!({"id":"b","status":200,"probe":retry()["probe"]}));
            let writing = runtime.begin_follow("b").unwrap();
            // The native store is still writing B when the next agent exhausts it.
            report(json!({"id":"b","status":429}));
            let next = retry();
            assert_eq!(next["id"], "c");
            let serve =
                || report(json!({"id":"c","status":200,"probe":next["probe"],"switched":true}));
            if already_served {
                serve();
            }
            runtime.sync(RelaySyncInput {
                enabled: true,
                active: Some(relay_account("b", "b")),
                fallbacks: vec![relay_account("c", "c")],
                desktop_org_uuid: Some("org-same".into()),
                ..Default::default()
            });
            drop(writing);
            if !already_served {
                assert_eq!(retry()["waiting"], true);
                serve();
            }
            assert!(runtime.begin_follow("c").is_some());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_missing_probe_report_cannot_stall_a_queue_or_override_a_new_selection() {
        let dir = temp_dir("abandoned");
        let ctx = relay_ctx(&dir, vec![relay_account("b", "b")]);
        let mut runtime = runtime_over(ctx.clone());
        let lease = || {
            exchange(
                &ctx,
                "/v1/lease",
                &json!({"coordinate":true,"exclude":["acct-a"]}),
            )
        };
        exchange(&ctx, "/v1/outcome", &json!({"id":"acct-a","status":429}));
        let pending = lease();
        assert_eq!(lease()["waiting"], true);
        ctx.state
            .write()
            .unwrap()
            .probes
            .get_mut("b")
            .unwrap()
            .until = Instant::now();
        assert_eq!(lease()["id"], "b");
        runtime.sync(RelaySyncInput {
            enabled: true,
            active: Some(relay_account("d", "d")),
            fallbacks: vec![relay_account("b", "b")],
            desktop_org_uuid: Some("org-same".into()),
            ..Default::default()
        });
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"b","status":200,"switched":true,"probe":pending["probe"]}),
        );
        assert_eq!(runtime.leased_id().as_deref(), Some("d"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_401_after_a_429_respects_the_remaining_retry_time() {
        let dir = temp_dir("mixed-budget");
        let ctx = relay_ctx(&dir, vec![]);
        let generation = refuse_first_lease(&ctx);
        let request = json!({"refused":{"id":"acct-a","gen":generation},"remaining_ms":0});
        assert_eq!(exchange(&ctx, "/v1/lease", &request)["blocked"], true);
        assert_eq!(ctx.waiting.load(Ordering::Relaxed), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn without_fallbacks_a_429_gets_no_other_account_and_nothing_switches() {
        let dir = temp_dir("no-fallback");
        let ctx = relay_ctx(&dir, vec![]);
        let lease = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(lease["id"], "acct-a");
        assert_eq!(lease["has_fallback"], false);
        let _ = exchange(&ctx, "/v1/outcome", &json!({"id": "acct-a", "status": 429}));
        let next = exchange(&ctx, "/v1/lease", &json!({"exclude": ["acct-a"]}));
        assert_eq!(next["active"], false);
        let events: Vec<RelayEvent> = ctx.events.lock().unwrap().drain(..).collect();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, RelayEvent::Switched { .. }))
        );
        let _ = fs::remove_dir_all(&dir);
    }
    fn relay_account(id: &str, token: &str) -> RelayAccount {
        RelayAccount {
            id: id.into(),
            label: format!("号 {id}"),
            account_uuid: format!("uuid-{id}"),
            org_uuid: "org-same".into(),
            access_token: token.into(),
        }
    }

    fn relay_ctx(dir: &Path, fallbacks: Vec<RelayAccount>) -> Arc<BrokerContext> {
        Arc::new(BrokerContext {
            state: RwLock::new(SharedState {
                enabled: true,
                install_state: InstallState::Installed,
                desktop_org_uuid: Some("org-same".into()),
                active: Some(relay_account("acct-a", "synthetic-secret-a")),
                fallbacks,
                ..SharedState::default()
            }),
            events: Mutex::new(VecDeque::new()),
            relayed_count: AtomicU64::new(0),
            active_conns: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            missed: AtomicBool::new(false),
            refused_asked: AtomicU64::new(0),
            refused_settled: AtomicU64::new(0),
            grace_asked: AtomicU64::new(0),
            grace_settled: AtomicU64::new(0),
            grace_moves: AtomicBool::new(false),
            refused_waiting: AtomicUsize::new(0),
            log_path: dir.join("relay.log"),
            log_lock: Mutex::new(()),
        })
    }

    /// The runtime `Accounts` syncs, over a context no socket serves.
    fn runtime_over(ctx: Arc<BrokerContext>) -> Runtime {
        Runtime {
            enabled: true,
            root: None,
            home: None,
            sock_path: None,
            ctx: Some(ctx),
            stop: Arc::new(AtomicBool::new(false)),
            listener_thread: None,
            admin_job: None,
            last_install_check: None,
            auto_enable_ready: false,
        }
    }

    /// As if the refusal of `id`'s token had been reported `ago` earlier.
    fn age(ctx: &BrokerContext, id: &str, ago: Duration) {
        ctx.state.write().unwrap().refused.get_mut(id).unwrap().1 = Instant::now() - ago;
    }

    fn refuse_first_lease(ctx: &BrokerContext) -> String {
        let first = exchange(ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(first["access_token"], "synthetic-secret-a");
        let generation = first["gen"].as_str().unwrap().to_string();
        assert!(!generation.contains("synthetic"));
        let _ = exchange(
            ctx,
            "/v1/outcome",
            &json!({"id": "acct-a", "status": 401, "gen": generation}),
        );
        generation
    }

    // 12-10: a login is renewed and its earlier access token is refused at once, while the relay
    // still held that token. The 401 went to Claude Desktop, which expired its own sign-in.
    #[test]
    fn a_refused_token_is_not_leased_again_and_the_lease_waits_for_the_one_that_replaces_it() {
        let dir = temp_dir("refused-renewed");
        let ctx = relay_ctx(&dir, vec![]);
        let generation = refuse_first_lease(&ctx);
        let events: Vec<RelayEvent> = ctx.events.lock().unwrap().drain(..).collect();
        assert!(events.iter().any(
            |e| matches!(e, RelayEvent::Unauthorized { account_id } if account_id == "acct-a")
        ));

        // The renewed login reaches the relay a moment later, as `Accounts` syncs it.
        let mut runtime = runtime_over(ctx.clone());
        let renewal = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            runtime.sync(RelaySyncInput {
                enabled: true,
                desktop_org_uuid: Some("org-same".into()),
                active: Some(relay_account("acct-a", "synthetic-secret-a2")),
                ..RelaySyncInput::default()
            });
            runtime
        });
        let started = Instant::now();
        let again = exchange(
            &ctx,
            "/v1/lease",
            &json!({"exclude": [], "refused": {"id": "acct-a", "gen": generation}}),
        );
        let waited = started.elapsed();
        let runtime = renewal.join().unwrap();
        assert_eq!(again["id"], "acct-a");
        assert_eq!(again["access_token"], "synthetic-secret-a2");
        assert_ne!(again["gen"], generation.as_str());
        assert!(waited >= Duration::from_millis(100), "{waited:?}");
        assert!(waited < WAIT_WITH_BACKUP, "{waited:?}");
        assert_eq!(ctx.waiting.load(Ordering::Relaxed), 0);
        assert!(ctx.state.read().unwrap().refused.is_empty());
        // Other requests are leased the renewed token as usual.
        let fresh = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(fresh["access_token"], "synthetic-secret-a2");
        drop(runtime);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_renewed_token_requests_move_to_the_next_account_after_the_short_wait() {
        let dir = temp_dir("refused-backup");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "synthetic-secret-b")]);
        let generation = refuse_first_lease(&ctx);
        let named = json!({"exclude": [], "refused": {"id": "acct-a", "gen": generation}});
        {
            let state = ctx.state.read().unwrap();
            let now = Instant::now();
            assert!(matches!(
                state.lease(&[], Some("acct-a"), now, false),
                Lease::Wait
            ));
            assert!(matches!(state.lease(&[], None, now, false), Lease::Wait));
        }

        // The short wait is nearly over: the request waits out the rest, then moves.
        age(&ctx, "acct-a", WAIT_WITH_BACKUP - Duration::from_millis(120));
        let started = Instant::now();
        let moved = exchange(&ctx, "/v1/lease", &named);
        assert!(started.elapsed() >= Duration::from_millis(80));
        assert_eq!(moved["id"], "acct-b");
        assert_eq!(moved["access_token"], "synthetic-secret-b");
        assert_eq!(moved["has_fallback"], false);

        // So does a request that has not met the refusal itself: never the refused token, and
        // not the Desktop's own login while an account of the relay can serve.
        let fresh = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(fresh["id"], "acct-b");
        assert_eq!(fresh["access_token"], "synthetic-secret-b");
        // A 429 failover passes the refused token over without waiting.
        let failover = exchange(&ctx, "/v1/lease", &json!({"exclude": ["acct-x"]}));
        assert_eq!(failover["id"], "acct-b");

        // The request that moved reports it; from then on the relay leases B first.
        let _ = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-b", "status": 200, "switched": true}),
        );
        let events: Vec<RelayEvent> = ctx.events.lock().unwrap().drain(..).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RelayEvent::Switched { to_id } if to_id == "acct-b"))
        );
        let next = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(next["id"], "acct-b");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_other_account_the_wait_is_the_long_one_then_the_request_stops() {
        let dir = temp_dir("refused-alone");
        let ctx = relay_ctx(&dir, vec![]);
        let generation = refuse_first_lease(&ctx);
        let named = json!({"exclude": [], "refused": {"id": "acct-a", "gen": generation}});

        // Past the short wait there is still nowhere better to go: it keeps waiting.
        age(&ctx, "acct-a", WAIT_WITH_BACKUP + Duration::from_secs(1));
        {
            let state = ctx.state.read().unwrap();
            let now = Instant::now();
            assert!(matches!(
                state.lease(&[], Some("acct-a"), now, false),
                Lease::Wait
            ));
            assert!(matches!(state.lease(&[], None, now, false), Lease::Wait));
        }

        // The long wait is over: no account at all, at once, for every request.
        age(&ctx, "acct-a", WAIT_ALONE);
        let started = Instant::now();
        assert_eq!(exchange(&ctx, "/v1/lease", &named)["active"], false);
        assert_eq!(exchange(&ctx, "/v1/lease", &named)["blocked"], true);
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude": []}))["active"],
            false
        );
        assert!(started.elapsed() < Duration::from_secs(1));

        // A renewed token brings the account back.
        let mut runtime = runtime_over(ctx.clone());
        runtime.sync(RelaySyncInput {
            enabled: true,
            desktop_org_uuid: Some("org-same".into()),
            active: Some(relay_account("acct-a", "synthetic-secret-a2")),
            ..RelaySyncInput::default()
        });
        let back = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(back["access_token"], "synthetic-secret-a2");
        drop(runtime);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_401_that_names_no_token_or_one_already_replaced_takes_nothing_out_of_the_relay() {
        let dir = temp_dir("refused-stale");
        let ctx = relay_ctx(&dir, vec![]);
        // The Mod before 2.0.2 reports a 401 without the lease's `gen`.
        let _ = exchange(&ctx, "/v1/outcome", &json!({"id": "acct-a", "status": 401}));
        // A report about the token the account held before this one.
        let _ = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-a", "status": 401, "gen": "000000000000"}),
        );
        assert!(ctx.state.read().unwrap().refused.is_empty());
        let started = Instant::now();
        let lease = exchange(
            &ctx,
            "/v1/lease",
            &json!({"exclude": [], "refused": {"id": "acct-a", "gen": "000000000000"}}),
        );
        assert_eq!(lease["access_token"], "synthetic-secret-a");
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_names_the_account_requests_go_out_on_not_one_whose_token_was_refused() {
        let dir = temp_dir("refused-usage");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "synthetic-secret-b")]);
        let runtime = runtime_over(ctx.clone());
        assert_eq!(runtime.leased_id().as_deref(), Some("acct-a"));
        refuse_first_lease(&ctx);
        age(&ctx, "acct-a", WAIT_WITH_BACKUP);
        let lease = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(lease["id"], "acct-b");
        assert_eq!(runtime.leased_id().as_deref(), Some("acct-b"));
        // With no other account the Desktop's own request goes out: no account is leased.
        ctx.state.write().unwrap().fallbacks.clear();
        age(&ctx, "acct-a", WAIT_ALONE);
        let lease = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(lease["active"], false);
        assert_eq!(runtime.leased_id(), None);
        drop(runtime);
        let _ = fs::remove_dir_all(&dir);
    }

    // 12-12: the cloud renewed a login while a Claude Code session in a terminal was at work on its
    // access-only copy. The access before was refused at once, the copy in the native store was
    // replaced 19 seconds later, and the session, which reads the store again after a 401 and gives
    // up within two seconds, ended its turn on "OAuth token revoked".
    #[test]
    fn a_report_of_a_refused_terminal_request_waits_for_its_answer_and_names_no_account() {
        let dir = temp_dir("refused-waits");
        let ctx = relay_ctx(&dir, vec![]);
        let runtime = runtime_over(ctx.clone());
        assert_eq!(runtime.refused_pending(), None);
        let asking = ctx.clone();
        let asker =
            std::thread::spawn(move || exchange(&asking, "/v1/refused", &json!({"entry": "cli"})));
        let deadline = Instant::now() + Duration::from_secs(5);
        while runtime.refused_pending().is_none() {
            assert!(Instant::now() < deadline, "the report never came in");
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !asker.is_finished(),
            "answered before the store was up to date"
        );
        let ticket = runtime.refused_pending().unwrap();
        runtime.settle_refused(ticket);
        assert_eq!(asker.join().unwrap(), json!({"settled": true}));
        assert_eq!(runtime.refused_pending(), None);
        // Neither a credential nor an account is said on this route, and the log names none.
        let log = fs::read_to_string(dir.join("relay.log")).unwrap();
        assert!(log.contains(r#""path":"/v1/refused""#) && log.contains(r#""settled":true"#));
        assert!(log.contains(r#""entry":"cli""#), "the kind of session is all it notes");
        assert!(!log.contains("synthetic-secret") && !log.contains("acct-a"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_answer_serves_the_reports_before_it_and_a_wait_ends_when_its_patience_runs_out() {
        let dir = temp_dir("refused-rounds");
        let ctx = relay_ctx(&dir, vec![]);
        let runtime = runtime_over(ctx.clone());
        let first = ctx.refused_asked.fetch_add(1, Ordering::AcqRel) + 1;
        let second = ctx.refused_asked.fetch_add(1, Ordering::AcqRel) + 1;
        assert_eq!(runtime.refused_pending(), Some(second));
        // The round was started for the first report only: the second still waits.
        runtime.settle_refused(first);
        assert!(await_settled(&ctx.refused_settled, first, Duration::ZERO));
        assert!(!await_settled(
            &ctx.refused_settled,
            second,
            Duration::from_millis(60)
        ));
        assert_eq!(runtime.refused_pending(), Some(second));
        runtime.settle_refused(second);
        assert!(await_settled(&ctx.refused_settled, second, Duration::ZERO));
        // An answer to an earlier report never takes a later one back.
        runtime.settle_refused(first);
        assert_eq!(runtime.refused_pending(), None);
        // Without a runtime behind it there is nothing to wait for or to answer.
        assert_eq!(Runtime::off().refused_pending(), None);
        Runtime::off().settle_refused(1);
        let _ = fs::remove_dir_all(&dir);
    }

    // The socket's connections are shared with the Code tab's leases: many sessions refused at
    // once must not take them all for as long as their reports wait.
    #[test]
    fn reports_past_the_number_that_may_wait_go_back_at_once_and_start_nothing() {
        let dir = temp_dir("refused-many");
        let ctx = relay_ctx(&dir, vec![]);
        let runtime = runtime_over(ctx.clone());
        ctx.refused_waiting
            .store(REFUSED_WAITERS, Ordering::Relaxed);
        let started = Instant::now();
        assert_eq!(
            exchange(&ctx, "/v1/refused", &json!({"entry": "sdk-cli"})),
            json!({"settled": false})
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(runtime.refused_pending(), None);
        assert_eq!(ctx.refused_waiting.load(Ordering::Relaxed), REFUSED_WAITERS);
        // An entry it does not know is not written down.
        ctx.refused_waiting.store(0, Ordering::Relaxed);
        ctx.refused_settled.store(u64::MAX, Ordering::Release);
        exchange(
            &ctx,
            "/v1/refused",
            &json!({"entry": "acct-a synthetic-secret"}),
        );
        let log = fs::read_to_string(dir.join("relay.log")).unwrap();
        assert!(log.contains(r#""entry":"sdk-cli""#) && log.contains(r#""entry":null"#));
        assert!(!log.contains("synthetic-secret") && !log.contains("acct-a"));
        let _ = fs::remove_dir_all(&dir);
    }

    // 12-22: the selected account had no token to lend for a moment, or had to be signed in again.
    // Requests stopped at once with "no account can take over", whatever the queue held, or went
    // out on the Desktop's own login, whose quota had just run out.
    fn without_token(why: Missing, fallbacks: Vec<RelayAccount>) -> RelaySyncInput {
        RelaySyncInput {
            enabled: true,
            desktop_org_uuid: Some("org-same".into()),
            desktop_account_uuid: Some("uuid-desk".into()),
            active: Some(relay_account("acct-a", "")),
            missing: Some(why),
            fallbacks,
            ..RelaySyncInput::default()
        }
    }
    fn age_missing(ctx: &BrokerContext, ago: Duration) {
        ctx.state.write().unwrap().missing.as_mut().unwrap().1 = Instant::now() - ago;
    }

    #[test]
    fn a_login_missing_for_a_moment_is_waited_for() {
        let dir = temp_dir("missing-back");
        let ctx = relay_ctx(&dir, vec![]);
        let mut runtime = runtime_over(ctx.clone());
        runtime.sync(without_token(Missing::Soon("合成原因"), vec![]));
        let back = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            runtime.sync(RelaySyncInput {
                active: Some(relay_account("acct-a", "synthetic-secret-a2")),
                missing: None,
                ..without_token(Missing::SignIn, vec![])
            });
            runtime
        });
        let started = Instant::now();
        let lease = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        let _runtime = back.join().unwrap();
        assert_eq!(lease["access_token"], "synthetic-secret-a2");
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert_eq!(ctx.waiting.load(Ordering::Relaxed), 0);
        assert!(ctx.state.read().unwrap().missing.is_none());
        assert!(!dir.join("relay.log").exists(), "nothing was stopped");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_login_that_stays_missing_leaves_the_request_to_the_queue_and_then_stops_it() {
        let dir = temp_dir("missing-queue");
        let ctx = relay_ctx(&dir, vec![]);
        let mut runtime = runtime_over(ctx.clone());
        let b = || vec![relay_account("acct-b", "synthetic-secret-b")];
        let first = || {
            exchange(
                &ctx,
                "/v1/lease",
                &json!({"exclude": [], "model": "claude-x"}),
            )
        };
        runtime.sync(without_token(Missing::Soon("合成原因"), b()));
        assert!(matches!(
            ctx.state
                .read()
                .unwrap()
                .lease(&[], None, Instant::now(), false),
            Lease::Wait
        ));
        age_missing(&ctx, WAIT_WITH_BACKUP);
        // The wait is counted from when it went missing, over every later look at it.
        runtime.sync(without_token(Missing::Soon("另一个原因"), b()));
        let started = Instant::now();
        assert_eq!(first()["access_token"], "synthetic-secret-b");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(runtime.leased_id().as_deref(), Some("acct-b"));
        // Standing in does not move the default login: the selected account may be back any moment.
        let _ = exchange(&ctx, "/v1/outcome", &json!({"id": "acct-b", "status": 200}));
        assert!(
            ctx.events
                .lock()
                .unwrap()
                .iter()
                .all(|e| !matches!(e, RelayEvent::Switched { .. }))
        );

        // With nobody else it is the long wait, then a stop that says why.
        let alone = || RelaySyncInput {
            note: "接力队列里没有同 Team 的其他账号。".into(),
            ..without_token(Missing::Soon("合成原因"), vec![])
        };
        runtime.sync(alone());
        age_missing(&ctx, WAIT_WITH_BACKUP + Duration::from_secs(1));
        assert!(matches!(
            ctx.state
                .read()
                .unwrap()
                .lease(&[], None, Instant::now(), false),
            Lease::Wait
        ));
        age_missing(&ctx, WAIT_ALONE);
        let stopped = first();
        assert_eq!(stopped["blocked"], true);
        assert_eq!(
            stopped["message"],
            "暂时拿不到 号 acct-a 的登录：合成原因。接力队列里没有同 Team 的其他账号。请稍后重试，或在 AuthBaton 换到别的账号。"
        );
        // The log names the reason and nobody.
        let log = fs::read_to_string(dir.join("relay.log")).unwrap();
        let line: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert_eq!(line["path"], "/v1/lease");
        assert_eq!(line["blocked"], true);
        assert_eq!(line["reason"], "missing");
        assert_eq!(line["model"], "claude-x");
        assert!(line["waited_ms"].is_u64());
        for secret in [
            "acct-a",
            "号",
            "uuid-",
            "org-same",
            "synthetic-secret",
            "合成原因",
        ] {
            assert!(!log.contains(secret), "{secret}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_token_is_still_refused_when_its_login_is_read_again() {
        let dir = temp_dir("missing-refused");
        let ctx = relay_ctx(&dir, vec![]);
        let mut runtime = runtime_over(ctx.clone());
        let held = |token: &str| RelaySyncInput {
            active: Some(relay_account("acct-a", token)),
            missing: None,
            ..without_token(Missing::SignIn, vec![])
        };
        let lease = |body: Value| exchange(&ctx, "/v1/lease", &body);
        let now = || json!({"exclude": [], "remaining_ms": 0});
        let refuse = |generation: &Value| {
            let body = json!({"id": "acct-a", "status": 401, "gen": generation});
            let _ = exchange(&ctx, "/v1/outcome", &body);
        };
        // Refused, then unreadable for a moment, then read as it was.
        runtime.sync(held("synthetic-secret-a"));
        refuse(&lease(now())["gen"]);
        age(&ctx, "acct-a", WAIT_ALONE - Duration::from_secs(1));
        runtime.sync(without_token(Missing::Soon("合成原因"), vec![]));
        // The wait began with the refusal.
        let since = {
            let state = ctx.state.read().unwrap();
            state.waited_since(state.active.as_ref().unwrap()).unwrap()
        };
        assert!(since.elapsed() >= WAIT_ALONE - Duration::from_secs(1));
        runtime.sync(held("synthetic-secret-a"));
        assert_eq!(lease(now())["blocked"], true);
        runtime.sync(held("synthetic-secret-a2"));
        let renewed = lease(now());
        assert_eq!(renewed["access_token"], "synthetic-secret-a2");
        // The refusal comes in while the login cannot be read.
        runtime.sync(without_token(Missing::Soon("合成原因"), vec![]));
        refuse(&renewed["gen"]);
        runtime.sync(held("synthetic-secret-a2"));
        assert_eq!(lease(now())["blocked"], true);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stand_in_is_waited_for_too_and_hands_over_without_moving_the_default_login() {
        let dir = temp_dir("missing-stand-in");
        let ctx = relay_ctx(&dir, vec![]);
        let mut runtime = runtime_over(ctx.clone());
        let b = || relay_account("acct-b", "synthetic-secret-b");
        let c = || relay_account("acct-c", "synthetic-secret-c");
        // The stand-in's token is refused, and nobody else is there: its next one is waited for.
        runtime.sync(without_token(Missing::SignIn, vec![b()]));
        let first = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(first["id"], "acct-b");
        let refused = json!({"id": "acct-b", "gen": first["gen"]});
        let _ = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-b", "status": 401, "gen": first["gen"]}),
        );
        assert!(matches!(
            ctx.state
                .read()
                .unwrap()
                .lease(&[], Some("acct-b"), Instant::now(), false),
            Lease::Wait
        ));
        let b2 = relay_account("acct-b", "synthetic-secret-b2");
        runtime.sync(without_token(Missing::SignIn, vec![b2, c()]));
        let again = exchange(
            &ctx,
            "/v1/lease",
            &json!({"exclude": [], "refused": refused}),
        );
        assert_eq!(again["access_token"], "synthetic-secret-b2");
        // It runs out, and the next in the queue answers: still only standing in.
        let _ = exchange(&ctx, "/v1/outcome", &json!({"id": "acct-b", "status": 429}));
        let next = exchange(&ctx, "/v1/lease", &json!({"exclude": ["acct-b"]}));
        assert_eq!(next["id"], "acct-c");
        let _ = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-c", "status": 200, "switched": true}),
        );
        assert!(ctx.state.read().unwrap().override_active.is_none());
        // Nor when the selected account is back by the time the answer comes.
        runtime.sync(RelaySyncInput {
            active: Some(relay_account("acct-a", "synthetic-secret-a2")),
            missing: None,
            ..without_token(Missing::SignIn, vec![b(), c()])
        });
        let _ = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id": "acct-c", "status": 200, "switched": true}),
        );
        assert!(ctx.state.read().unwrap().override_active.is_none());
        assert!(
            ctx.events
                .lock()
                .unwrap()
                .iter()
                .all(|e| !matches!(e, RelayEvent::Switched { .. }))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_account_to_sign_in_again_is_not_waited_for() {
        let dir = temp_dir("missing-signin");
        let ctx = relay_ctx(&dir, vec![]);
        let mut runtime = runtime_over(ctx.clone());
        let first = || exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        let started = Instant::now();
        let b = vec![relay_account("acct-b", "synthetic-secret-b")];
        runtime.sync(without_token(Missing::SignIn, b));
        assert_eq!(first()["id"], "acct-b");
        runtime.sync(RelaySyncInput {
            note: "队列里 号 b 的额度已见底。".into(),
            ..without_token(Missing::SignIn, vec![])
        });
        let words = "号 acct-a 需要重新登录。队列里 号 b 的额度已见底。请在 AuthBaton 重新登录 号 acct-a，或换到别的账号。";
        assert_eq!(first()["message"], words);
        // So is the request that met the refusal which showed it.
        let named = json!({"exclude": [], "refused": {"id": "acct-a", "gen": "gone"}});
        assert_eq!(exchange(&ctx, "/v1/lease", &named)["message"], words);
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_desktops_own_login_of_the_same_account_serves_a_missing_one() {
        let dir = temp_dir("missing-desktop");
        let ctx = relay_ctx(&dir, vec![]);
        let mut runtime = runtime_over(ctx.clone());
        for why in [Missing::Soon("合成原因"), Missing::SignIn] {
            let b = vec![relay_account("acct-b", "synthetic-secret-b")];
            runtime.sync(RelaySyncInput {
                desktop_account_uuid: Some("uuid-acct-a".into()),
                ..without_token(why, b)
            });
            let own = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
            assert_eq!(
                (&own["active"], &own["blocked"]),
                (&json!(false), &json!(false))
            );
            assert_eq!(runtime.leased_id(), None);
        }
        // A cross-Team selection is still the Desktop's own business.
        runtime.sync(RelaySyncInput {
            desktop_org_uuid: Some("org-other".into()),
            ..without_token(Missing::SignIn, vec![])
        });
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude": []}))["blocked"],
            false
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stopped_request_says_what_stands_in_its_way() {
        let dir = temp_dir("stopped-words");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "synthetic-secret-b")]);
        let generation = refuse_first_lease(&ctx);
        age(&ctx, "acct-a", WAIT_ALONE);
        let named = json!({"exclude": [], "refused": {"id": "acct-a", "gen": generation}});
        // Selected by hand: the queue is there, and not for a refused login.
        ctx.state.write().unwrap().manual = true;
        let words = exchange(&ctx, "/v1/lease", &named)["message"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(words.starts_with("号 acct-a 的登录被拒"), "{words}");
        assert!(words.contains("它是手动换上的"), "{words}");
        // Out of quota, and Fable at its line everywhere else.
        {
            let mut state = ctx.state.write().unwrap();
            state.manual = false;
            state.refused.clear();
            state.fable_low.push("acct-b".into());
        }
        let _ = exchange(&ctx, "/v1/outcome", &json!({"id": "acct-a", "status": 429}));
        let fable = exchange(
            &ctx,
            "/v1/lease",
            &json!({"exclude": [], "model": "claude-fable-5-2"}),
        );
        let words = fable["message"].as_str().unwrap();
        assert!(
            words.contains("刚被限额") && words.contains("Fable 额度都已见底"),
            "{words}"
        );
        // A request on its way from a 429 has that answer to give: nothing is logged as stopped.
        let lines = || {
            fs::read_to_string(dir.join("relay.log"))
                .unwrap()
                .lines()
                .count()
        };
        let before = lines();
        let on = exchange(&ctx, "/v1/lease", &json!({"exclude": ["acct-a", "acct-b"]}));
        assert_eq!(on["blocked"], true);
        assert!(on.get("message").is_none());
        assert_eq!(lines(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    // 12-29: an account at 100% still answered, with a 200 out of the grace; Claude Code told the
    // model to wrap up and it stopped, while another account had quota left.
    fn grace(ctx: &BrokerContext, id: &str, more: Value) -> Value {
        let mut body = json!({"id":id,"status":200,"rl_5h":1.0,"rl_7d":0.5,"grace":true});
        for (key, value) in more.as_object().unwrap() {
            body[key] = value.clone();
        }
        exchange(ctx, "/v1/outcome", &body)
    }

    #[test]
    fn an_answer_out_of_the_grace_sends_the_next_request_to_the_next_account() {
        let dir = temp_dir("grace-moves");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "synthetic-secret-b")]);
        let next = || {
            exchange(
                &ctx,
                "/v1/lease",
                &json!({"exclude": [], "coordinate": true}),
            )
        };
        assert_eq!(next()["id"], "acct-a");
        assert_eq!(
            grace(&ctx, "acct-a", json!({})),
            json!({"ok": true, "promoted": false, "moves": true})
        );
        // As after a 429, one request tries the other account, and its success makes it the one
        // in use.
        let first = next();
        assert_eq!(first["id"], "acct-b");
        let done = exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-b","status":200,"probe":first["probe"],"rl_5h":0.1,"rl_7d":0.1}),
        );
        assert_eq!(done["promoted"], true);
        let events: Vec<RelayEvent> = ctx.events.lock().unwrap().drain(..).collect();
        assert!(matches!(&events[0],
            RelayEvent::Observed { account_id, limited: true, used: Some([100.0, 50.0]), .. }
                if account_id == "acct-a"));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RelayEvent::Switched { to_id } if to_id == "acct-b"))
        );
        let log = fs::read_to_string(dir.join("relay.log")).unwrap();
        assert!(log.contains(r#""grace":"moved""#) && log.contains(r#""grace":null"#));
        assert!(!log.contains("synthetic-secret") && !log.contains("acct-"));
        // The default login has followed and the account left has no quota to be a backup with:
        // an answer still on its way from it belongs to a session that goes on all the same.
        {
            let mut state = ctx.state.write().unwrap();
            state.active = Some(relay_account("acct-b", "synthetic-secret-b"));
            state.fallbacks.clear();
            state.cooldowns.clear();
        }
        assert_eq!(grace(&ctx, "acct-a", json!({}))["moves"], true);
        // The last account's own grace is told.
        assert_eq!(grace(&ctx, "acct-b", json!({}))["moves"], false);
        assert_eq!(next()["id"], "acct-b");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_nowhere_to_go_the_grace_is_told_and_the_account_stays_in_use() {
        let dir = temp_dir("grace-kept");
        let ctx = relay_ctx(&dir, vec![]);
        assert_eq!(grace(&ctx, "acct-a", json!({}))["moves"], false);
        assert!(ctx.state.read().unwrap().cooldowns.is_empty());
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude": []}))["id"],
            "acct-a"
        );
        let log = fs::read_to_string(dir.join("relay.log")).unwrap();
        assert!(log.contains(r#""grace":"kept""#));
        // An account at its line for Fable takes no Fable request over, and any other.
        {
            let mut state = ctx.state.write().unwrap();
            state
                .fallbacks
                .push(relay_account("acct-b", "synthetic-secret-b"));
            state.fable_low.push("acct-b".into());
        }
        let fable = grace(&ctx, "acct-a", json!({"model": "claude-fable-5-2"}));
        assert_eq!(fable["moves"], false);
        let other = grace(&ctx, "acct-a", json!({"model": "claude-opus-5-6"}));
        assert_eq!(other["moves"], true);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_login_selected_by_hand_serves_out_its_grace_and_its_429_then_moves_the_request() {
        let dir = temp_dir("grace-manual");
        let ctx = relay_ctx(&dir, vec![relay_account("acct-b", "synthetic-secret-b")]);
        ctx.state.write().unwrap().manual = true;
        assert_eq!(grace(&ctx, "acct-a", json!({}))["moves"], true);
        let next = exchange(&ctx, "/v1/lease", &json!({"exclude": []}));
        assert_eq!(
            (&next["id"], &next["has_fallback"]),
            (&json!("acct-a"), &json!(true))
        );
        exchange(
            &ctx,
            "/v1/outcome",
            &json!({"id":"acct-a","status":429,"rl_5h":1.0,"rl_7d":0.5}),
        );
        assert_eq!(
            exchange(&ctx, "/v1/lease", &json!({"exclude": ["acct-a"]}))["id"],
            "acct-b"
        );
        ctx.state.write().unwrap().fallbacks.clear();
        assert_eq!(grace(&ctx, "acct-a", json!({}))["moves"], false);
        let _ = fs::remove_dir_all(&dir);
    }

    impl Runtime {
        /// A request of the Mod over the socket's own handler.
        pub(crate) fn exchange(&self, path: &str, body: &Value) -> Value {
            exchange(self.ctx.as_ref().unwrap(), path, body)
        }
        /// As if the selected account had gone without a token `ago` earlier.
        pub(crate) fn age_missing(&self, ago: Duration) {
            age_missing(self.ctx.as_ref().unwrap(), ago);
        }
        /// The Mod's report of a refused terminal request, over the socket's own handler: the
        /// reply it gets, once it gets one.
        pub(crate) fn ask_refused(&self) -> std::thread::JoinHandle<Value> {
            self.ask("/v1/refused", |ctx| &ctx.refused_asked)
        }
        /// The same for a terminal request answered out of the grace.
        pub(crate) fn ask_grace(&self) -> std::thread::JoinHandle<Value> {
            self.ask("/v1/grace", |ctx| &ctx.grace_asked)
        }
        fn ask(
            &self,
            path: &'static str,
            count: fn(&BrokerContext) -> &AtomicU64,
        ) -> std::thread::JoinHandle<Value> {
            let ctx = self.ctx.clone().unwrap();
            let asked = count(&ctx).load(Ordering::Acquire);
            let asker = std::thread::spawn({
                let ctx = ctx.clone();
                move || exchange(&ctx, path, &json!({"entry": "cli"}))
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while count(&ctx).load(Ordering::Acquire) == asked {
                assert!(Instant::now() < deadline, "the report never came in");
                std::thread::sleep(Duration::from_millis(2));
            }
            asker
        }
    }
}
