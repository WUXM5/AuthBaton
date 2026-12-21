//! Separate, opt-in Grok directory. Never let a row enter the generic Claude
//! code path. An unupgraded Worker and ordinary pi devices have no capabilities.
use super::*;
mod quota;
use crate::{cloud, external};
use std::{collections::BTreeSet, fs, os::unix::fs::PermissionsExt};
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub(super) struct State {
    pub enabled: bool,
    endpoint: String,
    custody: bool,
    checked: u64,
    rows: Vec<Summary>,
    pub(super) deck: Vec<Row>,
    allowed: BTreeSet<String>,
    joined: BTreeSet<String>,
    selection: Option<Binding>,
    pub(super) transfer: Option<Move>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Summary {
    id: String,
    label: String,
    owner: String,
    state: String,
    creator: bool,
    granted: bool,
    requested: bool,
    automatic: bool,
    version: u64,
    expires: Option<u64>,
    last_used: Option<u64>,
    #[serde(default)]
    devices: Vec<Device>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Device {
    id: String,
    label: String,
    pending: bool,
    permitted: bool,
    last: Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    id: String,
    owner: String,
    external: bool,
    version: u64,
    endpoint: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Move {
    op: String,
    cloud: String,
    local: String,
    export: bool,
    // Only a confirmed transfer may detach the native entry of a single-account Mac.
    #[serde(default)]
    native_group: Option<usize>,
}
#[derive(Default, Clone)]
pub(super) struct Links {
    cfg: Option<cloud::Config>,
    sources: Vec<external::Source>,
}
impl Links {
    pub(super) fn new(cfg: &cloud::Config, ext: &external::Config) -> Self {
        let mut cloud = cfg.paired.then(|| cfg.clone());
        if let Some(c) = &mut cloud {
            c.accounts.clear();
            c.bindings.clear();
        }
        Self {
            cfg: cloud,
            sources: ext
                .sources
                .iter()
                .map(|s| {
                    let mut x = s.clone();
                    x.directory.retain(|e| e["provider"] == "xai");
                    x
                })
                .collect(),
        }
    }
    pub(super) fn api(&self, p: &Platform, op: &str, v: Value) -> Result<Value> {
        let cfg = self.cfg.as_ref().ok_or("请先在个人云端配对")?;
        cloud::api(p, cfg, op, v)
    }
    fn entry(&self, id: &str) -> Result<(&external::Source, &Value)> {
        for s in &self.sources {
            if let Some(e) = s
                .directory
                .iter()
                .find(|e| external::key(&s.id, e["account_ref"].as_str().unwrap_or_default()) == id)
            {
                return Ok((s, e));
            }
        }
        Err("来源已断开或账号已撤销")
    }
}
fn source_owner(e: &Value) -> Result<String> {
    let u = clean(&e["identity"]["user_id"]).ok_or("来源未提供用户身份")?;
    let t = clean(&e["identity"]["team_id"]).unwrap_or_default();
    Ok(hash(format!("{u}\0{t}").as_bytes()))
}
impl State {
    pub(super) fn pi_targets(&self, cfg: &cloud::Config, selected: usize) -> Vec<pi::Target> {
        if !cfg.paired || !self.enabled || !self.custody || self.endpoint != cfg.endpoint {
            return vec![];
        }
        self.rows
            .iter()
            .filter(|r| r.granted && r.state == "ready")
            .map(|r| pi::Target {
                label: r.label.clone(),
                owner: r.owner.clone(),
                automatic: r.automatic,
                current: selected == 1
                    && self.selection.as_ref().is_some_and(|b| {
                        !b.external
                            && b.id == r.id
                            && b.owner == r.owner
                            && b.endpoint == cfg.endpoint
                    }),
                source: pi::Source::Cloud(r.id.clone(), r.version),
            })
            .collect()
    }
}

impl Engine {
    pub(super) fn has_binding(&self) -> bool {
        self.state.remote.selection.is_some()
    }
    pub(super) fn lease_status(&self, l: &Links) -> Option<String> {
        let selection = self.state.remote.selection.as_ref()?;
        let accessible = if selection.external {
            l.entry(&selection.id).is_ok_and(|(s, e)| {
                !s.unpaired
                    && s.state == "connected"
                    && e["grok_use"] == true
                    && e["status"] == "ready"
                    && source_owner(e).ok().as_ref() == Some(&selection.owner)
            })
        } else {
            l.cfg
                .as_ref()
                .is_some_and(|c| c.endpoint == selection.endpoint)
                && self.state.remote.rows.iter().any(|r| {
                    r.id == selection.id
                        && r.owner == selection.owner
                        && r.granted
                        && r.state == "ready"
                })
        };
        if !accessible {
            return Some(
                "来源未授权或已断开，不能再领取登录。已发出的授权在到期前可能仍有效。".into(),
            );
        }
        let stamp = platform::read_json(&self.root.join("grok-lease.json"))
            .ok()
            .flatten()?;
        if stamp["id"] != selection.id || stamp["owner"] != selection.owner {
            return None;
        }
        if stamp["expires"].as_u64().is_none_or(|t| t <= now()) {
            return Some("登录已到期，等待官方 CLI 重新领取".into());
        }
        let login = local::read(&self.home.join(".grok-authbaton"))
            .ok()
            .flatten()?;
        (login.entry["auth_mode"] == "external" && stamp["fingerprint"] == login.fingerprint())
            .then(|| "已核对独立组登录，临期时由 CLI 向来源续领".into())
    }
    pub(super) fn remote_snapshot(&self, l: &Links) -> Value {
        let r = &self.state.remote;
        let linked = l.cfg.as_ref().is_some_and(|c| c.endpoint == r.endpoint);
        let mut external = vec![];
        for source in &l.sources {
            for e in &source.directory {
                let id = external::key(&source.id, e["account_ref"].as_str().unwrap_or_default());
                let w = &e["quota"]["windows"][0];
                external.push(json!({"id":id,"label":clean(&e["label"]).unwrap_or_else(||"Grok".into()),"source":source.label,"source_id":source.id,
                    "granted":e["grok_use"]==true&&e["status"]=="ready"&&source.state=="connected"&&!source.unpaired,
                    "allowed":r.allowed.contains(&id),"joined":r.joined.contains(&id),"checked":e["quota"]["observed_at"],
                    "remaining":w["remaining_percent"],"reset":w["resets_at"]}));
            }
        }
        json!({"paired":l.cfg.is_some(),"enabled":linked&&r.enabled,"custody":linked&&r.custody,
            "rows":if linked{r.visible_rows()}else{vec![]},"checked":r.checked,"external":external,"sources":l.sources.len(),
            "binding":r.selection.as_ref().map(|b|&b.id),"lease_status":self.seen.lease_status,"transfer":r.transfer.is_some()})
    }
    pub(super) fn directory(&mut self, l: &Links) -> Result<()> {
        let cfg = l.cfg.as_ref().ok_or("请先配对个人云端")?;
        let value = l
            .api(&self.platform, "grok.directory", json!({}))
            .map_err(|_| "个人云端暂不可用，请检查连接或升级认证中心")?;
        if value["protocol"] != 1 {
            return Err("个人云端需要升级才能同步 Grok");
        }
        let entries: Vec<Summary> = serde_json::from_value(value["accounts"].clone())
            .map_err(|_| "云端 Grok 目录不完整")?;
        let mut ids = BTreeSet::new();
        let mut owners = BTreeSet::new();
        if entries.len() > 100
            || entries.iter().any(|e| {
                !ids.insert(&e.id)
                    || !owners.insert(&e.owner)
                    || e.version == 0
                    || e.owner.len() != 64
                    || !e.owner.bytes().all(|b| b.is_ascii_hexdigit())
                    || e.label.len() > 320
                    || e.id.is_empty()
                    || e.id.len() > 60
                    || !e.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err("云端 Grok 目录无效");
        }
        let r = &mut self.state.remote;
        if r.transfer.is_some() && r.endpoint != cfg.endpoint {
            return Err("请先在原认证中心完成交接");
        }
        if r.endpoint != cfg.endpoint {
            r.deck.clear();
        } else if entries.iter().any(|entry| {
            r.rows.iter().any(|old| {
                old.id == entry.id && (old.owner != entry.owner || old.version > entry.version)
            })
        }) {
            return Err("云端 Grok 目录的身份或版本不符");
        }
        r.rows = entries;
        r.custody = value["custody"] == true;
        r.endpoint = cfg.endpoint.clone();
        r.enabled = true;
        r.checked = now();
        r.reconcile();
        self.prune_cloud_pending();
        self.save()
    }
    pub(super) fn sync_if_due(&mut self, l: &Links) -> Result<()> {
        let r = &self.state.remote;
        if r.enabled
            && l.cfg.is_some()
            && now().saturating_sub(r.checked) >= 300
            && l.cfg.as_ref().is_some_and(|c| c.endpoint == r.endpoint)
        {
            self.directory(l)?;
        }
        Ok(())
    }
    pub(super) fn remote(&mut self, r: &Request, l: &Links) -> Result<&'static str> {
        let st = &self.state.remote;
        if r.action == "cloud-sync" {
            self.directory(l)?;
            return Ok("已同步 Grok 目录");
        }
        r.confirmed()?;
        match r.action.as_str() {
            "unbind" => {
                self.unbind()?;
                return Ok("已停止提供新登录，已发出的授权在到期前可能仍可用");
            }
            "external-allow" | "external-join" | "external-use" => {
                let id = r.id()?;
                if r.enabled == Some(false) {
                    if st.selection.as_ref().is_some_and(|b| b.id == id) {
                        self.unbind()?;
                    }
                    let st = &mut self.state.remote;
                    st.joined.remove(id);
                    st.allowed.remove(id);
                    return Ok("外部账号已改为只看");
                }
                let (s, e) = l.entry(id)?;
                if e["grok_use"] != true
                    || e["status"] != "ready"
                    || s.state != "connected"
                    || s.unpaired
                {
                    return Err("来源尚未允许这个设备使用 Grok");
                }
                let owner = source_owner(e)?;
                if r.action == "external-allow" {
                    self.state.remote.allowed.insert(id.into());
                    return Ok("已允许本机使用，尚未领取登录");
                }
                if !st.allowed.contains(id) {
                    return Err("请先允许本机使用");
                }
                if r.action == "external-join" {
                    if self.state.rows.iter().any(|x| {
                        x.identity().is_some_and(|owner| {
                            Some(owner.user.as_str()) == e["identity"]["user_id"].as_str()
                                && owner.team.as_deref() == e["identity"]["team_id"].as_str()
                        })
                    }) {
                        return Err("这份额度已由自有账号使用");
                    }
                    self.state.remote.joined.insert(id.into());
                    return Ok("已加入需要手动确认的外部接力");
                }
                self.bind(Binding {
                    id: id.into(),
                    owner,
                    external: true,
                    version: e["credential_version"].as_u64().ok_or("缺少授权版本")?,
                    endpoint: s.site_url.clone(),
                })?;
                return Ok("已为独立目录配置外部登录，下次启动后核对");
            }
            _ => {}
        }
        if !st.enabled || l.cfg.as_ref().is_none_or(|c| c.endpoint != st.endpoint) {
            return Err("请先同步个人云端 Grok 目录");
        }
        if r.action == "publish" {
            let row = self.state.row(r.id()?)?;
            let label = format!(
                "{}*** · {}",
                row.label.chars().next().unwrap_or('G'),
                row.team
            );
            l.api(
                &self.platform,
                "grok.publish",
                json!({"label":label,"owner":row.native()?.0.owner()}),
            )?;
        } else if r.action == "abort-transfer" {
            let m = st.transfer.clone().ok_or("没有待核对的交接")?;
            let body = json!({"id":m.cloud,"operation":m.op});
            let status = l.api(&self.platform, "grok.status", body.clone())?;
            if status["last"]["id"] == m.op
                && status["last"]["result"]
                    .as_str()
                    .is_some_and(|s| s.ends_with(".commit"))
            {
                return Err("交接已提交，请继续核对");
            }
            if status["operation"] == m.op {
                l.api(
                    &self.platform,
                    if m.export {
                        "grok.export.abort"
                    } else {
                        "grok.import.abort"
                    },
                    body,
                )?;
            }
            if !m.export && m.native_group.is_some() {
                if !matches!(
                    status["state"].as_str(),
                    Some("directory" | "importing" | "uncertain")
                ) {
                    return Err("云端已接手续期，请先核对交接");
                }
                let login = self.vault(self.state.row(&m.local)?)?;
                self.restore_native(m.native_group, &login, &m.local)?;
            }
            if m.export {
                self.platform
                    .vault_delete(&format!("grok-return-{}", m.op))?;
            }
            self.state.remote.transfer = None;
            self.save()?;
        } else if r.action == "resume-transfer" {
            self.transfer(l)?;
        } else {
            let id = r.id()?;
            let a = st
                .rows
                .iter()
                .find(|x| x.id == id)
                .ok_or("云端账号已变更")?;
            match r.action.as_str() {
                "request" | "grant" | "revoke" | "automatic-cloud" | "cloud-remove" => {
                    let op = match r.action.as_str() {
                        "request" => "grok.request",
                        "grant" => "grok.grant",
                        "revoke" => "grok.revoke",
                        "automatic-cloud" => "grok.automatic",
                        _ => "grok.remove",
                    };
                    l.api(
                        &self.platform,
                        op,
                        json!({"id":id,"device":r.expected,"enabled":r.enabled}),
                    )?;
                }
                "cloud-use" => {
                    if !st.custody || !a.granted || a.state != "ready" {
                        return Err("当前仅同步目录，请在本机登录");
                    }
                    self.bind(Binding {
                        id: id.into(),
                        owner: a.owner.clone(),
                        version: a.version,
                        external: false,
                        endpoint: st.endpoint.clone(),
                    })?;
                    self.state.selected = 1;
                    self.seen = Observation::default();
                    self.state.group_mut().pending = None;
                    self.state.group_mut().active = None;
                    let _ = self.check_cloud(id, l);
                    return Ok("已绑定云端账号，可在独立组使用");
                }
                "to-cloud" | "from-cloud" => {
                    if !st.custody || !a.creator || st.transfer.is_some() {
                        return Err("未开放托管，或有交接待核对");
                    }
                    let export = r.action == "from-cloud";
                    let mut native_group = None;
                    let local = if export {
                        if st.selection.as_ref().is_some_and(|b| b.id == id) {
                            return Err("请先解除独立组登录助手，再转回本机");
                        }
                        a.owner[..32].into()
                    } else {
                        let local = self
                            .state
                            .rows
                            .iter()
                            .find(|x| x.identity().is_some_and(|o| o.owner() == a.owner))
                            .ok_or("请先在本机添加对应账号")?;
                        if self
                            .state
                            .groups
                            .iter()
                            .any(|g| g.journal.is_some() || g.pending.is_some())
                        {
                            return Err("请先核对或取消排队中的换号");
                        }
                        native_group = self.native_source(local)?;
                        if native_group.is_some() && r.enabled != Some(true) {
                            return Err("请先确认将本机登录交给个人云端");
                        }
                        local.id.clone()
                    };
                    self.state.remote.transfer = Some(Move {
                        op: platform::random_id()?,
                        cloud: id.into(),
                        local,
                        export,
                        native_group,
                    });
                    self.save()?;
                    self.transfer(l)?;
                }
                _ => return Err("不支持的 Grok 操作"),
            }
        }
        self.directory(l)?;
        Ok("已更新 Grok 云端状态")
    }
    fn transfer(&mut self, l: &Links) -> Result<()> {
        let m = self
            .state
            .remote
            .transfer
            .clone()
            .ok_or("没有未完成的交接")?;
        let body = json!({"id":m.cloud,"operation":m.op});
        let call = |op: &str| l.api(&self.platform, op, body.clone());
        let status = call("grok.status")?;
        let committed = status["last"]["id"] == m.op
            && status["last"]["result"]
                == if m.export {
                    "grok.export.commit"
                } else {
                    "grok.import.commit"
                };
        let key = format!("grok-meta-{}", m.cloud);
        if m.export {
            let stage = format!("grok-return-{}", m.op);
            if !committed {
                let result = call("grok.export.begin")?;
                let mut metadata = self.platform.vault_read(&key)?;
                let grant = &result["grant"];
                metadata["entry"]["key"] = grant["access"].clone();
                metadata["entry"]["refresh_token"] = grant["renewal"].clone();
                let expires = grant["expires"].as_u64().ok_or("交接缺少期限")?;
                if date(&metadata["entry"]["expires_at"]) != Some(expires) {
                    metadata["entry"]["expires_at"] = json!(
                        chrono::DateTime::from_timestamp(
                            i64::try_from(expires).map_err(|_| "交接期限无效")?,
                            0
                        )
                        .ok_or("交接期限无效")?
                        .to_rfc3339()
                    );
                }
                let login = local::parse(
                    &json!({(metadata["scope"].as_str().ok_or("缺少登录范围")?):metadata["entry"]}),
                )?
                .ok_or("转回的登录无效")?;
                if local::verify(&login)?.owner() != status["owner"] {
                    return Err("转回的身份不符");
                }
                self.platform.vault_write(&stage, &login.map())?;
                call("grok.export.commit")?;
            }
            let login = local::parse(&self.platform.vault_read(&stage)?)?.ok_or("缺少暂存登录")?;
            let group = self.platform.vault_read(&key)?["native_group"]
                .as_u64()
                .map(|n| n as usize);
            let local_id = self.remember(&login, login.identity()?)?;
            self.restore_native(group, &login, &local_id)?;
            self.state.remote.transfer = None;
            self.save()?;
            self.platform.vault_delete(&stage)?;
        } else {
            let row = self.state.row(&m.local)?.clone();
            if !committed {
                if status["state"] == "directory" || status["state"] == "uncertain" {
                    let login = self.vault(&row)?;
                    if local::verify(&login)?.owner() != status["owner"] {
                        return Err("交接账号不匹配");
                    }
                    let mut meta = login.entry.clone();
                    let access = meta["key"].take();
                    let renewal = meta["refresh_token"].take();
                    if !renewal.is_string() || row.expires.is_none() {
                        return Err("此登录不支持转交续期");
                    }
                    self.platform.vault_write(
                        &key,
                        &json!({"scope":login.scope,"entry":meta,"native_group":m.native_group}),
                    )?;
                    l.api(&self.platform,"grok.import",json!({"id":m.cloud,"operation":m.op,"grant":{"access":access,"renewal":renewal,"owner":row.native()?.0.owner(),"expires":row.expires}}))?;
                } else if status["state"] != "importing" || status["operation"] != m.op {
                    return Err("云端交接状态已改变");
                }
                // Staging alone cannot issue leases. Remove the last native
                // refresh authority under both CLI locks before the commit.
                let _locks = self.detach_native(&row, m.native_group)?;
                call("grok.import.commit")?;
            }
            self.platform.vault_delete(&row.key())?;
            for group in &mut self.state.groups {
                if group.active.as_ref() == Some(&m.local) {
                    group.active = None;
                }
            }
            self.state.rows.retain(|r| r.id != m.local);
            self.state.remote.transfer = None;
            self.save()?;
        }
        Ok(())
    }
    fn native_dir(&self, group: usize) -> Result<PathBuf> {
        Ok(self.home.join(match group {
            0 => ".grok",
            1 => ".grok-authbaton",
            _ => return Err("无效的 Grok 窗口组"),
        }))
    }

    fn idle(dir: &Path) -> Result<()> {
        #[cfg(not(test))]
        if platform::matching_pids(|p| p.ends_with(b"/grok")).is_none_or(|v| !v.is_empty()) {
            return Err("请先退出 Grok CLI，再交接续期");
        }
        if dir.join("leader.sock").exists() || local::managed(&local::config(dir)?.1) {
            return Err("窗口组仍在运行或使用其他登录助手");
        }
        Ok(())
    }

    fn native_source(&self, row: &Row) -> Result<Option<usize>> {
        let mut source = None;
        for group in 0..2 {
            let dir = self.native_dir(group)?;
            if !dir.exists() {
                continue;
            }
            local::check_dir(&dir)?;
            if let Some(login) = local::read(&dir)? {
                if login.native().is_err() || &login.identity()? != row.native()?.0 {
                    continue;
                }
                if login.fingerprint() != row.native()?.1 || source.is_some() {
                    return Err("本机登录已变化或另一组也在用，请先核对");
                }
                Self::idle(&dir)?;
                source = Some(group);
            }
        }
        Ok(source)
    }

    fn detach_native(&self, row: &Row, source: Option<usize>) -> Result<Vec<local::LoginLock>> {
        let mut locks = Vec::new();
        for group in 0..2 {
            let dir = self.native_dir(group)?;
            if !dir.exists() {
                continue;
            }
            local::check_dir(&dir)?;
            locks.push(local::lock(&dir, "auth.json.lock")?);
            locks.push(local::lock(&dir, "auth.json.commit.lock")?);
        }
        let current = self.native_source(row)?;
        if let Some(group) = source {
            let dir = self.native_dir(group)?;
            Self::idle(&dir)?;
            let file = dir.join("auth.json");
            let raw = local::file(&file)?;
            if current == Some(group) {
                let login = self.vault(row)?;
                if local::read(&dir)?.is_none_or(|l| l.map() != login.map()) {
                    return Err("本机刚更新了登录，请中止并重新交接");
                }
                local::replace(&file, raw.as_deref(), b"{}\n", true)?;
            } else if current.is_some() || raw.as_deref() != Some(b"{}\n") {
                return Err("窗口组已更改，请中止并核对");
            }
        } else if current.is_some() {
            return Err("本机开始使用此账号，请中止交接");
        }
        Ok(locks)
    }

    fn restore_native(&mut self, source: Option<usize>, login: &Login, id: &str) -> Result<()> {
        let Some(group) = source else { return Ok(()) };
        let dir = self.native_dir(group)?;
        let file = dir.join("auth.json");
        // Another login chosen since import always wins. Keep the returned
        // account in the Vault without overwriting that selection.
        if !dir.exists() || local::file(&file)?.as_deref() != Some(b"{}\n") {
            return Ok(());
        }
        local::check_dir(&dir)?;
        let _first = local::lock(&dir, "auth.json.lock")?;
        let _second = local::lock(&dir, "auth.json.commit.lock")?;
        Self::idle(&dir)?;
        let raw = serde_json::to_vec(&login.map()).map_err(|_| "无法恢复本机登录")?;
        local::replace(&file, Some(b"{}\n"), &raw, true)?;
        self.state.groups[group].active = Some(id.to_owned());
        Ok(())
    }

    fn bind(&mut self, b: Binding) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = self.home.join(".grok-authbaton");
        platform::private_dir(&dir)?;
        local::check_dir(&dir)?;
        if self.state.remote.selection.is_some()
            || local::read(&dir)?.is_some()
            || dir.join("leader.sock").exists()
        {
            return Err("请先退出独立组并解除原登录");
        }
        let (raw, mut doc) = local::config(&dir)?;
        if local::managed(&doc) {
            return Err("独立目录已有其他登录设置");
        }
        let _lock = local::lock(&dir, ".authbaton-config.lock")?;
        if doc.get("auth").is_some_and(|v| !v.is_table_like()) {
            return Err("已有其他认证配置，保留原设置");
        }
        let dest = self.root.join("grok-provider");
        let temp = self
            .root
            .join(format!("provider-{}", platform::random_id()?));
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o700)
            .open(&temp)
            .map_err(|_| "无法准备登录助手")?;
        let mut bin = fs::File::open(std::env::current_exe().map_err(|_| "找不到账号服务")?)
            .map_err(|_| "找不到账号服务")?;
        std::io::copy(&mut bin, &mut f).map_err(|_| "无法写入登录助手")?;
        drop(f);
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o700))
            .map_err(|_| "登录助手权限错误")?;
        fs::rename(temp, &dest).map_err(|_| "无法安装登录助手")?;
        if !doc.contains_key("auth") {
            doc["auth"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        doc["auth"]
            .as_table_like_mut()
            .ok_or("已有其他认证设置")?
            .insert(
                "auth_provider_command",
                toml_edit::value(helper_cmd(&dest)?),
            );
        self.state.remote.selection = Some(b);
        self.save()?;
        let result = local::replace(
            &dir.join("config.toml"),
            raw.as_deref(),
            doc.to_string().as_bytes(),
            false,
        );
        if result.is_err() {
            self.state.remote.selection = None;
            self.save()?
        }
        result
    }
    fn owns_helper(&self, doc: &toml_edit::DocumentMut) -> Result<bool> {
        let cmd = helper_cmd(&self.root.join("grok-provider"))?;
        Ok(doc
            .get("auth")
            .and_then(|x| x.get("auth_provider_command"))
            .and_then(|x| x.as_str())
            == Some(cmd.as_str()))
    }

    // Only discard the short bearer that our helper issued for this binding.
    // While unbinding, leave a subsequent independent login untouched.
    fn clear_leased_cache(&self, dir: &Path, binding: &Binding, switching: bool) -> Result<()> {
        let path = dir.join("auth.json");
        let cached = local::file(&path)?;
        let Some(login) = local::read(dir)? else {
            return Ok(());
        };
        if let Some(stamp) = platform::read_json(&self.root.join("grok-lease.json"))?
            && stamp["id"] == binding.id
            && stamp["owner"] == binding.owner
            && login.entry["auth_mode"] == "external"
            && !login.entry["refresh_token"].is_string()
            && stamp["fingerprint"] == login.fingerprint()
        {
            local::replace(&path, cached.as_deref(), b"{}\n", true)?;
        } else if switching {
            return Err("独立组登录已变化，请先核对");
        }
        Ok(())
    }

    fn unbind(&mut self) -> Result<()> {
        self.state.groups[1].pending = None;
        let dir = self.home.join(".grok-authbaton");
        if !dir.exists() {
            self.state.remote.selection = None;
            self.seen.lease_status = None;
            return self.save();
        }
        local::check_dir(&dir)?;
        let _lock = local::lock(&dir, ".authbaton-config.lock")?;
        let _primary = local::lock(&dir, "auth.json.lock")?;
        let _commit = local::lock(&dir, "auth.json.commit.lock")?;
        let (raw, mut doc) = local::config(&dir)?;
        if self.owns_helper(&doc)? {
            if let Some(binding) = &self.state.remote.selection {
                self.clear_leased_cache(&dir, binding, false)?;
            }
            if let Some(t) = doc["auth"].as_table_like_mut() {
                t.remove("auth_provider_command");
            }
            local::replace(
                &dir.join("config.toml"),
                raw.as_deref(),
                doc.to_string().as_bytes(),
                false,
            )?;
        }
        self.state.remote.selection = None;
        self.seen.lease_status = None;
        self.save()
    }
}
fn helper_cmd(path: &Path) -> Result<String> {
    let p = path
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or("登录助手路径无效")?;
    Ok(format!("exec '{}' grok-provider", p.replace('\'', "'\\''")))
}
fn binding(root: &Path) -> Result<Binding> {
    let v = platform::read_json(&root.join("state.json"))?.ok_or("登录绑定已移除")?;
    let s: super::State = serde_json::from_value(v).map_err(|_| "绑定无效")?;
    let b = s.remote.selection.ok_or("尚未授权")?;
    if b.external && !s.remote.allowed.contains(&b.id) {
        return Err("使用权限已关闭");
    }
    Ok(b)
}
fn grant_access<'a>(grant: &'a Value, b: &Binding) -> Result<&'a str> {
    let bad = "Grok 授权的身份、期限或版本不符";
    // External sources already resolve their own account references.
    if (!b.external && (grant["id"] != b.id || grant["owner"] != b.owner))
        || grant["version"].as_u64().unwrap_or_default() < b.version
        || grant["expires"].as_u64().unwrap_or_default() <= now() + 60
        || grant.get("renewal").is_some()
        || grant.get("refresh_token").is_some()
    {
        return Err(bad);
    }
    grant["access"]
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_graphic()))
        .ok_or(bad)
}

pub fn provider() -> Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let bad = "仅支持已配置的官方 Grok 登录助手";
    let exe = std::env::current_exe().map_err(|_| bad)?;
    let root = exe.parent().ok_or(bad)?;
    if exe.file_name().and_then(|s| s.to_str()) != Some("grok-provider")
        || !fs::metadata("/dev/fd/1").is_ok_and(|m| m.file_type().is_fifo())
    {
        return Err(bad);
    }
    let mut buf = [0u8; 4096];
    let n =
        unsafe { libc::proc_pidpath(libc::getppid(), buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return Err(bad);
    }
    let name = std::str::from_utf8(&buf[..n as usize]).map_err(|_| bad)?;
    local::verified(Path::new(name.trim_end_matches('\0')))?;
    let parent = root.parent().ok_or(bad)?;
    let p = Platform {
        helper: parent.join("credential-store-v1"),
        recovery_wait: None,
        #[cfg(test)]
        fixture_keychain: false,
    };
    let b = binding(root)?;
    let dir = std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .ok_or(bad)?;
    let isolated = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or(bad)?
        .join(".grok-authbaton");
    if dir != isolated
        || std::env::var_os("GROK_AUTH_PATH").is_some_and(|v| v != dir.join("auth.json"))
    {
        return Err(bad);
    }
    local::check_dir(&dir)?;
    let (_, doc) = local::config(&dir)?;
    if doc
        .get("auth")
        .and_then(|v| v.get("auth_provider_command"))
        .and_then(|v| v.as_str())
        != Some(helper_cmd(&exe)?.as_str())
    {
        return Err(bad);
    }
    let stamp = root.join("grok-lease.json");
    let previous =
        platform::read_json(&stamp)?.filter(|v| v["id"] == b.id && v["owner"] == b.owner);
    let refused =
        std::env::var_os("GROK_AUTH_EXPIRED").as_deref() == Some(std::ffi::OsStr::new("1"));
    let rejected = previous
        .as_ref()
        .filter(|v| refused && v["expires"].as_u64().is_some_and(|t| t > now() + 300))
        .and_then(|v| v["version"].as_u64());
    let grant = if b.external {
        let ext = external::Runtime::open(parent)?;
        let links = Links::new(&cloud::Config::default(), &ext.config);
        let (s, e) = links.entry(&b.id)?;
        if s.site_url != b.endpoint || source_owner(e)? != b.owner {
            return Err(bad);
        }
        external::grok_access(&p, s, e, rejected)?
    } else {
        let cfg = cloud::Runtime::open(parent)?.config;
        if !cfg.paired || cfg.endpoint != b.endpoint {
            return Err(bad);
        }
        cloud::api(
            &p,
            &cfg,
            "grok.lease",
            json!({"id":b.id,"owner":b.owner,"consumer":"grokbuild","rejected_version":rejected}),
        )?
    };
    let access = grant_access(&grant, &b)?;
    if rejected.is_some_and(|n| grant["version"].as_u64().unwrap_or_default() <= n) {
        return Err(bad);
    }
    let owner = local::leased_identity(access)?;
    let actual = if b.external {
        hash(
            format!(
                "{}\0{}",
                owner.user,
                owner.team.as_deref().unwrap_or_default()
            )
            .as_bytes(),
        )
    } else {
        owner.owner()
    };
    if actual != b.owner {
        return Err(bad);
    }
    let current = binding(root)?;
    if current.id != b.id
        || current.owner != b.owner
        || current.endpoint != b.endpoint
        || current.version != b.version
    {
        return Err(bad);
    }
    let remaining = grant["expires"]
        .as_u64()
        .unwrap_or_default()
        .saturating_sub(now());
    if remaining < 60 {
        return Err(bad);
    }
    platform::write_json(
        &stamp,
        &json!({"id":b.id,"owner":b.owner,"version":grant["version"],"expires":grant["expires"],"at":now(),"fingerprint":hash(access.as_bytes())}),
    )?;
    serde_json::to_writer(
        std::io::stdout(),
        &json!({"access_token":access,"expires_in":remaining}),
    )
    .map_err(|_| bad)
}
