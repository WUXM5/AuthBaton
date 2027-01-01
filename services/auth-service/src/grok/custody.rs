//! The accounts the personal cloud renews: kept in step with its directory, moved there and taken back. The cloud
//! side is the one Codex and Claude's accounts use; only what becomes of the login on this Mac differs.
use super::*;

const EMPTY: &[u8] = b"{}\n";

/// A move between this Mac and the cloud, written down before each step so that one cut short goes on.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Move {
    op: String,
    export: bool,
    /// The row that moves up.
    local: Option<String>,
    /// The account in the cloud, once it has one.
    cloud: Option<String>,
    /// An account already there whose login this one replaces.
    replace: Option<String>,
    /// ~/.grok is signed in with it.
    native: bool,
    /// The login the cloud handed back is saved here; the cloud still has to drop its copy.
    staged: bool,
    error: Option<String>,
}
impl Move {
    pub(super) fn view(&self, running: bool) -> Value {
        json!({"account": if self.export { &self.cloud } else { &self.local },
            "direction": if self.export { "to_local" } else { "to_cloud" },
            "running": running, "error": self.error.as_deref().or((!running).then_some("中途停下了"))})
    }
}
fn meta_key(id: &str) -> String {
    format!("grok-meta-{id}")
}

/// What an account's card shows about the cloud; null for one this Mac renews.
pub(super) fn view(row: &Row, cloud: &cloud::Runtime) -> Value {
    let Origin::Cloud { here, .. } = &row.origin else {
        return Value::Null;
    };
    let directory = cloud.account(&row.id);
    let state = directory
        .and_then(|d| d["state"].as_str())
        // Renewing right now; the access it hands out is still good.
        .map(|s| if s == "refreshing" { "ready" } else { s });
    let error = directory
        .and_then(|d| d["error"].as_str())
        .filter(|_| state != Some("ready"))
        .map(cloud::account_error);
    json!({"id": row.id, "here": here, "state": state, "error": error,
        "used_by": directory.map(|d| cloud.used_by(d)).unwrap_or_default(),
        "last_refresh": directory.and_then(|d| d["last_refresh"].as_u64()),
        "expires_at": directory.and_then(|d| d["expires_at"].as_u64())})
}

impl Engine {
    /// Brings the rows the cloud renews in line with its directory as last read.
    pub(super) fn sync(&mut self) -> Result<()> {
        let config = &self.shared.config;
        let listed: HashMap<&str, &Value> = grok_accounts(config)
            .filter_map(|a| Some((a["id"].as_str()?, a)))
            .collect();
        let count = self.state.rows.len();
        // One being signed in again on some Mac is still there, though nothing can lease it meanwhile. One on its way
        // back may be gone already: its card is where the move is finished.
        let moving = self.state.transfer.as_ref().and_then(|m| m.cloud.clone());
        self.state.rows.retain(|r| match r.origin {
            Origin::Native { .. } => true,
            Origin::Cloud { since, .. } => {
                moving.as_ref() == Some(&r.id)
                    || config.paired
                        && (config.accounts.iter().any(|a| a["id"] == r.id.as_str())
                            || config.checked_at.is_none_or(|read| read <= since))
            }
        });
        let mut changed = self.state.rows.len() != count;
        for (id, a) in listed {
            let Some(owner) = a["owner"].as_str().filter(|o| o.len() == 64) else {
                continue;
            };
            // Two separate logins of one account: this Mac's own stays as it is.
            if self
                .state
                .rows
                .iter()
                .any(|r| r.id == id || r.owner() == owner)
            {
                continue;
            }
            let label = clean(&a["label"]).unwrap_or_else(|| "Grok".into());
            self.state.rows.push(Row {
                id: id.into(),
                label,
                team: clean(&a["plan"]).unwrap_or_default(),
                origin: Origin::Cloud {
                    cloud_owner: owner.into(),
                    here: self.platform.vault_read_optional(&meta_key(id))?.is_some(),
                    since: now(),
                },
                expires: a["expires_at"].as_u64(),
                quota: None,
                error: None,
                checked: 0,
                failures: 0,
                version: 0,
            });
            changed = true;
        }
        if changed {
            self.save()?;
        }
        if let Some(b) = &self.state.binding
            && self.state.row(&b.id).is_err()
        {
            self.unbind()?;
        }
        Ok(())
    }

    fn api(&self, action: &str, body: Value) -> Result<Value> {
        self.shared.api(&self.platform, action, body)
    }

    pub(super) fn custody(&mut self, r: &Request) -> Result<&'static str> {
        match r.action.as_str() {
            "to-cloud" => {
                let row = self.state.row(r.id()?)?;
                row.native()?;
                if self.state.journal.is_some() {
                    return Err("请先核对上次换号");
                }
                let owner = row.owner();
                let replace = grok_accounts(&self.shared.config)
                    .find(|a| a["owner"] == owner.as_str())
                    .and_then(|a| a["id"].as_str().map(str::to_string));
                let id = row.id.clone();
                self.start(Move {
                    native: self.state.active.as_ref() == Some(&id),
                    local: Some(id),
                    replace,
                    ..self.a_move(false)?
                })?;
                Ok("已转到个人云端续期")
            }
            "from-cloud" => {
                let row = self.state.row(r.id()?)?;
                let Origin::Cloud { here, .. } = row.origin else {
                    return Err("这个账号不由云端续期");
                };
                if !here {
                    return Err("请在当初转上去的那台 Mac 上转回");
                }
                if self.state.bound(&row.id) {
                    return Err("请先停止在独立目录使用，再转回本机");
                }
                self.start(Move {
                    cloud: Some(row.id.clone()),
                    ..self.a_move(true)?
                })?;
                Ok("已转回本机续期")
            }
            "cloud-remove" => {
                let row = self.state.row(r.id()?)?;
                if !row.cloud() {
                    return Err("这个账号不由云端续期");
                }
                if self.state.bound(&row.id) {
                    return Err("请先停止在独立目录使用，再移除");
                }
                let id = row.id.clone();
                match self.api("remove", json!({"id": id})) {
                    Ok(_) | Err(cloud::ACCOUNT_MISSING) => {}
                    Err(e) => return Err(e),
                }
                self.platform.vault_delete(&meta_key(&id))?;
                self.state.rows.retain(|r| r.id != id);
                Ok("已从个人云端移除，所有设备都不能再领取")
            }
            "resume-transfer" => {
                self.carry()?;
                Ok("交接已完成")
            }
            _ => {
                self.abandon()?;
                Ok("已放弃交接")
            }
        }
    }
    /// The new sign-in of an account the cloud could no longer renew.
    pub(super) fn renew_cloud(
        &mut self,
        id: &str,
        login: &Login,
        owner: Identity,
    ) -> Result<&'static str> {
        self.not_active(&owner)?;
        let local = self.remember(login, owner)?;
        self.start(Move {
            local: Some(local),
            replace: Some(id.into()),
            ..self.a_move(false)?
        })?;
        Ok("已更新云端登录")
    }
    fn a_move(&self, export: bool) -> Result<Move> {
        Ok(Move {
            op: platform::random_id()?,
            export,
            local: None,
            cloud: None,
            replace: None,
            native: false,
            staged: false,
            error: None,
        })
    }
    fn start(&mut self, m: Move) -> Result<()> {
        if m.native {
            Self::idle(&self.dir())?;
        }
        self.state.transfer = Some(m);
        self.save()?;
        self.carry()
    }
    /// Takes the move as far as it goes; one that stops says why and can be tried again or given up.
    fn carry(&mut self) -> Result<()> {
        let m = self.state.transfer.clone().ok_or("没有未完成的交接")?;
        let result = if m.export {
            self.take_back(m)
        } else {
            self.hand_over(m)
        };
        if let (Err(e), Some(m)) = (result, &mut self.state.transfer) {
            m.error = Some(e.into());
            self.save()?;
        }
        result
    }
    fn hand_over(&mut self, m: Move) -> Result<()> {
        let local = m.local.ok_or("交接记录无效")?;
        let row = self.state.row(&local)?.clone();
        let id = match m.cloud {
            Some(id) => id,
            None => {
                let login = self.vault(&row)?;
                let mut entry = login.entry.clone();
                let (access, renewal) = (entry["key"].take(), entry["refresh_token"].take());
                if !renewal.is_string() {
                    return Err("这个登录不能转交续期，请重新登录后再试");
                }
                let bundle = json!({"provider":"xai","credential":{"access":access,"renewal":renewal},
                    "identity":{"owner":row.owner(),"email":row.label,"team":row.team}});
                let a = self.api(
                    "import",
                    json!({"operation":m.op,"label":row.label,"bundle":bundle,"replace_id":m.replace}),
                )?;
                let id = a["id"].as_str().ok_or("云端回复无效")?.to_string();
                // What the CLI's file held besides the tokens, for taking the account back.
                self.platform
                    .vault_write(&meta_key(&id), &json!({"scope":login.scope,"entry":entry}))?;
                if let Some(m) = &mut self.state.transfer {
                    m.cloud = Some(id.clone());
                }
                self.save()?;
                id
            }
        };
        // The cloud leases nothing yet. The last copy this Mac could renew goes before it takes over.
        let _locks = if m.native { self.detach(&row)? } else { vec![] };
        self.api("import.commit", json!({"id":id,"operation":m.op}))?;
        self.platform.vault_delete(&row.key())?;
        if self.state.active.as_ref() == Some(&local) {
            self.state.active = None;
            self.seen.login = None;
        }
        self.state.rows.retain(|r| r.id != local && r.id != id);
        self.state.rows.push(Row {
            id,
            origin: Origin::Cloud {
                cloud_owner: row.owner(),
                here: true,
                since: now(),
            },
            ..row
        });
        self.state.transfer = None;
        self.save()
    }
    fn take_back(&mut self, m: Move) -> Result<()> {
        let id = m.cloud.ok_or("交接记录无效")?;
        let body = json!({"id":id,"operation":m.op});
        let stage = format!("grok-return-{}", m.op);
        if !m.staged {
            let v = self.api("export.begin", body.clone())?;
            let mut meta = self.platform.vault_read(&meta_key(&id))?;
            let c = &v["bundle"]["credential"];
            let expires = credentials::claims(c["access"].as_str().unwrap_or_default())?["exp"]
                .as_i64()
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .ok_or("云端交回的登录缺少期限")?;
            meta["entry"]["key"] = c["access"].clone();
            meta["entry"]["refresh_token"] = c["renewal"].clone();
            meta["entry"]["expires_at"] = json!(expires.to_rfc3339());
            let scope = meta["scope"].as_str().ok_or("缺少登录范围")?;
            let login = local::parse(&json!({(scope):meta["entry"]}))?.ok_or("转回的登录无效")?;
            let owner = local::verify(&login)?.owner();
            if v["owner"] != owner.as_str() || self.state.row(&id)?.owner() != owner {
                return Err("云端交回的登录与这个账号不一致，未保存");
            }
            self.platform.vault_write(&stage, &login.map())?;
            if let Some(m) = &mut self.state.transfer {
                m.staged = true;
            }
            self.save()?;
        }
        match self.api("export.commit", body) {
            Ok(_) => {}
            Err(cloud::EXPORT_NOT_ACTIVE) => {
                // The cloud gave up on the move and renewed the login: the copy saved here is spent.
                self.platform.vault_delete(&stage)?;
                self.state.transfer = None;
                self.save()?;
                return Err("转回没有完成：云端已经续期，账号仍由云端续期");
            }
            Err(e) => return Err(e),
        }
        let login = local::parse(&self.platform.vault_read(&stage)?)?.ok_or("缺少暂存登录")?;
        let local = self.remember(&login, login.identity()?)?;
        self.restore(&login, &local)?;
        self.state.rows.retain(|r| r.id != id);
        self.state.transfer = None;
        self.save()?;
        self.platform.vault_delete(&stage)?;
        self.platform.vault_delete(&meta_key(&id))
    }
    fn abandon(&mut self) -> Result<()> {
        let m = self.state.transfer.clone().ok_or("没有未完成的交接")?;
        if m.export {
            if m.staged {
                return Err("登录已经交回这台 Mac，请重试完成");
            }
            match self.api("export.abort", json!({"id":m.cloud,"operation":m.op})) {
                Ok(_) | Err(cloud::ACCOUNT_MISSING) => {}
                Err(e) => return Err(e),
            }
        } else {
            self.api("import.abort", json!({"operation":m.op}))?;
            if let (true, Some(local)) = (m.native, &m.local) {
                let login = self.vault(self.state.row(local)?)?;
                self.restore(&login, local)?;
            }
            if let (Some(id), None) = (&m.cloud, &m.replace) {
                self.platform.vault_delete(&meta_key(id))?;
            }
        }
        self.state.transfer = None;
        self.save()
    }

    fn idle(dir: &Path) -> Result<()> {
        #[cfg(not(test))]
        if platform::matching_pids(|p| p.ends_with(b"/grok")).is_none_or(|v| !v.is_empty()) {
            return Err("请先退出 Grok CLI，再转交续期");
        }
        if dir.join("leader.sock").exists() || local::managed(&local::config(dir)?.1) {
            return Err("~/.grok 还有窗口开着，或由其他登录助手管理");
        }
        Ok(())
    }
    /// Empties ~/.grok of this login. The CLI's own locks are held until the caller is done.
    fn detach(&self, row: &Row) -> Result<Vec<local::LoginLock>> {
        let dir = self.dir();
        local::check_dir(&dir)?;
        let locks = vec![
            local::lock(&dir, "auth.json.lock")?,
            local::lock(&dir, "auth.json.commit.lock")?,
        ];
        Self::idle(&dir)?;
        let file = dir.join("auth.json");
        let raw = local::file(&file)?;
        // An earlier try already emptied it.
        if raw.as_deref() == Some(EMPTY) {
            return Ok(locks);
        }
        if local::read(&dir)?.map(|l| l.map()) != Some(self.vault(row)?.map()) {
            return Err("本机刚更新了登录，请放弃后重新转交");
        }
        local::replace(&file, raw.as_deref(), EMPTY, true)?;
        Ok(locks)
    }
    /// Signs ~/.grok in again with a login that left it for the cloud, unless another took its place.
    fn restore(&mut self, login: &Login, id: &str) -> Result<()> {
        let dir = self.dir();
        let file = dir.join("auth.json");
        if !dir.exists() || local::file(&file)?.as_deref() != Some(EMPTY) {
            return Ok(());
        }
        local::check_dir(&dir)?;
        let _primary = local::lock(&dir, "auth.json.lock")?;
        let _commit = local::lock(&dir, "auth.json.commit.lock")?;
        Self::idle(&dir)?;
        let raw = serde_json::to_vec(&login.map()).map_err(|_| "无法恢复本机登录")?;
        local::replace(&file, Some(EMPTY), &raw, true)?;
        self.seen.login = Some(login.fingerprint());
        self.state.active = Some(id.to_owned());
        Ok(())
    }
}
