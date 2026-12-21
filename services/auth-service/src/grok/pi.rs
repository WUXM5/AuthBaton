//! Only the local, owner-only pi.sock can call this access projection.
//! Neither the UI socket nor a lease-only cloud device can request it.
use super::*;
use crate::cloud;
use std::time::Instant;

pub(super) enum Source {
    Native(String),
    Cloud(String, u64),
}

pub(super) struct Target {
    pub label: String,
    pub owner: String,
    pub automatic: bool,
    pub current: bool,
    pub source: Source,
}
impl Target {
    fn id(&self) -> String {
        // Stable across import/export. Never redirect a saved name to a
        // different user, team or principal, even when labels collide.
        format!("grok-{}", self.owner)
    }
}

pub(super) struct Fetch {
    key: (String, String, String, u64),
    started: Instant,
    job: JoinHandle<Result<Value>>,
}
impl Fetch {
    pub(super) fn expired(&self) -> bool {
        self.started.elapsed() > Duration::from_secs(30)
    }
}

impl Engine {
    fn pi_targets(&self, cfg: &cloud::Config) -> Vec<Target> {
        let s = &self.state;
        let mut targets = s.remote.pi_targets(cfg, s.selected);
        for row in &s.rows {
            let Ok((identity, _)) = row.native() else {
                continue;
            };
            let owner = identity.owner();
            if targets.iter().any(|a| a.owner == owner) {
                continue;
            }
            targets.push(Target {
                owner,
                label: row.label.clone(),
                current: s.group().active.as_ref() == Some(&row.id),
                automatic: false,
                source: Source::Native(row.id.clone()),
            });
        }
        targets
    }
}

fn access(id: &str, label: &str, key: &str, expires: u64) -> Result<Value> {
    let c = crate::credentials::claims(key)?;
    if c["iss"] != local::ISSUER
        || !c["scope"]
            .as_str()
            .is_some_and(|s| s.split_whitespace().any(|scope| scope == "api:access"))
    {
        return Err("此 Grok 登录没有 Pi 所需的 API 权限");
    }
    let expires = c["exp"].as_u64().unwrap_or_default().min(expires);
    if expires <= now() + 60 {
        return Err("Grok 登录即将到期，请在官方 CLI 续期或转交个人云端");
    }
    Ok(
        json!({"state":"ready","account_id":id,"label":label,"access_token":key,"expires_at":expires}),
    )
}

impl Runtime {
    fn pi_blocked(&self) -> bool {
        self.fault
            || self.engine.as_ref().is_none_or(|e| {
                e.state.remote.transfer.is_some()
                    || e.state.groups.iter().any(|g| g.journal.is_some())
            })
    }

    pub(crate) fn pi_directory(&self, cfg: &cloud::Config) -> Value {
        let mut rows = vec![];
        if let Some(e) = self.engine.as_ref() {
            for t in e.pi_targets(cfg) {
                let expired = match &t.source {
                    Source::Native(id) => e
                        .state
                        .row(id)
                        .ok()
                        .and_then(|a| a.expires)
                        .is_none_or(|v| v <= now() + 60),
                    Source::Cloud(_, _) => false,
                };
                rows.push(
                    json!({"id":t.id(),"label":t.label,"state":if expired{"reauth"}else{"healthy"},
                    "current":t.current,"automatic":t.automatic}),
                );
            }
        }
        json!({"accounts":rows,"recovery_needed":self.pi_blocked()})
    }

    pub(crate) fn pi_access(&mut self, id: &str, cfg: &cloud::Config) -> Result<Value> {
        if self.pi_blocked() {
            return Err("请先在 AuthBaton 完成 Grok 登录交接");
        }
        let e = self.engine.as_ref().ok_or("尚未启动 Grok 服务")?;
        let target = e
            .pi_targets(cfg)
            .into_iter()
            .find(|t| t.id() == id)
            .ok_or("Grok 账号未登记或未授权")?;
        let waiting = || Ok(json!({"state":"waiting","account_id":id,"retry_after_ms":300}));
        if self.job.is_some() {
            return waiting();
        }
        match target.source {
            Source::Native(ref local_id) => {
                let row = e.state.row(local_id)?;
                let login = e.vault(row)?;
                login.native()?;
                let (_, fingerprint) = row.native()?;
                if target.current
                    && local::read(&e.dir())?.is_none_or(|l| l.fingerprint() != fingerprint)
                {
                    return Err("本机 Grok 登录刚更新，请先刷新账号");
                }
                access(
                    id,
                    &target.label,
                    login.entry["key"].as_str().ok_or("无效的 Grok 登录")?,
                    row.expires.unwrap_or(0),
                )
            }
            Source::Cloud(cloud_id, version) => {
                // No HTTP on the service event loop. Re-resolve the exact
                // permission and endpoint before handing a completed reply to Pi.
                let request = (
                    cfg.endpoint.clone(),
                    cloud_id.clone(),
                    target.owner.clone(),
                    version,
                );
                if let Some(fetch) = &self.pi_fetch {
                    if !fetch.job.is_finished() {
                        return waiting();
                    }
                    if fetch.key == request && !fetch.expired() {
                        let result = self
                            .pi_fetch
                            .take()
                            .unwrap()
                            .job
                            .join()
                            .map_err(|_| "云端领取中断")??;
                        if result["id"] != cloud_id
                            || result["owner"] != target.owner
                            || result["version"].as_u64().unwrap_or(0) < version
                            || result.get("renewal").is_some()
                            || result.get("refresh_token").is_some()
                        {
                            return Err("云端 Grok 身份或版本不符");
                        }
                        return access(
                            id,
                            &target.label,
                            result["access"].as_str().ok_or("未取得 Grok 登录")?,
                            result["expires"].as_u64().unwrap_or(0),
                        );
                    }
                }
                let config = cfg.clone();
                let platform = e.platform.clone();
                let payload = json!({"id":cloud_id,"owner":target.owner,"consumer":"pi"});
                self.pi_fetch = Some(Fetch {
                    key: request,
                    started: Instant::now(),
                    job: std::thread::spawn(move || {
                        cloud::api(&platform, &config, "grok.lease", payload)
                    }),
                });
                waiting()
            }
        }
    }
}
