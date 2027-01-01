//! The only code that touches the official client's files. Never project an
//! arbitrary provider, environment override, API key or an unverified issuer.
use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    process::{Command, Stdio},
};
use toml_edit::DocumentMut;
pub const ISSUER: &str = "https://auth.x.ai";
const CHANGED: &str = "Grok 文件已更改，请重新检查";
const UNSUPPORTED: &str = "此登录由其他提供方或自定义配置管理，已保留原设置";
pub const REFUSED: &str = "登录需要更新，请重新登录";
pub const LIMITED: &str = "查询过于频繁，请稍后再试";
/// A native login's access lasts hours, and only the CLI renews it.
pub const EXPIRED: &str = "登录已过期，下次用它打开 grok 时由官方 CLI 续期，之后再查额度";
pub fn file(path: &Path) -> Result<Option<Vec<u8>>> {
    let f = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err("无法读取 Grok 文件"),
    };
    let m = f.metadata().map_err(|_| CHANGED)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o022 != 0
    {
        return Err("Grok 文件权限异常");
    }
    let mut b = vec![];
    f.take(1024 * 1024 + 1)
        .read_to_end(&mut b)
        .map_err(|_| CHANGED)?;
    if b.len() > 1024 * 1024 {
        return Err("Grok 文件过大");
    }
    Ok(Some(b))
}
// A concurrent process launch can briefly hold another descriptor for this
// file. End the critical section here, without waiting for its last close.
#[must_use]
pub(super) struct LoginLock(File);
impl Drop for LoginLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
#[test]
fn release_the_login_lock_even_with_an_inherited_descriptor() {
    let dir = std::env::temp_dir();
    let name = platform::random_id().unwrap();
    let guard = lock(&dir, &name).unwrap();
    let inherited = guard.0.try_clone().unwrap();
    assert!(lock(&dir, &name).is_err());
    drop(guard);
    let next = lock(&dir, &name).unwrap();
    drop(inherited);
    assert!(lock(&dir, &name).is_err());
    drop(next);
    fs::remove_file(dir.join(name)).unwrap();
}
pub(super) fn lock(dir: &Path, name: &str) -> Result<LoginLock> {
    let p = dir.join(name);
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&p)
        .map_err(|_| CHANGED)?;
    f.try_lock().map_err(|_| "Grok 正在更新登录，请稍后重试")?;
    if !f.metadata().is_ok_and(|m| {
        m.is_file()
            && m.uid() == unsafe { libc::geteuid() }
            && m.nlink() == 1
            && fs::symlink_metadata(p).is_ok_and(|p| p.ino() == m.ino())
    }) {
        return Err(CHANGED);
    }
    Ok(LoginLock(f))
}
pub fn check_dir(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0)
    {
        return Err("Grok 目录不属于当前用户或允许他人写入");
    }
    Ok(())
}
pub fn replace(path: &Path, expected: Option<&[u8]>, data: &[u8], secret: bool) -> Result<()> {
    let mode = if secret {
        0o600
    } else {
        fs::symlink_metadata(path).map_or(0o600, |m| m.mode() & 0o777)
    };
    let tmp = path.with_extension(format!("ab-{}", platform::random_id()?));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| CHANGED)?;
    let result = (|| {
        f.write_all(data)
            .and_then(|_| f.set_permissions(fs::Permissions::from_mode(mode)))
            .and_then(|_| f.sync_all())
            .map_err(|_| CHANGED)?;
        if file(path)?.as_deref() != expected {
            return Err(CHANGED);
        }
        fs::rename(&tmp, path).map_err(|_| CHANGED)?;
        if file(path)?.as_deref() != Some(data) {
            return Err(CHANGED);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
pub fn config(dir: &Path) -> Result<(Option<Vec<u8>>, DocumentMut)> {
    let bytes = file(&dir.join("config.toml"))?;
    let doc = std::str::from_utf8(bytes.as_deref().unwrap_or_default())
        .map_err(|_| UNSUPPORTED)?
        .parse::<DocumentMut>()
        .map_err(|_| "Grok 配置格式不正确，已保留原文件")?;
    Ok((bytes, doc))
}
pub fn leader(doc: &DocumentMut) -> Option<bool> {
    doc.get("cli")?.get("use_leader")?.as_bool()
}
pub fn managed(doc: &DocumentMut) -> bool {
    ["auth", "grok_com_config"].iter().any(|k| {
        doc.get(k).is_some_and(|d| {
            ["oidc", "oauth2", "auth_provider_command", "api_key"]
                .iter()
                .any(|n| d.get(*n).is_some())
        })
    }) || ["api_key", "api_keys", "model_api_keys", "endpoints"]
        .iter()
        .any(|k| doc.contains_key(k))
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Edit {
    old: Option<bool>,
    written: bool,
    new_section: bool,
    new_file: bool,
}
pub fn set_leader(
    dir: &Path,
    previous: Option<&Edit>,
    value: Option<bool>,
) -> Result<Option<Edit>> {
    check_dir(dir)?;
    let _lock = lock(dir, ".authbaton-config.lock")?;
    let (bytes, mut doc) = config(dir)?;
    if value.is_some() && managed(&doc) {
        return Err(UNSUPPORTED);
    }
    let cur = leader(&doc);
    if previous.is_some_and(|e| Some(e.written) != cur) {
        return Err(CHANGED);
    }
    if value.is_none() && previous.is_none() {
        return Ok(None);
    }
    if value.is_some() && value == cur {
        return Ok(previous.cloned());
    }
    let path = dir.join("config.toml");
    let section = !doc.contains_key("cli");
    if section {
        doc["cli"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let table = doc["cli"].as_table_like_mut().ok_or(UNSUPPORTED)?;
    if cur.is_none() && table.contains_key("use_leader") {
        return Err(UNSUPPORTED);
    }
    let edit = previous.cloned().unwrap_or(Edit {
        old: cur,
        written: false,
        new_section: section,
        new_file: bytes.is_none(),
    });
    let goal = value.or(edit.old);
    if let Some(b) = goal {
        let mut item = toml_edit::value(b);
        if let Some(v) = table.get("use_leader").and_then(|i| i.as_value()) {
            *item.as_value_mut().unwrap().decor_mut() = v.decor().clone();
        }
        table.insert("use_leader", item);
    } else {
        table.remove("use_leader");
        if edit.new_section && table.is_empty() {
            doc.remove("cli");
        }
    }
    let output = doc.to_string();
    if output.is_empty() && edit.new_file {
        if file(&path)? != bytes {
            return Err(CHANGED);
        }
        fs::remove_file(path).map_err(|_| CHANGED)?;
    } else {
        replace(&path, bytes.as_deref(), output.as_bytes(), false)?
    }
    Ok(value.map(|written| Edit { written, ..edit }))
}
#[derive(Clone)]
pub struct Login {
    pub scope: String,
    pub entry: Value,
}
pub fn read(dir: &Path) -> Result<Option<Login>> {
    let Some(raw) = file(&dir.join("auth.json"))? else {
        return Ok(None);
    };
    let map: Value = serde_json::from_slice(&raw).map_err(|_| UNSUPPORTED)?;
    parse(&map)
}
pub fn parse(map: &Value) -> Result<Option<Login>> {
    let obj = map.as_object().ok_or(UNSUPPORTED)?;
    if obj.is_empty() {
        return Ok(None);
    }
    if obj.len() != 1 {
        return Err(UNSUPPORTED);
    }
    let (scope, c) = obj.iter().next().unwrap();
    if !scope.starts_with("https://auth.x.ai::")
        || !matches!(
            c["auth_mode"].as_str(),
            Some("oidc" | "oauth2" | "external")
        )
        || c["oidc_issuer"]
            .as_str()
            .is_some_and(|s| s.trim_end_matches('/') != ISSUER)
        || !c["key"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err(UNSUPPORTED);
    }
    Ok(Some(Login {
        scope: scope.clone(),
        entry: c.clone(),
    }))
}
impl Login {
    pub fn map(&self) -> Value {
        json!({(self.scope.clone()):self.entry})
    }
    pub fn fingerprint(&self) -> String {
        hash(self.entry["key"].as_str().unwrap_or_default().as_bytes())
    }
    pub fn native(&self) -> Result<()> {
        if self.entry["auth_mode"] == "external"
            || self
                .entry
                .get("auth_command_sha256")
                .is_some_and(|v| !v.is_null())
        {
            return Err(UNSUPPORTED);
        }
        Ok(())
    }
    pub fn identity(&self) -> Result<Identity> {
        Identity::from(&self.entry, false)
    }
}
#[cfg(test)]
thread_local! {
    pub(super) static RESPONSES: std::cell::RefCell<std::collections::HashMap<(String,bool),Value>> = Default::default();
}
#[cfg(test)]
fn get(login: &Login, billing: bool) -> Result<Value> {
    if let Some(response) = RESPONSES.with(|map| {
        map.borrow()
            .get(&(login.entry["key"].as_str()?.to_string(), billing))
            .cloned()
    }) {
        if billing {
            assert!(login.identity().is_ok());
        }
        if response == "refused" {
            return Err(REFUSED);
        }
        return Ok(response);
    }
    if billing {
        return Err("测试未提供在线额度");
    }
    let v = &login.entry;
    Ok(
        json!({"userId":v["user_id"],"teamId":v["team_id"],"organizationId":v["organization_id"],"principalId":v["principal_id"],"principalType":v["principal_type"]}),
    )
}
#[cfg(not(test))]
fn get(login: &Login, billing: bool) -> Result<Value> {
    let url = if billing {
        "https://cli-chat-proxy.grok.com/v1/billing?format=credits"
    } else {
        "https://cli-chat-proxy.grok.com/v1/user"
    };
    let key = login.entry["key"].as_str().ok_or(UNSUPPORTED)?;
    let mut cfg = format!(
        "header = {}\nheader = \"X-XAI-Token-Auth: xai-grok-cli\"\n",
        crate::network::config_quote(&format!("Authorization: Bearer {key}"))
    );
    if billing {
        cfg.push_str(&format!(
            "header = {}\n",
            crate::network::config_quote(&format!("x-userid: {}", login.identity()?.user))
        ))
    }
    let bytes = crate::network::curl(
        url,
        &[
            "-q",
            "-s",
            "--max-filesize",
            "524288",
            "--max-time",
            "12",
            "--proto",
            "=https",
            "--config",
            "-",
            "-w",
            "\n%{http_code}",
            url,
        ],
        cfg.as_bytes(),
        Duration::from_secs(14),
    )?;
    let i = bytes
        .iter()
        .rposition(|b| *b == b'\n')
        .ok_or("Grok 响应不完整")?;
    match &bytes[i + 1..] {
        b"200" => serde_json::from_slice(&bytes[..i]).map_err(|_| "Grok 响应格式不匹配"),
        b"401" => Err(REFUSED),
        // Mostly the proxy's exit: another may be in use seconds later.
        b"403" => Err("查询被拒（网络出口受限，或账号没有订阅），稍后自动重试"),
        b"429" => Err(LIMITED),
        _ => Err("Grok 服务暂不可用"),
    }
}
// Billing needs the verified user ID. This value never goes to auth.json,
// the CLI provider stamp, the credential vault or the UI socket.
pub(super) fn leased_quota(
    access: &str,
    expected: &str,
) -> Result<(Option<String>, Option<String>, Quota)> {
    let mut login = Login {
        scope: String::new(),
        entry: json!({"key":access}),
    };
    let user = get(&login, false)?;
    let identity = Identity::from(&user, true)?;
    if identity.owner() != expected {
        return Err("云端 Grok 用户或团队不匹配");
    }
    login.entry["user_id"] = json!(identity.user);
    let quota = Quota::from(&get(&login, true)?, now())?;
    Ok((clean(&user["email"]), clean(&user["teamName"]), quota))
}

pub fn leased_identity(access: &str) -> Result<Identity> {
    let login = Login {
        scope: String::new(),
        entry: json!({"key":access}),
    };
    Identity::from(&get(&login, false)?, true)
}
pub fn verify(login: &Login) -> Result<Identity> {
    let local = login.identity()?;
    let upstream = Identity::from(&get(login, false)?, true)?;
    if local != upstream {
        return Err("登录身份或团队不一致，已停止");
    }
    Ok(upstream)
}
pub fn quota(login: &Login, owner: &Identity) -> Result<Quota> {
    if &verify(login)? != owner {
        return Err("账号归属变更，请重新登录");
    }
    Quota::from(&get(login, true)?, now())
}
pub fn cli(home: &Path) -> Option<PathBuf> {
    [
        home.join(".local/bin/grok"),
        home.join(".grok/bin/grok"),
        PathBuf::from("/opt/homebrew/bin/grok"),
        PathBuf::from("/usr/local/bin/grok"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}
pub fn verified(bin: &Path) -> Result<PathBuf> {
    let p = bin.canonicalize().map_err(|_| "找不到 Grok CLI")?;
    if !Command::new("/usr/bin/codesign").args(["--verify","-R=anchor apple generic and identifier \"xai-grok-pager\" and certificate leaf[subject.OU] = \"5Y6N3AJ54S\""]).arg(&p).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s|s.success()){return Err("无法确认官方 Grok CLI 签名")}
    Ok(p)
}
pub fn command(bin: &Path, dir: &Path) -> Result<Command> {
    let mut cmd = Command::new(verified(bin)?);
    cmd.env_clear()
        .current_dir(dir)
        .env("HOME", dir)
        .env("GROK_HOME", dir)
        .env("GROK_AUTH_PATH", dir.join("auth.json"))
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::null());
    Ok(cmd)
}
// Only the verification page (fixed hosts, no query or fragment) and
// short human code. No device token, arbitrary stderr or bare authorization URL.
pub(super) fn device_hint(bytes: &[u8]) -> Option<String> {
    let output = String::from_utf8_lossy(bytes);
    let code = output
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
        .find(|w| {
            w.len() == 9
                && w.as_bytes()[4] == b'-'
                && w.bytes()
                    .enumerate()
                    .all(|(i, c)| i == 4 || c.is_ascii_uppercase() || c.is_ascii_digit())
        })?;
    let url = output
        .split_whitespace()
        .filter_map(|part| {
            let u = &part[part.find("https://")?..];
            let path = u
                .split(['?', '#', '\x1b'])
                .next()?
                .trim_end_matches(['.', ',', ')']);
            let host = [
                "https://accounts.x.ai/",
                "https://auth.x.ai/",
                "https://grok.com/",
            ]
            .into_iter()
            .find(|h| path.starts_with(h))?;
            let suffix = &path[host.len()..];
            if suffix.len() <= 80
                && suffix.contains("device")
                && suffix
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || matches!(c, b'-' | b'/'))
            {
                Some(path)
            } else {
                None
            }
        })
        .next();
    Some(url.map_or_else(|| code.to_string(), |page| format!("{code}  {page}")))
}
pub fn run_login(
    bin: &Path,
    dir: &Path,
    device: bool,
    cancel: &AtomicBool,
    progress: &Mutex<Option<String>>,
) -> Result<Login> {
    platform::private_dir(dir)?;
    let mut cmd = command(bin, dir)?;
    crate::network::configure(&mut cmd, "https://auth.x.ai")?;
    cmd.args([
        "login",
        if device { "--device-auth" } else { "--oauth" },
        "--leader-socket",
    ])
    .arg(dir.join("leader.sock"));
    // The CLI presents its own browser. Only the short-lived user code may cross
    // to the local login sheet, never the CLI log, confirmation URL or device secret.
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "无法启动 Grok 登录")?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    use std::os::fd::AsRawFd;
    for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无法读取 Grok 登录提示");
        }
    }
    let mut frames = [Vec::new(), Vec::new()];
    let started = std::time::Instant::now();
    let mut buf = [0_u8; 4096];
    let result = loop {
        if cancel.load(Ordering::Acquire) || started.elapsed().as_secs() > 300 {
            let _ = child.kill();
            let _ = child.wait();
            break Err("登录已取消或超时");
        }
        let outputs: [&mut dyn Read; 2] = [&mut stdout, &mut stderr];
        for (line, input) in frames.iter_mut().zip(outputs) {
            if let Ok(n) = input.read(&mut buf)
                && n > 0
                && device
            {
                line.extend_from_slice(&buf[..n]);
                if line.len() > 8192 {
                    line.drain(..line.len() - 8192);
                }
                if let Some(code) = device_hint(line) {
                    *progress.lock().unwrap() = Some(code)
                }
            }
        }
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break read(dir).and_then(|l| l.ok_or("未获取到登录")),
            Ok(Some(_)) => break Err("官方登录未完成，请重试"),
            Err(_) => break Err("无法检查登录"),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    *progress.lock().unwrap() = None;
    result
}
pub fn version(bin: &Path, dir: &Path) -> Option<String> {
    let out = command(bin, dir).ok()?.arg("--version").output().ok()?;
    String::from_utf8(out.stdout)
        .ok()?
        .split_whitespace()
        .find(|x| x.as_bytes().first().is_some_and(u8::is_ascii_digit) && x.len() < 32)
        .map(str::to_string)
}
pub fn observe(bin: &Path, dir: &Path) -> Option<(u64, u64)> {
    if !dir.join("leader.sock").exists() {
        return None;
    }
    let mut cmd = command(bin, dir).ok()?;
    let out = cmd
        .args(["leader", "info", "--json", "--leader-socket"])
        .arg(dir.join("leader.sock"))
        .output()
        .ok()?;
    let r: Value = serde_json::from_slice(&out.stdout).ok()?;
    let pid = r["pidLive"].as_u64()?;
    (r["classification"] == "Reachable"
        && r["info"]["pid"] == pid
        && r["info"]["socket_path"].as_str() == dir.join("leader.sock").to_str())
    .then(|| (pid, r["info"]["other_client_count"].as_u64().unwrap_or(0)))
}
