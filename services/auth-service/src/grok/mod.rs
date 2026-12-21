//! Grok Build. The official CLI owns native expiry/refresh. Account secrets
//! stay in the existing Vault. UI snapshots are always constructed afresh.
mod local;
mod pi;
mod remote;
#[cfg(test)]
mod tests;
use crate::{
    platform::{self, Platform, Result},
    status::now,
};
use local::Login;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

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
    pool: Option<String>,
    included: bool,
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
            pool: clean(&cfg["entitlementPoolId"]).map(|s| hash(s.as_bytes())),
            included: cfg["billingRoute"] == "included",
        })
    }
    fn fresh(&self, t: u64) -> bool {
        self.checked <= t && t - self.checked <= 300 && self.start <= t && self.end > t
    }
}
// A quota lease inside the Worker's five-minute renewal window could
// rotate a grant. Allow a minute for transit and clock differences.
const CLOUD_QUOTA_MARGIN: u64 = 360;

// Keep native rows in their original on-disk shape. A cloud account has
// no Vault login or token fingerprint. Its identity comes from /user.
#[derive(Serialize, Deserialize, Clone)]
#[serde(untagged)]
enum Origin {
    Native {
        owner: Identity,
        fingerprint: String,
    },
    Cloud {
        cloud_owner: String,
        identity: Option<Identity>,
        version: u64,
        automatic: bool,
    },
}
#[derive(Serialize, Deserialize, Clone)]
struct Row {
    id: String,
    label: String,
    team: String,
    #[serde(flatten)]
    origin: Origin,
    expires: Option<u64>,
    quota: Option<Quota>,
    error: Option<String>,
    checked: u64,
    participate: bool,
    #[serde(default)]
    samples: Vec<(u64, f64)>,
}
impl Row {
    fn identity(&self) -> Option<&Identity> {
        match &self.origin {
            Origin::Native { owner, .. } => Some(owner),
            Origin::Cloud { identity, .. } => identity.as_ref(),
        }
    }
    fn same_boundary(&self, next: &Row) -> bool {
        self.identity()
            .zip(next.identity())
            .is_some_and(|(a, b)| a.same_boundary(b))
    }
    fn available_for_relay(&self, t: u64) -> bool {
        match self.origin {
            Origin::Native { .. } => self.expires.is_none_or(|expires| expires > t + 120),
            Origin::Cloud { .. } => self
                .expires
                .is_some_and(|expires| expires > t + CLOUD_QUOTA_MARGIN),
        }
    }
    fn native(&self) -> Result<(&Identity, &str)> {
        match &self.origin {
            Origin::Native { owner, fingerprint } => Ok((owner, fingerprint)),
            Origin::Cloud { .. } => Err("云端账号不使用本机登录"),
        }
    }
    fn key(&self) -> String {
        format!("grok-{}", self.id)
    }
    fn record_quota(&mut self, reading: Result<Quota>) -> Result<()> {
        match reading {
            Ok(q) => {
                self.update(q);
                Ok(())
            }
            Err(error) => {
                self.error = Some(error.into());
                self.checked = now();
                Err(error)
            }
        }
    }
    fn update(&mut self, next: Quota) {
        if self.quota.as_ref().is_none_or(|q| {
            q.start != next.start
                || q.end != next.end
                || q.pool != next.pool
                || q.remaining < next.remaining
                || next.checked.saturating_sub(q.checked) > 3600
        }) {
            self.samples.clear()
        }
        if self.samples.last().is_none_or(|(_, v)| *v > next.remaining) {
            self.samples.push((next.checked, next.remaining));
        }
        if self.samples.len() > 96 {
            self.samples.remove(0);
        }
        self.checked = next.checked;
        self.error = None;
        self.quota = Some(next)
    }
    fn slack(&self, t: u64, limit: u8) -> Option<f64> {
        let q = self.quota.as_ref()?;
        let (start, left) = *self.samples.first()?;
        let span = self.samples.last()?.0.checked_sub(start)?;
        if self.samples.len() < 4 || span < 3600 || left <= q.remaining || !q.fresh(t) {
            return None;
        }
        Some(
            (q.end - t) as f64
                - (q.remaining - limit as f64).max(0.) * span as f64 / (left - q.remaining),
        )
    }
}
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct Group {
    active: Option<String>,
    edit: Option<local::Edit>,
    pending: Option<Pending>,
    journal: Option<Journal>,
    automatic: bool,
    smart: bool,
    hold: u64,
}
#[derive(Serialize, Deserialize, Clone)]
struct Pending {
    target: String,
    from: Option<String>,
    at: u64,
    auto: bool,
    instance: Option<u64>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Journal {
    target: String,
    expected: Option<String>,
    fingerprint: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Event {
    time: u64,
    group: usize,
    message: String,
    ok: bool,
}
#[derive(Serialize, Deserialize, Clone)]
struct State {
    version: u8,
    rows: Vec<Row>,
    groups: [Group; 2],
    selected: usize,
    limit: u8,
    records: Vec<Event>,
    #[serde(default)]
    remote: remote::State,
}
impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            rows: vec![],
            groups: Default::default(),
            selected: 0,
            limit: 3,
            records: vec![],
            remote: Default::default(),
        }
    }
}
impl State {
    fn group(&self) -> &Group {
        &self.groups[self.selected]
    }
    fn group_mut(&mut self) -> &mut Group {
        &mut self.groups[self.selected]
    }
    fn row(&self, id: &str) -> Result<&Row> {
        self.rows
            .iter()
            .find(|r| r.id == id)
            .ok_or("找不到 Grok 账号")
    }
    // The official client's two directories have different login owners.
    // Both use the same quota rows and relay policy, never each other's files.
    fn cloud_group(&self) -> bool {
        self.selected == 1 && self.remote.cloud_binding().is_some()
    }
    fn active_id(&self) -> Option<&str> {
        if self.cloud_group() {
            self.remote.cloud_binding()
        } else {
            self.group().active.as_deref()
        }
    }
    fn relay_rows(&self) -> &[Row] {
        if self.cloud_group() {
            &self.remote.deck
        } else {
            &self.rows
        }
    }
    fn relay_rows_mut(&mut self) -> &mut Vec<Row> {
        if self.cloud_group() {
            &mut self.remote.deck
        } else {
            &mut self.rows
        }
    }
    fn relay_row(&self, id: &str) -> Result<&Row> {
        self.relay_rows()
            .iter()
            .find(|row| row.id == id)
            .ok_or("窗口组内找不到此账号，请重新同步")
    }
    fn note(&mut self, result: Result<&str>) {
        let msg = result.unwrap_or_else(|s| s);
        self.records.insert(
            0,
            Event {
                time: now(),
                group: self.selected,
                message: msg.into(),
                ok: result.is_ok(),
            },
        );
        self.records.truncate(100);
    }
    fn candidate(&self, t: u64) -> Option<&Row> {
        let current = self.relay_row(self.active_id()?).ok()?.quota.as_ref()?;
        if current.remaining > self.limit as f64 {
            return None;
        }
        self.next_at_limit(t)
    }
    // The preview uses exactly the same eligibility and order as a real handoff.
    // It can be shown before the current account reaches its threshold.
    fn next_at_limit(&self, t: u64) -> Option<&Row> {
        let g = self.group();
        let a = self.relay_row(self.active_id()?).ok()?;
        let current = a.quota.as_ref()?;
        if !a.participate
            || (self.cloud_group() && !a.available_for_relay(t))
            || a.error.is_some()
            || !current.fresh(t)
            || !current.included
            || current.pool.is_none()
        {
            return None;
        }
        let mut candidates: Vec<_> = self
            .relay_rows()
            .iter()
            .filter(|r| {
                r.id != a.id
                    && r.participate
                    && r.same_boundary(a)
                    && r.error.is_none()
                    && r.available_for_relay(t)
                    && r.quota.as_ref().is_some_and(|q| {
                        q.included
                            && q.period == current.period
                            && q.fresh(t)
                            && q.remaining > self.limit as f64
                            && q.pool.is_some()
                            && q.pool != current.pool
                    })
            })
            .collect();
        if g.smart && g.hold <= t && candidates.iter().all(|r| r.slack(t, self.limit).is_some()) {
            candidates.sort_by(|a, b| {
                a.slack(t, self.limit)
                    .unwrap()
                    .total_cmp(&b.slack(t, self.limit).unwrap())
            });
        }
        candidates.first().copied()
    }
}
#[derive(Clone, Default)]
struct Observation {
    installed: bool,
    cli: Option<PathBuf>,
    version: Option<String>,
    leader: Option<(u64, u64)>,
    configured: Option<bool>,
    conflict: bool,
    login: Option<String>,
    found: Option<String>,
    team: Option<String>,
    observed: u64,
    problem: Option<String>,
    lease_status: Option<String>,
}
#[derive(Clone)]
struct Engine {
    // Short-lived, in memory only. Discard on timeout or cancellation.
    review: Option<(String, u64, Login)>,
    root: PathBuf,
    home: PathBuf,
    platform: Platform,
    state: State,
    seen: Observation,
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Request {
    action: String,
    account: Option<String>,
    enabled: Option<bool>,
    confirm: Option<bool>,
    number: Option<usize>,
    ids: Option<Vec<String>>,
    expected: Option<String>,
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
        self.home.join(if self.state.selected == 0 {
            ".grok"
        } else {
            ".grok-authbaton"
        })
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
        let mut obs = Observation {
            installed: bin.is_some(),
            cli: bin.clone(),
            observed: now(),
            version: self.seen.version.clone(),
            ..Default::default()
        };
        if let Some(bin) = bin {
            if discover || obs.version.is_none() {
                obs.version = local::command(&bin, &dir)
                    .and_then(|mut c| c.arg("--version").output().map_err(|_| "无法获取版本"))
                    .ok()
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .and_then(|s| {
                        s.split_whitespace()
                            .find(|x| {
                                x.as_bytes().first().is_some_and(u8::is_ascii_digit) && x.len() < 32
                            })
                            .map(str::to_string)
                    });
            }
            if dir.exists() {
                obs.leader = local::observe(&bin, &dir)
            }
        }
        if dir.exists() {
            local::check_dir(&dir)?;
            let (_, cfg) = local::config(&dir)?;
            obs.configured = local::leader(&cfg);
            obs.conflict = local::managed(&cfg);
            if (discover || !self.state.rows.is_empty() || self.state.remote.enabled)
                && let Some(login) = local::read(&dir)?
            {
                obs.login = Some(login.fingerprint());
                obs.found = clean(&login.entry["email"]).or_else(|| Some("本机登录".into()));
                obs.team = clean(&login.entry["team_name"]);
                if login.native().is_err() {
                    obs.conflict = true;
                }
            }
        }
        self.seen = obs;
        if self.state.rows.is_empty() || self.state.cloud_group() {
            return Ok(());
        }
        let g = self.state.group().clone();
        let mut active = self
            .state
            .rows
            .iter()
            .find(|r| {
                r.native()
                    .is_ok_and(|(_, fp)| Some(fp) == self.seen.login.as_deref())
            })
            .map(|r| r.id.clone());
        if let Some(j) = &g.journal {
            if self.seen.login.as_ref() == Some(&j.fingerprint) {
                active = Some(j.target.clone())
            } else if self.seen.login != j.expected {
                return Err("上次换号结果不确定，请重新核对本机登录");
            }
            self.state.group_mut().journal = None;
            self.state.group_mut().pending = None;
        }
        // A native refresh is authoritative only after checking both disk and server.
        if active.is_none()
            && g.active.is_some()
            && self.seen.login.is_some()
            && !self.seen.conflict
        {
            let login = local::read(&dir)?.ok_or("登录已更改")?;
            if let Some(id) = &g.active
                && self.state.row(id)?.native()?.0 == &login.identity()?
            {
                let identity = local::verify(&login)?;
                if local::read(&dir)?.is_none_or(|x| x.fingerprint() != login.fingerprint()) {
                    return Err("登录更新中，请稍后再试");
                }
                self.remember(&login, identity)?;
                active = Some(id.clone());
            }
        }
        if active != g.active || g.journal.is_some() {
            let group = self.state.group_mut();
            group.active = active;
            group.pending = None;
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
            .position(|r| r.identity() == Some(&owner));
        let id = match prior {
            Some(i) => self.state.rows[i].id.clone(),
            None => platform::random_id()?,
        };
        let row = Row {
            id: id.clone(),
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
            quota: None,
            checked: 0,
            error: None,
            participate: prior.is_none_or(|i| self.state.rows[i].participate),
            samples: vec![],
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
    fn check(&mut self, id: &str) -> Result<()> {
        let row = self.state.row(id)?;
        let read = self
            .vault(row)
            .and_then(|v| local::quota(&v, row.native()?.0));
        let row = self.state.rows.iter_mut().find(|r| r.id == id).unwrap();
        let result = row.record_quota(read);
        self.save()?;
        result
    }
    fn check_relay(&mut self, id: &str, links: &remote::Links) -> Result<()> {
        if self.state.cloud_group() {
            self.check_cloud(id, links)
        } else {
            self.check(id)
        }
    }
    fn apply(&mut self, target: &str, allow_live: bool) -> Result<&'static str> {
        let expected = self.state.group().active.clone();
        let expected_leader = self.seen.leader;
        self.observe(true)?;
        if expected != self.state.group().active || expected_leader != self.seen.leader {
            return Err("窗口组或登录已改变，请重新确认");
        }
        if self.seen.conflict {
            return Err("目录由其他登录助手管理，请改用独立组");
        }
        let dir = self.dir();
        let g = self.state.group().clone();
        let row = self.state.row(target)?.clone();
        if g.pending.as_ref().is_some_and(|p| p.auto)
            && self.state.candidate(now()).is_none_or(|r| r.id != target)
        {
            return Err("接力条件已变化，请取消排队并重新查询");
        }
        if self
            .state
            .groups
            .iter()
            .enumerate()
            .any(|(i, g)| i != self.state.selected && g.active.as_deref() == Some(target))
        {
            return Err("另一个组正在使用此登录，不能复制其续期权限");
        }
        if let Some(source) = &g.active {
            if !self.state.row(source)?.same_boundary(&row) {
                return Err("团队不同，请使用独立组新建会话");
            }
        } else if self.seen.login.is_some() {
            return Err("请先加入当前登录，避免覆盖未保存的账号");
        }
        let next = self.vault(&row)?;
        next.native()?;
        let (owner, fingerprint) = row.native()?;
        if &local::verify(&next)? != owner {
            return Err("目标账号与登录不一致");
        }
        let live = self.seen.leader;
        if live.is_none() && dir.join("leader.sock").exists() {
            return Err("无法核对 Leader 状态，已暂停换号");
        }
        if live.is_some() && !allow_live {
            return Err("请先确认同组窗口都已空闲");
        }
        platform::private_dir(&dir)?;
        local::check_dir(&dir)?;
        let _primary = local::lock(&dir, "auth.json.lock")?;
        let _commit = local::lock(&dir, "auth.json.commit.lock")?;
        let p = dir.join("auth.json");
        let before = local::file(&p)?;
        let cur = local::read(&dir)?;
        if cur.as_ref().map(Login::fingerprint) != self.seen.login
            || cur.as_ref().is_some_and(|l| l.scope != next.scope)
        {
            return Err("登录已变更，请重新检查");
        }
        if let Some(l) = cur
            && let Some(source) = g.active
        {
            let original = self.state.row(&source)?;
            if &l.identity()? != original.native()?.0 {
                return Err("当前登录身份已变更");
            }
            self.platform.vault_write(&original.key(), &l.map())?;
        }
        if let Some(bin) = local::cli(&self.home)
            && local::observe(&bin, &dir) != live
        {
            return Err("窗口组已变化，请重新核对");
        }
        self.state.group_mut().journal = Some(Journal {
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
        let group = self.state.group_mut();
        group.active = Some(row.id);
        group.pending = None;
        group.journal = None;
        group.hold = now() + 36_000;
        self.save()?;
        Ok(if live.is_some() {
            "已核对登录文件，请在原窗口确认新账号"
        } else {
            "已切换登录，新终端启动时生效"
        })
    }

    fn run(
        &mut self,
        r: Request,
        cancel: &AtomicBool,
        code: &Mutex<Option<String>>,
        links: &remote::Links,
    ) -> Result<&'static str> {
        let dir = self.dir();
        if self.state.remote.transfer.is_some()
            && !matches!(
                r.action.as_str(),
                "resume-transfer" | "cloud-sync" | "abort-transfer" | "inspect"
            )
        {
            return Err("请先核对上次 Grok 交接");
        }
        match r.action.as_str() {
            "inspect" => {
                self.observe(true)?;
                Ok("已检查 Grok CLI 和本机登录")
            }
            "group" => {
                let g = r.number.filter(|i| *i < 2).ok_or("窗口组无效")?;
                if self.state.group().pending.is_some() {
                    return Err("请先取消当前组的等待换号");
                }
                self.state.selected = g;
                self.seen = Default::default();
                self.observe(true)?;
                Ok("已选择窗口组。其他组的登录没有改变")
            }
            "leader" | "restore" => {
                r.confirmed()?;
                platform::private_dir(&dir)?;
                let value = if r.action == "restore" {
                    None
                } else {
                    Some(r.enabled.ok_or("请选择启动方式")?)
                };
                let edit = local::set_leader(&dir, self.state.group().edit.as_ref(), value)?;
                self.state.group_mut().edit = edit;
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
                let owner = login.identity()?;
                if self
                    .state
                    .groups
                    .iter()
                    .filter_map(|g| g.active.as_deref())
                    .any(|id| {
                        self.state
                            .row(id)
                            .is_ok_and(|a| a.identity() == Some(&owner))
                    })
                {
                    return Err("该账号正在使用，请在原终端更新登录");
                }
                let login = login.clone();
                let id = self.remember(&login, owner)?;
                self.review = None;
                let _ = self.check(&id);
                Ok("已保存 Grok 登录，当前窗口保持原账号")
            }
            "adopt" | "browser" | "device" => {
                self.review = None;
                r.confirmed()?;
                let local = r.action == "adopt";
                let login = if local {
                    let l = local::read(&dir)?.ok_or("尚未登录 Grok")?;
                    if self.seen.login.as_ref() != Some(&l.fingerprint()) || self.seen.conflict {
                        return Err("登录或设置已变更，请先检查本机登录");
                    }
                    l
                } else {
                    let bin = local::cli(&self.home).ok_or("请先安装官方 Grok CLI")?;
                    let tmp = self.root.join(format!("login-{}", platform::random_id()?));
                    let res = local::run_login(&bin, &tmp, r.action == "device", cancel, code);
                    let _ = std::fs::remove_dir_all(&tmp);
                    res?
                };
                login.native()?;
                let owner = local::verify(&login)?;
                if let Some(id) = &r.account
                    && self.state.row(id)?.identity() != Some(&owner)
                {
                    return Err("不是原来的用户和团队，请另存为新账号");
                }
                if !local
                    && self
                        .state
                        .groups
                        .iter()
                        .filter_map(|g| g.active.as_deref())
                        .any(|id| {
                            self.state
                                .row(id)
                                .is_ok_and(|x| x.identity() == Some(&owner))
                        })
                {
                    return Err("这个账号正在使用，请在原终端更新登录后重新检查");
                }
                if cancel.load(Ordering::Acquire) {
                    return Err("已取消登录");
                }
                if local
                    && local::read(&dir)?.is_none_or(|l| login.fingerprint() != l.fingerprint())
                {
                    return Err("本机登录已更新，请再检查一次");
                }
                if !local {
                    self.review = Some((platform::random_id()?, now() + 300, login));
                    return Ok("请在 5 分钟内确认账号与团队");
                }
                let id = self.remember(&login, owner)?;
                self.state.group_mut().active = Some(id.clone());
                self.save()?;
                let _ = self.check(&id);
                Ok("已加入 Grok 账号")
            }
            "check" | "cloud-check" => {
                if self.state.cloud_group() || r.action == "cloud-check" {
                    self.directory(links)?;
                    self.check_cloud(r.id()?, links)?;
                } else {
                    self.check(r.id()?)?;
                }
                Ok("已重新查询额度，未切换登录")
            }
            "refresh" => {
                self.observe(true)?;
                let mut ok = true;
                if self.state.cloud_group() {
                    self.directory(links)?;
                }
                let ids: Vec<_> = self
                    .state
                    .relay_rows()
                    .iter()
                    .map(|r| r.id.clone())
                    .collect();
                for id in ids {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    ok &= self.check_relay(&id, links).is_ok()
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
                if self.state.groups.iter().any(|g| {
                    g.active.as_deref() == Some(&row.id)
                        || g.pending.as_ref().is_some_and(|p| p.target == row.id)
                        || g.journal.is_some()
                }) {
                    return Err("这个账号仍在使用或等待换号，请先换到其他账号");
                }
                self.platform.vault_delete(&row.key())?;
                self.state.rows.retain(|x| x.id != row.id);
                Ok("已从本机移除，保留官方登录和会话")
            }
            "queue" | "switch" => {
                r.confirmed()?;
                self.observe(true)?;
                let next = self.state.relay_row(r.id()?)?;
                let g = self.state.group();
                let active = self.state.active_id();
                if r.expected.as_deref() != active {
                    return Err("在用账号已改变，请重新确认");
                }
                if let Some(id) = active
                    && !self.state.relay_row(id)?.same_boundary(next)
                {
                    return Err("请切到独立组新建会话，不能跨团队沿用上下文");
                }
                if r.action == "queue" {
                    let pending = Pending {
                        target: next.id.clone(),
                        from: active.map(String::from),
                        at: now(),
                        instance: self.seen.leader.map(|l| l.0),
                        auto: false,
                    };
                    self.state.group_mut().pending = Some(pending);
                    Ok("已排队。等待整组空闲后确认")
                } else {
                    let live = self.seen.leader.is_some();
                    if live
                        && g.pending.as_ref().is_none_or(|p| {
                            p.target != next.id
                                || p.from.as_deref() != active
                                || p.instance != self.seen.leader.map(|l| l.0)
                        })
                    {
                        return Err("窗口组已更改，请重新安排换号");
                    }
                    let target = next.id.clone();
                    if self.state.cloud_group() {
                        self.apply_cloud(&target, links)
                    } else {
                        self.apply(&target, live)
                    }
                }
            }
            "cancel" => {
                self.state.group_mut().pending = None;
                Ok("已取消换号")
            }
            "participate" => {
                let enabled = r.enabled.ok_or("请选择是否参与")?;
                self.state
                    .relay_rows_mut()
                    .iter_mut()
                    .find(|x| Some(&x.id) == r.account.as_ref())
                    .ok_or("账号不存在")?
                    .participate = enabled;
                Ok("已更新接力队列")
            }
            "automatic" => {
                r.confirmed()?;
                let g = self.state.group_mut();
                g.automatic = r.enabled == Some(true);
                if !g.automatic && g.pending.as_ref().is_some_and(|p| p.auto) {
                    g.pending = None
                }
                Ok("已保存到线提醒与接力偏好。任务状态不明确时需手动确认")
            }
            "order" => {
                let order = r.ids.ok_or("缺少接力顺序")?;
                let rows = self.state.relay_rows_mut();
                if order.len() != rows.len() || !rows.iter().all(|a| order.contains(&a.id)) {
                    return Err("账号列表已变更");
                }
                rows.sort_by_key(|a| order.iter().position(|id| id == &a.id));
                self.state.group_mut().hold = now() + 36_000;
                Ok("队列已更新，自动排序暂停 10 小时")
            }
            "smart" => {
                let g = self.state.group_mut();
                g.smart = r.enabled == Some(true);
                g.hold = 0;
                Ok(if g.smart {
                    "已启用按富余时间排序"
                } else {
                    "已使用固定顺序"
                })
            }
            "limit" => {
                self.state.limit = r
                    .number
                    .filter(|&n| n <= 20)
                    .ok_or("见底线应在 0 到 20 之间")? as u8;
                Ok("已更新见底线")
            }
            "poll" => {
                self.observe(false)?;
                let t = now();
                let sync = self.sync_if_due(links);
                let active = self.state.active_id().map(str::to_owned);
                if self.state.cloud_group() && (!self.state.remote.linked(links) || sync.is_err()) {
                    return sync.map(|_| "云端账号不可用");
                }
                if let Some(row) = self
                    .state
                    .relay_rows()
                    .iter()
                    .filter(|r| r.participate || active.as_ref() == Some(&r.id))
                    .filter(|r| {
                        let near = active.as_ref() == Some(&r.id)
                            && r.quota
                                .as_ref()
                                .is_some_and(|q| q.remaining <= self.state.limit as f64 + 5.);
                        t.saturating_sub(r.checked)
                            >= if r.error.is_some() {
                                600
                            } else if near {
                                30
                            } else {
                                300
                            }
                    })
                    .min_by_key(|row| (active.as_ref() != Some(&row.id), row.checked))
                {
                    let _ = self.check_relay(&row.id.clone(), links);
                }
                let g = self.state.group();
                if g.automatic
                    && g.pending.is_none()
                    && let Some(next) = self.state.candidate(now())
                {
                    // The official leader currently has no atomic idle barrier. A
                    // candidate can be queued, never committed from a timer.
                    let p = Pending {
                        target: next.id.clone(),
                        from: active,
                        at: t,
                        auto: true,
                        instance: self.seen.leader.map(|l| l.0),
                    };
                    self.state.group_mut().pending = Some(p);
                    self.state.note(Ok("已到见底线，等待确认组内任务结束"));
                    self.save()?;
                }
                sync?;
                Ok("已检查")
            }
            _ => self.remote(&r, links),
        }
    }
    fn snapshot(
        &self,
        busy: bool,
        message: Option<&str>,
        code: Option<String>,
        links: &remote::Links,
    ) -> Value {
        let s = &self.state;
        let g = s.group();
        let obs = &self.seen;
        let linked = !s.cloud_group() || s.remote.linked(links);
        let active = s.active_id().filter(|id| linked && s.relay_row(id).is_ok());
        let pending = g
            .pending
            .as_ref()
            .filter(|p| linked && p.from.as_deref() == active && s.relay_row(&p.target).is_ok());
        let next = if linked && g.automatic && pending.is_none() {
            s.next_at_limit(now()).map(|r| &r.id)
        } else {
            None
        };
        let current = active.and_then(|id| s.relay_row(id).ok());
        let accounts = if linked { s.relay_rows() } else { &[] };
        let rows:Vec<_>=accounts.iter().map(|r|{
            let cloud=match &r.origin { Origin::Cloud {automatic,..}=>Some(*automatic), _=>None };
            // The optional dashboard must match the verified /user identity.
            // Keep raw user IDs, tokens and web session data out of the UI protocol.
            let dashboard = r.identity().map(|identity| json!({
                "subject": hash(identity.user.as_bytes()), "owner": identity.owner()
            }));
            json!({"id":r.id,"label":r.label,"team":r.team,"expires":r.expires,"quota":r.quota,"dashboard":dashboard,
                "error":r.error,"participate":r.participate, "cloud_renewal":cloud,
                "eligible":current.map_or(!s.cloud_group(),|a|r.same_boundary(a)) && (cloud.is_none()||r.error.is_none()),
                "slack":r.slack(now(),s.limit)})
        }).collect();
        let review=self.review.as_ref().map(|(nonce,_,l)|json!({"id":nonce,"label":clean(&l.entry["email"]).unwrap_or_else(||"Grok".into()),"team":clean(&l.entry["team_name"])}));
        json!({"installed":obs.installed,"cli":obs.cli,"review":review,
            "version":obs.version,"dir":self.dir().display().to_string(),"group":s.selected,"leader":obs.configured,
            "edited":g.edit.is_some(),"windows":obs.leader.map(|v|v.1),"managed":obs.conflict,"login":obs.found,"team":obs.team,
            "checked":if s.cloud_group(){current.map(|r|r.checked).unwrap_or(0)}else{obs.observed},"active":active,"pending":pending,"accounts":rows,"limit":s.limit,"automatic":g.automatic,
            "next":next,"smart":g.smart,"hold":g.hold,"records":s.records,"busy":busy,"message":message.or(obs.problem.as_deref()),"user_code":code,
            "remote":self.remote_snapshot(links)})
    }
}
type Work = JoinHandle<(Engine, Result<&'static str>, bool)>;
#[derive(Default)]
pub struct Runtime {
    engine: Option<Engine>,
    job: Option<Work>,
    pi_fetch: Option<pi::Fetch>,
    message: Option<String>,
    cancel: Arc<AtomicBool>,
    code: Arc<Mutex<Option<String>>>,
    links: remote::Links,
    next: u64,
    fault: bool,
}
impl Runtime {
    pub fn start(root: &Path, home: &Path, platform: Platform) -> Self {
        let root = root.join("grok");
        let read = platform::read_json(&root.join("state.json")).and_then(|v| match v {
            Some(v) => serde_json::from_value::<State>(v)
                .ok()
                .filter(|x| x.version == 1 && x.selected < 2)
                .ok_or("Grok 账号数据无效，已停止变更"),
            None => Ok(State::default()),
        });
        let installed = local::cli(home).is_some();
        let fault = read.is_err();
        let message = read.as_ref().err().map(|e| e.to_string());
        let mut engine = Engine {
            review: None,
            root,
            home: home.into(),
            state: read.unwrap_or_default(),
            platform,
            seen: Observation {
                installed,
                cli: local::cli(home),
                ..Default::default()
            },
        };
        engine.state.remote.reconcile();
        Self {
            engine: Some(engine),
            fault,
            message,
            ..Default::default()
        }
    }
    pub fn snapshot(&self) -> Value {
        self.engine.as_ref().map_or(Value::Null, |e| {
            e.snapshot(
                self.job.is_some(),
                self.message.as_deref(),
                self.code.lock().ok().and_then(|v| v.clone()),
                &self.links,
            )
        })
    }
    pub fn command(
        &mut self,
        r: Request,
        cloud: &crate::cloud::Config,
        ext: &crate::external::Config,
    ) -> Result<()> {
        if self.fault {
            return Err("存储异常，已暂停 Grok 变更");
        }
        if r.action == "usage" {
            let root = &self.engine.as_ref().ok_or("Grok 服务未启动")?.root;
            platform::private_dir(root)?;
            return platform::write_json(&root.join("usage.json"), &json!({"enabled":true}));
        }
        if r.action == "stop" {
            self.cancel.store(true, Ordering::Release);
            return Ok(());
        }
        if self.job.is_some() {
            return Err("Grok 正在处理上一项操作");
        }
        self.links = remote::Links::new(cloud, ext);
        self.spawn(r)
    }
    fn spawn(&mut self, r: Request) -> Result<()> {
        let mut e = self.engine.clone().ok_or("Grok 服务未启动")?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let code = self.code.clone();
        let links = self.links.clone();
        let background = r.action == "poll";
        // Queue preferences already have a visible state. Keep their history
        // without pinning a second status line above the active account.
        let quiet = background
            || matches!(
                r.action.as_str(),
                "smart" | "order" | "automatic" | "limit" | "participate"
            );
        if !background {
            self.message = None;
        }
        self.job = Some(std::thread::spawn(move || {
            let before = e.state.active_id().map(str::to_owned);
            let before_label = before
                .as_deref()
                .and_then(|id| e.state.relay_row(id).ok())
                .map(|row| row.label.clone());
            let result = e.run(r, &cancel, &code, &links);
            if e.has_binding() {
                e.seen.lease_status = e.lease_status(&links);
            }
            if let Ok(mut value) = code.lock() {
                *value = None;
            }
            if !background {
                let message = if let Ok(msg) = result
                    && before.as_deref() != e.state.active_id()
                {
                    format!(
                        "{} → {} · {msg}",
                        before_label.as_deref().unwrap_or("—"),
                        e.state
                            .active_id()
                            .and_then(|id| e.state.relay_row(id).ok())
                            .map_or("—", |r| r.label.as_str())
                    )
                } else {
                    result.unwrap_or_else(|e| e).into()
                };
                e.state.note(result.map(|_| message.as_str()));
                if e.save().is_err() {
                    return (e, Err("Grok 状态保存失败，已暂停变更"), false);
                }
            }
            (e, result, quiet)
        }));
        Ok(())
    }
    pub fn tick(&mut self, cloud: &crate::cloud::Config, ext: &crate::external::Config) {
        if !self.links.matches_cloud(cloud) {
            self.links = remote::Links::new(cloud, ext);
        }
        if self.pi_fetch.as_ref().is_some_and(pi::Fetch::expired) {
            self.pi_fetch = None;
        }
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            match self.job.take().unwrap().join() {
                Ok((engine, result, quiet)) => {
                    self.engine = Some(engine);
                    self.next = now() + 15;
                    if !quiet || result.is_err() {
                        self.message = Some(result.unwrap_or_else(|e| e).into());
                    }
                    if result == Err("Grok 状态保存失败，已暂停变更") {
                        self.fault = true;
                    }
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
        if self.fault || self.job.is_some() || now() < self.next {
            return;
        }
        self.next = now() + 15;
        self.links = remote::Links::new(cloud, ext);
        if self
            .engine
            .as_ref()
            .is_some_and(|e| !e.state.rows.is_empty() || e.state.remote.enabled || e.has_binding())
        {
            let _ = self.spawn(Request {
                action: "poll".into(),
                ..Default::default()
            });
        }
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release)
    }
}

pub use remote::provider;
