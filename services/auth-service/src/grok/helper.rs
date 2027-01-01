//! The directory (~/.grok-authbaton) whose Grok CLI signs in with an account the personal cloud renews. The CLI calls
//! a copy of this service for each sign-in (`auth_provider_command`) and is given short-lived access, never more.
use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

const NAME: &str = "grok-provider";

impl Engine {
    pub(super) fn separate_dir(&self) -> PathBuf {
        self.home.join(".grok-authbaton")
    }
    /// Signs the separate directory in with this account from its next start.
    pub(super) fn use_cloud(&mut self, id: &str) -> Result<&'static str> {
        let config = &self.shared.config;
        let account = grok_accounts(config)
            .find(|a| a["id"] == id && a["state"] == "ready")
            .ok_or("这个账号现在不能用，请看它的云端状态")?;
        let next = Binding {
            id: id.into(),
            owner: self.state.row(id)?.owner(),
            version: account["version"].as_u64().ok_or("云端目录缺少版本")?,
            endpoint: config.endpoint.clone(),
        };
        let dir = self.separate_dir();
        platform::private_dir(&dir)?;
        local::check_dir(&dir)?;
        // An open window would go on with its history under another account.
        if self.seen.bound_leader.is_some() || dir.join("leader.sock").exists() {
            return Err("请先关掉独立目录里打开的 Grok 窗口");
        }
        let _config = local::lock(&dir, ".authbaton-config.lock")?;
        let _primary = local::lock(&dir, "auth.json.lock")?;
        let _commit = local::lock(&dir, "auth.json.commit.lock")?;
        let (raw, mut doc) = local::config(&dir)?;
        if let Some(previous) = self.state.binding.clone() {
            if previous.id == id {
                return Err("独立目录已经在用这个账号");
            }
            if !self.owns_helper(&doc)? {
                return Err("独立目录的登录助手已被改过");
            }
            self.clear_leased(&dir, &previous, true)?;
            self.state.binding = Some(next);
            self.save()?;
            return Ok("独立目录已换到这个账号，下次启动时生效");
        }
        if local::read(&dir)?.is_some() || local::managed(&doc) {
            return Err("独立目录里已有其他登录，没有改动");
        }
        self.install_helper()?;
        let command = self.helper_command()?;
        if !doc.contains_key("auth") {
            doc["auth"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        doc["auth"]
            .as_table_like_mut()
            .ok_or("独立目录里已有其他认证设置")?
            .insert("auth_provider_command", toml_edit::value(command));
        self.state.binding = Some(next);
        self.save()?;
        let written = local::replace(
            &dir.join("config.toml"),
            raw.as_deref(),
            doc.to_string().as_bytes(),
            false,
        );
        if written.is_err() {
            self.state.binding = None;
            self.save()?
        }
        written?;
        Ok("独立目录已设好这个账号，下次启动时生效")
    }
    fn install_helper(&self) -> Result<()> {
        let temp = self
            .root
            .join(format!("provider-{}", platform::random_id()?));
        let service = std::env::current_exe().map_err(|_| "找不到账号服务")?;
        let installed = fs::copy(service, &temp)
            .and_then(|_| fs::set_permissions(&temp, fs::Permissions::from_mode(0o700)))
            .and_then(|_| fs::rename(&temp, self.root.join(NAME)));
        if installed.is_err() {
            let _ = fs::remove_file(temp);
        }
        installed.map_err(|_| "无法安装登录助手")
    }
    /// The helper is a copy of this service, and changes with it.
    pub(super) fn refresh_helper(&self) -> Result<()> {
        if self.state.binding.is_none() {
            return Ok(());
        }
        let stamp = |path: PathBuf| {
            let m = fs::metadata(path).ok()?;
            Some((m.len(), m.modified().ok()?))
        };
        let service = std::env::current_exe().ok().and_then(stamp);
        let helper = stamp(self.root.join(NAME));
        let current = service
            .zip(helper)
            .is_some_and(|(service, helper)| service.0 == helper.0 && service.1 <= helper.1);
        if current {
            Ok(())
        } else {
            self.install_helper()
        }
    }
    fn helper_command(&self) -> Result<String> {
        command(&self.root.join(NAME))
    }
    fn owns_helper(&self, doc: &toml_edit::DocumentMut) -> Result<bool> {
        Ok(configured(doc) == Some(self.helper_command()?.as_str()))
    }
    /// Discards the short-lived login the helper issued for this binding, and no other.
    fn clear_leased(&self, dir: &Path, binding: &Binding, switching: bool) -> Result<()> {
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
            return Err("独立目录的登录已变化，请先核对");
        }
        Ok(())
    }
    pub(super) fn unbind(&mut self) -> Result<()> {
        let dir = self.separate_dir();
        if dir.exists() {
            local::check_dir(&dir)?;
            let _config = local::lock(&dir, ".authbaton-config.lock")?;
            let _primary = local::lock(&dir, "auth.json.lock")?;
            let _commit = local::lock(&dir, "auth.json.commit.lock")?;
            let (raw, mut doc) = local::config(&dir)?;
            if self.owns_helper(&doc)? {
                if let Some(binding) = &self.state.binding {
                    self.clear_leased(&dir, binding, false)?;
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
        }
        self.state.binding = None;
        self.save()
    }
    pub(super) fn helper_status(&self) -> Option<&'static str> {
        let b = self.state.binding.as_ref()?;
        let stamp = platform::read_json(&self.root.join("grok-lease.json"))
            .ok()
            .flatten()
            .filter(|s| s["id"] == b.id && s["owner"] == b.owner);
        let login = local::read(&self.separate_dir()).ok().flatten();
        Some(match (stamp, login) {
            (Some(s), Some(l)) if s["fingerprint"] == l.fingerprint() => {
                if s["expires"].as_u64().is_some_and(|t| t > now()) {
                    "已登录，快到期时自动续领"
                } else {
                    "登录已到期，下次用 grok 时续领"
                }
            }
            _ => "还没启动过，第一次启动时登录",
        })
    }
}
fn command(path: &Path) -> Result<String> {
    let p = path
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or("登录助手路径无效")?;
    Ok(format!("exec '{}' {NAME}", p.replace('\'', "'\\''")))
}
fn configured(doc: &toml_edit::DocumentMut) -> Option<&str> {
    doc.get("auth")?.get("auth_provider_command")?.as_str()
}
fn binding(root: &Path) -> Result<Binding> {
    let v = platform::read_json(&root.join("state.json"))?.ok_or("登录绑定已移除")?;
    let s: State = serde_json::from_value(v).map_err(|_| "绑定无效")?;
    s.binding.ok_or("尚未授权")
}
/// The access of a lease, if it is this account's, not older than the binding, and nothing renewable came with it.
fn granted<'a>(lease: &'a Value, b: &Binding) -> Result<&'a str> {
    let bad = "Grok 授权的身份、期限或版本不符";
    if lease["id"] != b.id
        || lease["owner"] != b.owner
        || lease["version"].as_u64().unwrap_or_default() < b.version
        || lease["expires_at"].as_u64().unwrap_or_default() <= now() + 60
        || lease.get("renewal").is_some()
        || lease.get("refresh_token").is_some()
    {
        return Err(bad);
    }
    lease["access_token"]
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_graphic()))
        .ok_or(bad)
}

/// What the CLI runs: answers only the official CLI, asked from the separate directory, over a pipe.
pub fn provider() -> Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let bad = "仅支持已配置的官方 Grok 登录助手";
    let exe = std::env::current_exe().map_err(|_| bad)?;
    let root = exe.parent().ok_or(bad)?;
    if exe.file_name().and_then(|s| s.to_str()) != Some(NAME)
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
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let dir = var("GROK_HOME").ok_or(bad)?;
    if dir != var("HOME").ok_or(bad)?.join(".grok-authbaton")
        || var("GROK_AUTH_PATH").is_some_and(|v| v != dir.join("auth.json"))
    {
        return Err(bad);
    }
    local::check_dir(&dir)?;
    if configured(&local::config(&dir)?.1) != Some(command(&exe)?.as_str()) {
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
    let config = cloud::Runtime::open(parent)?.config;
    if !config.paired || config.endpoint != b.endpoint {
        return Err(bad);
    }
    let mut body = json!({"id": b.id});
    if let Some(version) = rejected {
        body["rejected_version"] = json!(version);
    }
    let lease = cloud::api(&p, &config, "lease", body)?;
    let access = granted(&lease, &b)?;
    if rejected.is_some_and(|n| lease["version"].as_u64().unwrap_or_default() <= n)
        || local::leased_identity(access)?.owner() != b.owner
    {
        return Err(bad);
    }
    let current = binding(root)?;
    if current.id != b.id || current.owner != b.owner || current.endpoint != b.endpoint {
        return Err(bad);
    }
    let remaining = lease["expires_at"]
        .as_u64()
        .unwrap_or_default()
        .saturating_sub(now());
    if remaining < 60 {
        return Err(bad);
    }
    platform::write_json(
        &stamp,
        &json!({"id":b.id,"owner":b.owner,"version":lease["version"],"expires":lease["expires_at"],"at":now(),"fingerprint":hash(access.as_bytes())}),
    )?;
    serde_json::to_writer(
        std::io::stdout(),
        &json!({"access_token":access,"expires_in":remaining}),
    )
    .map_err(|_| bad)
}
