//! Grok Build. The official CLI renews a login kept on this Mac, which the plain `grok` (~/.grok) uses. The personal
//! cloud renews one moved there as it does Codex and Claude's; this Mac then only uses the access it leases, from a
//! directory of its own (~/.grok-authbaton). Logins stay in the Vault; the UI snapshot is always built afresh.
mod custody;
mod helper;
mod local;
mod pi;
#[cfg(test)]
mod tests;
use crate::{
    cloud, credentials,
    platform::{self, Platform, Result},
    quota::refused_wait,
    status::now,
};
pub use helper::provider;
use local::Login;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

/// Between two readings of an account's quota.
const INTERVAL: u64 = 300;
/// After a refused login or a limit, which another try soon does not change.
const LONG_WAIT: u64 = 600;
const SAVE_FAILED: &str = "Grok 状态保存失败，已暂停变更";

fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn clean(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 160 && !s.chars().any(char::is_control))
        .map(str::to_string)
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Identity {
    user: String,
    team: Option<String>,
    principal: Option<String>,
    kind: Option<String>,
    org: Option<String>,
}
impl Identity {
    fn from(v: &Value, online: bool) -> Result<Self> {
        let string = |local: &str, remote: &str| clean(&v[if online { remote } else { local }]);
        let id = Self {
            user: string("user_id", "userId").ok_or("尚未核对 Grok 用户，请在官方终端完成登录")?,
            team: string("team_id", "teamId"),
            principal: string("principal_id", "principalId"),
            kind: string("principal_type", "principalType"),
            org: string("organization_id", "organizationId"),
        };
        if id.kind.as_deref() == Some("Team") && id.team.is_none() {
            return Err("无法核对团队");
        }
        Ok(id)
    }
    fn same_boundary(&self, next: &Self) -> bool {
        self == next
            || self.team.is_some()
                && self.team == next.team
                && self.kind == next.kind
                && self.org == next.org
    }
    /// The personal cloud recomputes this from xAI's own answer (`xaiOwner`): field order and nulls matter.
    fn owner(&self) -> String {
        hash(&serde_json::to_vec(self).unwrap())
    }
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Quota {
    checked: u64,
    start: u64,
    end: u64,
    period: String,
    remaining: f64,
    prepaid: Option<i64>,
    used: Option<i64>,
    cap: Option<i64>,
}
fn date(v: &Value) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()?
        .timestamp()
        .try_into()
        .ok()
}
impl Quota {
    fn from(b: &Value, time: u64) -> Result<Self> {
        let bad = "套餐额度暂不可读";
        let cfg = &b["config"];
        let p = &cfg["currentPeriod"];
        let start = date(&p["start"])
            .or_else(|| date(&cfg["billingPeriodStart"]))
            .ok_or(bad)?;
        let end = date(&p["end"])
            .or_else(|| date(&cfg["billingPeriodEnd"]))
            .ok_or(bad)?;
        if start > time || time >= end {
            return Err(bad);
        }
        let period = match (
            p["type"].as_str().or(p["periodType"].as_str()),
            (end - start) / 3600,
        ) {
            (Some("USAGE_PERIOD_TYPE_WEEKLY" | "WEEKLY" | "weekly"), 167..=169) => "周",
            (Some("USAGE_PERIOD_TYPE_MONTHLY" | "MONTHLY" | "monthly") | None, 671..=745) => "月",
            _ => return Err(bad),
        };
        let signed_cents = |k: &str| {
            let z = &cfg[k]["val"];
            z.as_i64().or_else(|| z.as_str()?.parse().ok())
        };
        let cents = |k: &str| signed_cents(k).filter(|x| *x >= 0);
        let spent = cfg["creditUsagePercent"]
            .as_f64()
            .or_else(|| {
                if period != "月" {
                    return None;
                }
                let limit = cents("monthlyLimit")?;
                (limit > 0).then_some(100. * cents("used")? as f64 / limit as f64)
            })
            .filter(|x| x.is_finite() && *x >= 0.)
            .ok_or(bad)?;
        Ok(Self {
            checked: time,
            start,
            end,
            period: period.into(),
            remaining: (100. - spent).max(0.),
            // Purchased credit is signed cents. The official CLI shows its magnitude.
            prepaid: signed_cents("prepaidBalance").and_then(i64::checked_abs),
            used: cents("onDemandUsed"),
            cap: cents("onDemandCap"),
        })
    }
}

/// Who renews an account's login.
#[derive(Serialize, Deserialize, Clone)]
#[serde(untagged)]
enum Origin {
    /// The official CLI on this Mac.
    Native {
        owner: Identity,
        fingerprint: String,
    },
    /// The personal cloud. `here`: moved up from this Mac, which keeps what taking it back needs. `since`: a
    /// directory read before that cannot show it gone.
    Cloud {
        cloud_owner: String,
        here: bool,
        since: u64,
    },
}
#[derive(Serialize, Deserialize, Clone)]
struct Row {
    /// For one the cloud renews, its id there.
    id: String,
    label: String,
    team: String,
    #[serde(flatten)]
    origin: Origin,
    expires: Option<u64>,
    quota: Option<Quota>,
    error: Option<String>,
    checked: u64,
    /// Failed readings in a row.
    #[serde(default)]
    failures: u32,
    /// The version of the leased access the last reading used.
    #[serde(default)]
    version: u64,
}
impl Row {
    fn native(&self) -> Result<(&Identity, &str)> {
        match &self.origin {
            Origin::Native { owner, fingerprint } => Ok((owner, fingerprint)),
            Origin::Cloud { .. } => Err("这个账号由个人云端续期，不使用本机登录"),
        }
    }
    fn cloud(&self) -> bool {
        matches!(self.origin, Origin::Cloud { .. })
    }
    fn owner(&self) -> String {
        match &self.origin {
            Origin::Native { owner, .. } => owner.owner(),
            Origin::Cloud { cloud_owner, .. } => cloud_owner.clone(),
        }
    }
    fn key(&self) -> String {
        format!("grok-{}", self.id)
    }
    fn expired(&self) -> bool {
        self.expires.is_some_and(|t| t <= now())
    }
    fn record(&mut self, reading: Result<Quota>) -> Result<()> {
        self.checked = now();
        match reading {
            Ok(quota) => {
                self.failures = 0;
                self.error = None;
                self.quota = Some(quota);
                Ok(())
            }
            Err(error) => {
                self.failures += 1;
                self.error = Some(error.into());
                Err(error)
            }
        }
    }
    fn due(&self, t: u64) -> bool {
        let wait = match self.error.as_deref() {
            None => INTERVAL,
            Some(local::REFUSED | local::LIMITED | local::EXPIRED) => LONG_WAIT,
            // A connection that failed, or one the proxy's exit was not let through: soon, then less often.
            Some(_) => refused_wait(self.failures),
        };
        t.saturating_sub(self.checked) >= wait
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct Journal {
    target: String,
    expected: Option<String>,
    fingerprint: String,
}
/// The cloud account the separate directory signs in with.
#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    id: String,
    owner: String,
    version: u64,
    endpoint: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Event {
    time: u64,
    message: String,
    ok: bool,
}
#[derive(Serialize, Deserialize, Clone)]
struct State {
    version: u8,
    rows: Vec<Row>,
    /// The account ~/.grok is signed in with.
    active: Option<String>,
    edit: Option<local::Edit>,
    journal: Option<Journal>,
    binding: Option<Binding>,
    transfer: Option<custody::Move>,
    records: Vec<Event>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            version: 2,
            rows: vec![],
            active: None,
            edit: None,
            journal: None,
            binding: None,
            transfer: None,
            records: vec![],
        }
    }
}
impl State {
    fn row(&self, id: &str) -> Result<&Row> {
        self.rows
            .iter()
            .find(|r| r.id == id)
            .ok_or("找不到 Grok 账号")
    }
    fn row_mut(&mut self, id: &str) -> Result<&mut Row> {
        self.rows
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or("找不到 Grok 账号")
    }
    fn bound(&self, id: &str) -> bool {
        self.binding.as_ref().is_some_and(|b| b.id == id)
    }
    /// In use by either directory.
    fn in_use(&self, id: &str) -> bool {
        self.active.as_deref() == Some(id) || self.bound(id)
    }
    fn note(&mut self, result: Result<&str>) {
        let message = result.unwrap_or_else(|s| s).into();
        self.records.insert(
            0,
            Event {
                time: now(),
                message,
                ok: result.is_ok(),
            },
        );
        self.records.truncate(100);
    }
}
/// Builds before 2027-01 kept two window groups, relay settings and a cloud list of their own.
fn upgrade(mut v: Value, old: &mut bool) -> Value {
    *old = v["version"] == 1;
    if !*old {
        return v;
    }
    let (group, remote) = (v["groups"][0].take(), v["remote"].take());
    let mut rows = v["rows"].as_array().cloned().unwrap_or_default();
    for r in remote["rows"].as_array().into_iter().flatten() {
        let text = r["label"].as_str().unwrap_or("Grok");
        let (label, team) = text.split_once(" · ").unwrap_or((text, "个人云端"));
        rows.push(json!({"id":r["id"],"label":label,"team":team,"cloud_owner":r["owner"],"here":r["creator"],
            "since":now(),"expires":r["expires"],"quota":null,"error":null,"checked":0}));
    }
    let binding = Some(remote["selection"].clone()).filter(|b| b["external"] == false);
    json!({"version":2,"rows":rows,"active":group["active"],"edit":group["edit"],"journal":group["journal"],
        "binding":binding,"transfer":null,"records":v["records"]})
}

/// The personal cloud as the service last read it, with the access it leased. In memory only.
#[derive(Clone, Default)]
struct Shared {
    config: cloud::Config,
    leases: HashMap<String, Lease>,
}
#[derive(Clone)]
struct Lease {
    access: String,
    version: u64,
    expires: u64,
}
impl Shared {
    fn of(runtime: &cloud::Runtime) -> Self {
        let config = runtime.config.clone();
        let leases = grok_accounts(&config)
            .filter_map(|a| {
                let id = a["id"].as_str()?;
                Some((id.to_string(), lease(runtime, id)?))
            })
            .collect();
        Self { config, leases }
    }
    fn api(&self, platform: &Platform, action: &str, body: Value) -> Result<Value> {
        if !self.config.paired {
            return Err("请先在个人云端配对");
        }
        cloud::api(platform, &self.config, action, body)
    }
}
/// The Grok accounts in the personal cloud's directory that are not still on their way there.
fn grok_accounts(config: &cloud::Config) -> impl Iterator<Item = &Value> {
    config
        .accounts
        .iter()
        .filter(|a| config.paired && a["provider"] == "xai" && a["state"] != "awaiting_handoff")
}
fn lease(runtime: &cloud::Runtime, id: &str) -> Option<Lease> {
    let v = runtime.lease(id)?;
    Some(Lease {
        access: v["access_token"].as_str()?.into(),
        version: v["version"].as_u64()?,
        expires: v["expires_at"].as_u64()?,
    })
}

#[derive(Clone, Default)]
struct Observation {
    installed: bool,
    cli: Option<PathBuf>,
    version: Option<String>,
    /// The leader's process and how many clients it has, in ~/.grok and in the separate directory.
    leader: Option<(u64, u64)>,
    bound_leader: Option<(u64, u64)>,
    configured: Option<bool>,
    conflict: bool,
    login: Option<String>,
    found: Option<String>,
    team: Option<String>,
    observed: u64,
    /// How the separate directory's sign-in stands.
    helper: Option<&'static str>,
}
#[derive(Clone)]
struct Engine {
    /// A login waiting to be confirmed. In memory only, dropped on timeout.
    review: Option<(String, u64, Login)>,
    root: PathBuf,
    home: PathBuf,
    platform: Platform,
    state: State,
    seen: Observation,
    shared: Shared,
    found: Found,
}
/// What a job leaves for the service.
#[derive(Clone, Default)]
pub struct Found {
    /// Accounts of the cloud whose leased access xAI refused, to be leased anew.
    pub refused: Vec<String>,
    /// Lines for the quota log, one a query.
    pub asked: Vec<Value>,
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Request {
    action: String,
    account: Option<String>,
    enabled: Option<bool>,
    confirm: Option<bool>,
    /// For a switch: the account in use when the person confirmed it, and whether they were told of open windows.
    expected: Option<String>,
    live: Option<bool>,
}
impl Request {
    fn id(&self) -> Result<&str> {
        self.account.as_deref().ok_or("请选择账号")
    }
    fn confirmed(&self) -> Result<()> {
        if self.confirm == Some(true) {
            Ok(())
        } else {
            Err("需要先确认操作")
        }
    }
}
impl Engine {
    fn dir(&self) -> PathBuf {
        self.home.join(".grok")
    }
    fn save(&self) -> Result<()> {
        platform::private_dir(&self.root)?;
        platform::write_json(
            &self.root.join("state.json"),
            &serde_json::to_value(&self.state).map_err(|_| "无法保存 Grok 账号")?,
        )
    }
    fn observe(&mut self, discover: bool) -> Result<()> {
        let dir = self.dir();
        let bin = local::cli(&self.home);
        let mut seen = Observation {
            installed: bin.is_some(),
            cli: bin.clone(),
            observed: now(),
            version: self.seen.version.clone(),
            ..Default::default()
        };
        if let Some(bin) = bin {
            if discover || seen.version.is_none() {
                seen.version = local::version(&bin, &dir);
            }
            if dir.exists() {
                seen.leader = local::observe(&bin, &dir)
            }
            if self.state.binding.is_some() {
                seen.bound_leader = local::observe(&bin, &self.separate_dir())
            }
        }
        if dir.exists() {
            local::check_dir(&dir)?;
            let (_, config) = local::config(&dir)?;
            seen.configured = local::leader(&config);
            seen.conflict = local::managed(&config);
            if !discover && self.state.rows.iter().all(Row::cloud) {
                // The sign-in there is read only when asked for, until an account of this Mac's joins.
                seen.found = self.seen.found.clone();
                seen.team = self.seen.team.clone();
            } else if let Some(login) = local::read(&dir)? {
                seen.login = Some(login.fingerprint());
                seen.found = clean(&login.entry["email"]).or_else(|| Some("本机登录".into()));
                seen.team = clean(&login.entry["team_name"]);
                seen.conflict |= login.native().is_err();
            }
        }
        self.seen = seen;
        self.settle_native()
    }
    /// Which account ~/.grok is signed in with now, by what its file holds.
    fn settle_native(&mut self) -> Result<()> {
        let mut active = self
            .state
            .rows
            .iter()
            .find(|r| {
                r.native()
                    .is_ok_and(|(_, fp)| Some(fp) == self.seen.login.as_deref())
            })
            .map(|r| r.id.clone());
        let journal = self.state.journal.clone();
        if let Some(j) = &journal {
            if self.seen.login.as_ref() == Some(&j.fingerprint) {
                active = Some(j.target.clone())
            } else if self.seen.login != j.expected {
                return Err("上次换号结果不确定，请重新核对本机登录");
            }
            self.state.journal = None;
        }
        // The CLI renewed the login: taken once both the file and xAI say whose it is.
        if active.is_none()
            && let Some(id) = self.state.active.clone()
            && self.seen.login.is_some()
            && !self.seen.conflict
        {
            let dir = self.dir();
            let login = local::read(&dir)?.ok_or("登录已更改")?;
            if self.state.row(&id)?.native()?.0 == &login.identity()? {
                let identity = local::verify(&login)?;
                if local::read(&dir)?.is_none_or(|x| x.fingerprint() != login.fingerprint()) {
                    return Err("登录更新中，请稍后再试");
                }
                self.remember(&login, identity)?;
                active = Some(id);
            }
        }
        if active != self.state.active || journal.is_some() {
            self.state.active = active;
            self.save()?;
        }
        Ok(())
    }
    fn remember(&mut self, login: &Login, owner: Identity) -> Result<String> {
        login.native()?;
        let prior = self
            .state
            .rows
            .iter()
            .position(|r| r.native().is_ok_and(|(o, _)| *o == owner));
        let id = match prior {
            Some(i) => self.state.rows[i].id.clone(),
            None => platform::random_id()?,
        };
        let row = Row {
            origin: Origin::Native {
                owner,
                fingerprint: login.fingerprint(),
            },
            label: clean(&login.entry["email"]).unwrap_or_else(|| format!("Grok · {}", &id[..5])),
            team: clean(&login.entry["team_name"]).unwrap_or_else(|| {
                if login.entry["team_id"].is_string() {
                    "团队".into()
                } else {
                    "个人".into()
                }
            }),
            expires: date(&login.entry["expires_at"]),
            // The same account on a renewed login keeps its last reading until the next one.
            quota: prior.and_then(|i| self.state.rows[i].quota.clone()),
            checked: 0,
            error: None,
            failures: 0,
            version: 0,
            id: id.clone(),
        };
        self.platform.vault_write(&row.key(), &login.map())?;
        if let Some(i) = prior {
            self.state.rows[i] = row
        } else {
            self.state.rows.push(row)
        }
        self.save()?;
        Ok(id)
    }
    fn vault(&self, row: &Row) -> Result<Login> {
        let (owner, fingerprint) = row.native()?;
        let v = self.platform.vault_read(&row.key())?;
        let l = local::parse(&v)?.ok_or("需要重新登录 Grok")?;
        if l.fingerprint() != fingerprint || &l.identity()? != owner {
            return Err("保存的登录与账号不匹配");
        }
        Ok(l)
    }
    fn asked(&mut self, id: &str, result: Result<()>) {
        let state = match result {
            Ok(()) => "ready",
            Err(local::REFUSED) => "unauthorized",
            Err(local::LIMITED) => "rate_limited",
            Err(_) => "retry",
        };
        self.found.asked.push(
            json!({"at":now(),"account":id,"tool":"grokbuild","state":state,"note":result.err()}),
        );
    }
    /// Reads one account's quota with its own login: never through the directory another is signed in to.
    fn check(&mut self, id: &str) -> Result<()> {
        let row = self.state.row(id)?;
        if !row.cloud() {
            let reading = if row.expired() {
                Err(local::EXPIRED)
            } else {
                self.vault(row)
                    .and_then(|login| local::quota(&login, row.native()?.0))
            };
            let result = self.state.row_mut(id)?.record(reading);
            if result != Err(local::EXPIRED) {
                self.asked(id, result);
            }
            self.save()?;
            return result;
        }
        let owner = row.owner();
        // The service leases it again on its own; until then there is nothing to ask with.
        let lease = self
            .shared
            .leases
            .get(id)
            .cloned()
            .ok_or(cloud::LEASE_PENDING)?;
        let reading = local::leased_quota(&lease.access, &owner);
        if matches!(reading, Err(local::REFUSED)) {
            self.found.refused.push(id.into());
        }
        let row = self.state.row_mut(id)?;
        row.version = lease.version;
        row.expires = Some(lease.expires);
        let reading = reading.map(|(label, team, quota)| {
            row.label = label.unwrap_or_else(|| row.label.clone());
            row.team = team.unwrap_or_else(|| row.team.clone());
            quota
        });
        let result = row.record(reading);
        self.asked(id, result);
        self.save()?;
        result
    }
    /// Signs ~/.grok in with a login this Mac renews.
    fn apply(&mut self, target: &str, allow_live: bool) -> Result<&'static str> {
        let expected = self.state.active.clone();
        let expected_leader = self.seen.leader;
        self.observe(true)?;
        if expected != self.state.active || expected_leader != self.seen.leader {
            return Err("窗口或登录已改变，请重新确认");
        }
        if self.seen.conflict {
            return Err("~/.grok 由其他登录助手管理，没有改动");
        }
        let dir = self.dir();
        let row = self.state.row(target)?.clone();
        let live = self.seen.leader;
        if live.is_none() && dir.join("leader.sock").exists() {
            return Err("无法核对 Leader 状态，已暂停换号");
        }
        if live.is_some() && !allow_live {
            return Err("请先确认打开的 Grok 窗口都已空闲");
        }
        if let Some(source) = &expected {
            // An open window would go on with its history under the other team's account.
            if live.is_some()
                && !self
                    .state
                    .row(source)?
                    .native()?
                    .0
                    .same_boundary(row.native()?.0)
            {
                return Err("两个账号不在同一个团队，请先关掉打开的 Grok 窗口再换");
            }
        } else if self.seen.login.is_some() {
            return Err("请先加入当前登录，避免覆盖未保存的账号");
        }
        let next = self.vault(&row)?;
        next.native()?;
        let (owner, fingerprint) = row.native()?;
        // Access that ran out cannot be asked whose it is. It was when the login was saved, and the CLI renews it.
        if !row.expired() && &local::verify(&next)? != owner {
            return Err("目标账号与登录不一致");
        }
        platform::private_dir(&dir)?;
        local::check_dir(&dir)?;
        let _primary = local::lock(&dir, "auth.json.lock")?;
        let _commit = local::lock(&dir, "auth.json.commit.lock")?;
        let p = dir.join("auth.json");
        let before = local::file(&p)?;
        let current = local::read(&dir)?;
        if current.as_ref().map(Login::fingerprint) != self.seen.login
            || current.as_ref().is_some_and(|l| l.scope != next.scope)
        {
            return Err("登录已变更，请重新检查");
        }
        if let Some(login) = current
            && let Some(source) = expected
        {
            let original = self.state.row(&source)?;
            if &login.identity()? != original.native()?.0 {
                return Err("当前登录身份已变更");
            }
            self.platform.vault_write(&original.key(), &login.map())?;
        }
        if let Some(bin) = local::cli(&self.home)
            && local::observe(&bin, &dir) != live
        {
            return Err("打开的窗口已变化，请重新核对");
        }
        self.state.journal = Some(Journal {
            target: row.id.clone(),
            expected: self.seen.login.clone(),
            fingerprint: fingerprint.to_owned(),
        });
        self.save()?;
        local::replace(
            &p,
            before.as_deref(),
            &serde_json::to_vec_pretty(&next.map()).unwrap(),
            true,
        )?;
        if local::read(&dir)?.is_none_or(|l| {
            l.fingerprint() != fingerprint || l.identity().ok().as_ref() != Some(owner)
        }) {
            return Err("写入后未能确认，请检查 Grok 当前登录");
        }
        self.seen.login = Some(fingerprint.to_owned());
        self.state.active = Some(row.id);
        self.state.journal = None;
        self.save()?;
        Ok(if live.is_some() {
            "登录已换好，请在打开的窗口里确认新账号"
        } else {
            "登录已换好，下次打开 grok 时生效"
        })
    }

    fn run(
        &mut self,
        r: Request,
        cancel: &AtomicBool,
        code: &Mutex<Option<String>>,
    ) -> Result<&'static str> {
        if self.state.transfer.is_some()
            && !matches!(
                r.action.as_str(),
                "resume-transfer" | "abort-transfer" | "inspect" | "poll"
            )
        {
            return Err("请先完成或放弃上次没做完的交接");
        }
        match r.action.as_str() {
            "inspect" => {
                self.observe(true)?;
                Ok("已检查 Grok CLI 和本机登录")
            }
            "leader" | "restore" => {
                r.confirmed()?;
                let dir = self.dir();
                platform::private_dir(&dir)?;
                let value = if r.action == "restore" {
                    None
                } else {
                    Some(r.enabled.ok_or("请选择启动方式")?)
                };
                self.state.edit = local::set_leader(&dir, self.state.edit.as_ref(), value)?;
                self.save()?;
                self.observe(false)?;
                Ok("启动设置已保存，现有窗口不会重启")
            }
            "discard" => {
                self.review = None;
                Ok("已放弃此次登录")
            }
            "accept" => {
                r.confirmed()?;
                let (nonce, expires, login) = self.review.as_ref().ok_or("请重新登录")?;
                if *expires <= now() || r.id()? != nonce {
                    return Err("待确认的登录已改变");
                }
                let login = login.clone();
                let owner = login.identity()?;
                self.not_active(&owner)?;
                let id = self.remember(&login, owner)?;
                self.review = None;
                let _ = self.check(&id);
                Ok("已保存 Grok 登录，在用的账号没有变")
            }
            "adopt" => {
                r.confirmed()?;
                self.review = None;
                let dir = self.dir();
                let login = local::read(&dir)?.ok_or("尚未登录 Grok")?;
                if self.seen.login.as_ref() != Some(&login.fingerprint()) || self.seen.conflict {
                    return Err("登录或设置已变更，请先检查本机登录");
                }
                login.native()?;
                let owner = local::verify(&login)?;
                if local::read(&dir)?.is_none_or(|l| login.fingerprint() != l.fingerprint()) {
                    return Err("本机登录已更新，请再检查一次");
                }
                let id = self.remember(&login, owner)?;
                self.state.active = Some(id.clone());
                self.save()?;
                let _ = self.check(&id);
                Ok("已加入 Grok 账号")
            }
            "browser" | "device" => {
                r.confirmed()?;
                self.review = None;
                let bin = local::cli(&self.home).ok_or("请先安装官方 Grok CLI")?;
                let tmp = self.root.join(format!("login-{}", platform::random_id()?));
                let login = local::run_login(&bin, &tmp, r.action == "device", cancel, code);
                let _ = std::fs::remove_dir_all(&tmp);
                let login = login?;
                login.native()?;
                let owner = local::verify(&login)?;
                if cancel.load(Ordering::Acquire) {
                    return Err("已取消登录");
                }
                let Some(id) = r.account else {
                    self.not_active(&owner)?;
                    self.review = Some((platform::random_id()?, now() + 300, login));
                    return Ok("请在 5 分钟内确认账号与团队");
                };
                // Signing an account in again: whose it is was settled, so nothing is left to confirm.
                let row = self.state.row(&id)?;
                if row.owner() != owner.owner() {
                    return Err("不是原来的用户和团队，请另存为新账号");
                }
                if row.cloud() {
                    return self.renew_cloud(&id, &login, owner);
                }
                self.not_active(&owner)?;
                self.remember(&login, owner)?;
                let _ = self.check(&id);
                Ok("已更新 Grok 登录，在用的账号没有变")
            }
            "check" => {
                self.check(r.id()?)?;
                Ok("已重新查询额度，没有换号")
            }
            "refresh" => {
                self.observe(true)?;
                self.sync()?;
                // One the cloud has no access for right now says so on its card.
                let ids: Vec<_> = self
                    .state
                    .rows
                    .iter()
                    .filter(|r| !r.cloud() || self.shared.leases.contains_key(&r.id))
                    .map(|r| r.id.clone())
                    .collect();
                let mut ok = true;
                for id in ids {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    ok &= self.check(&id).is_ok()
                }
                if ok {
                    Ok("已刷新 Grok 额度")
                } else {
                    Err("部分额度未能更新，已保留上次读数")
                }
            }
            "remove" => {
                r.confirmed()?;
                let row = self.state.row(r.id()?)?.clone();
                row.native()?;
                if self.state.in_use(&row.id) || self.state.journal.is_some() {
                    return Err("这个账号正在使用，请先换到其他账号");
                }
                self.platform.vault_delete(&row.key())?;
                self.state.rows.retain(|x| x.id != row.id);
                Ok("已从本机移除，保留官方登录和会话")
            }
            "switch" => {
                r.confirmed()?;
                self.observe(true)?;
                let id = r.id()?;
                let cloud = self.state.row(id)?.cloud();
                let current = if cloud {
                    self.state.binding.as_ref().map(|b| b.id.as_str())
                } else {
                    self.state.active.as_deref()
                };
                if r.expected.as_deref() != current {
                    return Err("在用账号已改变，请重新确认");
                }
                if cloud {
                    self.use_cloud(id)
                } else {
                    self.apply(id, r.live == Some(true))
                }
            }
            "unbind" => {
                r.confirmed()?;
                self.unbind()?;
                Ok("独立目录不再使用这个账号；已发出的短期登录到期前可能仍可用")
            }
            "to-cloud" | "from-cloud" | "cloud-remove" | "resume-transfer" | "abort-transfer" => {
                r.confirmed()?;
                self.custody(&r)
            }
            "poll" => {
                self.observe(false)?;
                self.sync()?;
                self.refresh_helper()?;
                let t = now();
                let due = self
                    .state
                    .rows
                    .iter()
                    .filter(|r| {
                        if !r.cloud() {
                            return r.due(t);
                        }
                        // Access renewed since the last reading may be taken where that one was not.
                        self.shared.leases.get(&r.id).is_some_and(|l| {
                            r.due(t) || (r.error.is_some() && l.version > r.version)
                        })
                    })
                    .min_by_key(|r| (!self.state.in_use(&r.id), r.checked))
                    .map(|r| r.id.clone());
                if let Some(id) = due {
                    let _ = self.check(&id);
                }
                Ok("已检查")
            }
            _ => Err("不支持的 Grok 操作"),
        }
    }
    /// The CLI renews the login in ~/.grok itself: a second copy of it would be renewed twice.
    fn not_active(&self, owner: &Identity) -> Result<()> {
        let active = self.state.active.as_deref();
        if active.is_some_and(|id| self.state.row(id).is_ok_and(|a| a.owner() == owner.owner())) {
            return Err("这个账号正在使用，请在原终端更新登录后重新检查");
        }
        Ok(())
    }
}
type Work = JoinHandle<(Engine, Result<&'static str>, bool)>;
#[derive(Default)]
pub struct Runtime {
    engine: Option<Engine>,
    job: Option<Work>,
    message: Option<String>,
    cancel: Arc<AtomicBool>,
    code: Arc<Mutex<Option<String>>>,
    next: u64,
    fault: bool,
    /// The message came from a background look, and goes once one finds nothing wrong.
    passing: bool,
    /// The job is a background look: a command waits for it instead of being refused.
    background: bool,
    queued: Option<Request>,
}
impl Runtime {
    pub fn start(root: &Path, home: &Path, platform: Platform) -> Self {
        let root = root.join("grok");
        let mut old = false;
        let read = platform::read_json(&root.join("state.json")).and_then(|v| match v {
            Some(v) => serde_json::from_value::<State>(upgrade(v, &mut old))
                .ok()
                .filter(|x| x.version == 2)
                .ok_or("Grok 账号数据无效，已停止变更"),
            None => Ok(State::default()),
        });
        let message = read.as_ref().err().map(|e| e.to_string());
        let cli = local::cli(home);
        let mut fault = read.is_err();
        let engine = Engine {
            review: None,
            root,
            home: home.into(),
            state: read.unwrap_or_default(),
            platform,
            seen: Observation {
                installed: cli.is_some(),
                cli,
                ..Default::default()
            },
            shared: Shared::default(),
            found: Found::default(),
        };
        // The sign-in helper reads this file too, from a process of its own.
        fault |= old && engine.save().is_err();
        Self {
            fault,
            message,
            engine: Some(engine),
            ..Default::default()
        }
    }
    pub fn snapshot(&self, cloud: &cloud::Runtime) -> Value {
        let Some(e) = self.engine.as_ref() else {
            return Value::Null;
        };
        let (s, seen) = (&e.state, &e.seen);
        let accounts: Vec<_> = s
            .rows
            .iter()
            .map(|r| {
                json!({"id":r.id,"label":r.label,"team":r.team,"expires":r.expires,"quota":r.quota,"error":r.error,
                    "reauth":!r.cloud() && r.error.as_deref() == Some(local::REFUSED),"active":s.active.as_ref() == Some(&r.id),"bound":s.bound(&r.id),"cloud":custody::view(r, cloud)})
            })
            .collect();
        let review = e.review.as_ref().map(|(nonce, _, l)| {
            json!({"id":nonce,"label":clean(&l.entry["email"]).unwrap_or_else(||"Grok".into()),"team":clean(&l.entry["team_name"])})
        });
        let transfer = s.transfer.as_ref().map(|t| t.view(self.busy()));
        json!({"installed":seen.installed,"cli":seen.cli,"version":seen.version,"dir":e.dir(),"leader":seen.configured,
            "edited":s.edit.is_some(),"managed":seen.conflict,"login":seen.found,"team":seen.team,"checked":seen.observed,
            "windows":seen.leader.map(|v| v.1),"bound_windows":seen.bound_leader.map(|v| v.1),"helper":seen.helper,
            "paired":cloud.config.paired,"accounts":accounts,"transfer":transfer,"review":review,"records":s.records,
            "busy":self.busy(),"message":self.message,"user_code":self.code.lock().ok().and_then(|v| v.clone())})
    }
    pub fn command(&mut self, r: Request, cloud: &cloud::Runtime) -> Result<()> {
        if self.fault {
            return Err("存储异常，已暂停 Grok 变更");
        }
        if r.action == "usage" {
            let root = &self.engine.as_ref().ok_or("Grok 服务未启动")?.root;
            platform::private_dir(root)?;
            return platform::write_json(&root.join("usage.json"), &json!({"enabled":true}));
        }
        if r.action == "dismiss" {
            self.message = None;
            return Ok(());
        }
        if r.action == "stop" {
            self.cancel.store(true, Ordering::Release);
            // One still waiting for a background look never starts.
            if self.queued.take().is_some() {
                self.message = Some("已取消".into());
            }
            return Ok(());
        }
        if self.busy() {
            return Err("Grok 正在处理上一项操作");
        }
        if self.job.is_some() {
            self.queued = Some(r);
            return Ok(());
        }
        self.spawn(r, cloud)
    }
    /// Nothing is on its way to or from the cloud, which unpairing would cut short.
    pub fn settled(&self) -> Result<()> {
        if self.busy() {
            return Err("Grok 正在处理上一项操作");
        }
        match self
            .engine
            .as_ref()
            .is_some_and(|e| e.state.transfer.is_some())
        {
            true => Err("有没结束的转换，请先完成或放弃"),
            false => Ok(()),
        }
    }
    /// Doing what someone asked for.
    fn busy(&self) -> bool {
        self.queued.is_some() || self.job.is_some() && !self.background
    }
    fn spawn(&mut self, r: Request, cloud: &cloud::Runtime) -> Result<()> {
        let mut e = self.engine.clone().ok_or("Grok 服务未启动")?;
        e.shared = Shared::of(cloud);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let code = self.code.clone();
        let background = r.action == "poll";
        self.background = background;
        if !background {
            self.message = None;
        }
        self.job = Some(std::thread::spawn(move || {
            let result = e.run(r, &cancel, &code);
            e.seen.helper = e.helper_status();
            if let Ok(mut value) = code.lock() {
                *value = None;
            }
            if !background {
                e.state.note(result);
                if e.save().is_err() {
                    return (e, Err(SAVE_FAILED), false);
                }
            }
            (e, result, background)
        }));
        Ok(())
    }
    /// Runs what is due, and hands over what the last job found.
    pub fn tick(&mut self, cloud: &cloud::Runtime) -> Found {
        let mut found = Found::default();
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            match self.job.take().unwrap().join() {
                Ok((mut engine, result, background)) => {
                    found = std::mem::take(&mut engine.found);
                    self.engine = Some(engine);
                    self.next = now() + 15;
                    if !background || result.is_err() {
                        self.message = Some(result.unwrap_or_else(|e| e).into());
                        self.passing = background;
                    } else if self.passing {
                        self.message = None;
                    }
                    self.fault |= result == Err(SAVE_FAILED);
                }
                Err(_) => {
                    self.fault = true;
                    self.message = Some("Grok 操作中断，请重启后核对".into());
                }
            }
        }
        if let Some(e) = self.engine.as_mut()
            && e.review
                .as_ref()
                .is_some_and(|(_, expires, _)| *expires <= now())
        {
            e.review = None;
            self.message = Some("确认已超时，请重新登录".into());
        }
        if self.fault || self.job.is_some() {
            return found;
        }
        if let Some(r) = self.queued.take() {
            if let Err(e) = self.spawn(r, cloud) {
                self.message = Some(e.into());
            }
            return found;
        }
        if now() < self.next {
            return found;
        }
        self.next = now() + 15;
        if self.engine.as_ref().is_some_and(|e| {
            !e.state.rows.is_empty()
                || e.state.binding.is_some()
                || grok_accounts(&cloud.config).next().is_some()
        }) {
            let _ = self.spawn(
                Request {
                    action: "poll".into(),
                    ..Default::default()
                },
                cloud,
            );
        }
        found
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release)
    }
}
