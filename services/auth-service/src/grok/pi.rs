//! Only the local, owner-only pi.sock can call this access projection. The UI socket cannot.
use super::*;

/// Stable while an account moves to the cloud and back. Never leads a saved name to a different user, team or
/// principal, even when labels collide.
fn name(row: &Row) -> String {
    format!("grok-{}", row.owner())
}
impl Runtime {
    fn pi_blocked(&self) -> bool {
        self.fault
            || self
                .engine
                .as_ref()
                .is_none_or(|e| e.state.transfer.is_some() || e.state.journal.is_some())
    }
    /// One row an account. With a login of this Mac's as well, the cloud's unless only the other works.
    fn pi_rows(&self, cloud: &cloud::Runtime) -> Vec<&Row> {
        let mut rows: Vec<&Row> = self.engine.iter().flat_map(|e| &e.state.rows).collect();
        rows.sort_by_key(|r| (!usable(r, cloud), !r.cloud()));
        let mut owners = std::collections::HashSet::new();
        rows.retain(|r| owners.insert(r.owner()));
        rows
    }
    pub(crate) fn pi_directory(&self, cloud: &cloud::Runtime) -> Value {
        let state = self.engine.as_ref().map(|e| &e.state);
        // What plain `grok` uses; the separate directory's account while that one is signed out.
        let current = state.and_then(|s| match &s.active {
            Some(id) => s.row(id).ok(),
            None => s.binding.as_ref().and_then(|b| s.row(&b.id).ok()),
        });
        let current = current.map(Row::owner);
        let rows: Vec<Value> = self
            .pi_rows(cloud)
            .into_iter()
            .map(|r| {
                json!({"id":name(r),"label":r.label,"state":if usable(r, cloud) {"healthy"} else {"reauth"},
                    "current":current.as_ref() == Some(&r.owner()),"automatic":r.cloud()})
            })
            .collect();
        json!({"accounts":rows,"recovery_needed":self.pi_blocked()})
    }
    pub(crate) fn pi_access(&self, id: &str, cloud: &cloud::Runtime) -> Result<Value> {
        if self.pi_blocked() {
            return Err("请先在 AuthBaton 完成 Grok 登录交接");
        }
        let e = self.engine.as_ref().ok_or("尚未启动 Grok 服务")?;
        let row = self
            .pi_rows(cloud)
            .into_iter()
            .find(|r| name(r) == id)
            .ok_or("Grok 账号未登记")?;
        let waiting = || Ok(json!({"state":"waiting","account_id":id,"retry_after_ms":300}));
        if row.cloud() {
            renewing(cloud, &row.id)?;
            return match lease(cloud, &row.id) {
                Some(l) => access(id, &row.label, &l.access, l.expires),
                None => waiting(),
            };
        }
        if self.job.is_some() {
            return waiting();
        }
        let login = e.vault(row)?;
        login.native()?;
        if e.state.active.as_ref() == Some(&row.id)
            && local::read(&e.dir())?.is_none_or(|l| l.fingerprint() != login.fingerprint())
        {
            return Err("本机 Grok 登录刚更新，请先刷新账号");
        }
        access(
            id,
            &row.label,
            login.entry["key"].as_str().ok_or("无效的 Grok 登录")?,
            row.expires.unwrap_or(0),
        )
    }
}
fn usable(row: &Row, cloud: &cloud::Runtime) -> bool {
    if row.cloud() {
        renewing(cloud, &row.id).is_ok()
    } else {
        row.expires.is_some_and(|t| t > now() + 60)
    }
}
/// Whether the cloud renews this account now; if not, why.
fn renewing(cloud: &cloud::Runtime, id: &str) -> Result<()> {
    let account = cloud.account(id).ok_or("个人云端没有这个 Grok 账号")?;
    match account["state"].as_str() {
        Some("ready" | "refreshing") => Ok(()),
        _ => Err(cloud::account_error(
            account["error"].as_str().unwrap_or_default(),
        )),
    }
}
fn access(id: &str, label: &str, key: &str, expires: u64) -> Result<Value> {
    let c = credentials::claims(key)?;
    if c["iss"] != local::ISSUER
        || !c["scope"]
            .as_str()
            .is_some_and(|s| s.split_whitespace().any(|scope| scope == "api:access"))
    {
        return Err("此 Grok 登录没有 Pi 所需的 API 权限");
    }
    let expires = c["exp"].as_u64().unwrap_or_default().min(expires);
    if expires <= now() + 60 {
        return Err("Grok 登录即将到期，请在官方 CLI 续期或转到个人云端");
    }
    Ok(
        json!({"state":"ready","account_id":id,"label":label,"access_token":key,"expires_at":expires}),
    )
}
