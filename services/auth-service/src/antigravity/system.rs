//! Everything Antigravity touches outside AuthBaton, behind one trait so tests use a fake: the
//! shared keychain item, the AuthBaton Vault, the official desktop language server's local RPC,
//! and private "isolated" copies of that language server.
//!
//! An isolated server is the desktop app's own binary run in a fresh HOME under the runtime folder,
//! under a sandbox that cannot run /usr/bin/security (so it falls back to its file token storage
//! and never reads or writes the real keychain) or /usr/bin/open (so it never opens a browser by
//! itself), and cannot write the real ~/.gemini or the desktop's app data. AuthBaton gives it one
//! account's sign-in as that file and talks to it over its local RPC; every request to Google is
//! the official binary's own (seen working 12-07: quota, sign-in link, a warm-up turn, and taking
//! another stored sign-in on `HasAuthToken`). It names the desktop's version as the desktop does:
//! without it Google answers every conversation "This version of Antigravity is no longer
//! supported" while quota still reads (seen 12-08). The folder is deleted when the server stops.
use super::login;
use crate::platform::{self, Platform, Result};
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
const BINARY: &str = "Antigravity.app/Contents/Resources/bin/language_server";
/// Where the language server sends its requests; the proxy is resolved for it.
const CLOUD_CODE: &str = "https://daily-cloudcode-pa.googleapis.com";
/// Where a language server without the keychain keeps a sign-in of the older kind, and a unified one.
const TOKEN_FILE: &str = ".gemini/jetski-standalone-oauth-token";
const UNIFIED_TOKEN_FILE: &str = ".gemini/jetski-standalone-oauth-token-unified";
const READY: Duration = Duration::from_secs(25);
/// Google refused the account's long-lived sign-in: only signing in again helps.
pub const EXPIRED: &str = "Antigravity 登录已失效";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub port: u16,
    pub csrf: String,
}

pub trait System: Send + Sync {
    /// The shared sign-in's raw keychain value; None when signed out.
    fn read_login(&self) -> Result<Option<Vec<u8>>>;
    /// Replaces it in place and reads it back.
    fn write_login(&self, raw: &[u8]) -> Result<()>;
    /// Deletes the shared sign-in: the desktop is signed out once it looks again.
    fn clear_login(&self) -> Result<()>;
    fn vault_read(&self, key: &str) -> Result<Option<Value>>;
    fn vault_write(&self, key: &str, value: &Value) -> Result<()>;
    fn vault_delete(&self, key: &str) -> Result<()>;
    /// The desktop app (and so its language server binary) is on this Mac.
    fn installed(&self) -> bool;
    /// An agy CLI is running: it keeps the sign-in it started with and writes it back on renewal.
    fn agy_running(&self) -> bool;
    /// The running desktop app's own language server.
    fn desktop(&self) -> Option<Endpoint>;
    fn call(&self, at: &Endpoint, method: &str, body: &Value, timeout: Duration) -> Result<Value>;
    /// A private language server, signed in as `credential` (none: signed out, to sign in).
    fn isolate(&self, credential: Option<&Value>) -> Result<Box<dyn Isolated>>;
}

pub trait Isolated: Send {
    fn endpoint(&self) -> Endpoint;
    /// Gives it another stored sign-in; it takes it on the next `HasAuthToken`.
    fn put(&mut self, credential: &Value) -> Result<()>;
    /// The sign-in it has stored (after signing in, or renewed).
    fn saved(&self) -> Result<Option<Value>>;
    /// Starts one short conversation on `model` (a warm-up); returns once it is queued.
    fn converse(&self, model: &str, prompt: &str) -> Result<()>;
}

pub struct Mac {
    pub platform: Platform,
    pub home: PathBuf,
    pub runs: PathBuf,
}

impl Mac {
    fn binary(&self) -> Option<PathBuf> {
        [
            PathBuf::from("/Applications"),
            self.home.join("Applications"),
        ]
        .into_iter()
        .map(|dir| dir.join(BINARY))
        .find(|path| path.is_file())
    }
}

impl System for Mac {
    fn read_login(&self) -> Result<Option<Vec<u8>>> {
        read_shared(&self.platform, login::SERVICE, &self.home)
    }
    fn write_login(&self, raw: &[u8]) -> Result<()> {
        write_shared(&self.platform, login::SERVICE, &self.home, raw)
    }
    fn clear_login(&self) -> Result<()> {
        clear_shared(&self.platform, login::SERVICE, &self.home)
    }
    fn vault_read(&self, key: &str) -> Result<Option<Value>> {
        self.platform.vault_read_optional(key)
    }
    fn vault_write(&self, key: &str, value: &Value) -> Result<()> {
        self.platform.vault_write(key, value)
    }
    fn vault_delete(&self, key: &str) -> Result<()> {
        self.platform.vault_delete(key)
    }
    fn installed(&self) -> bool {
        self.binary().is_some()
    }
    fn agy_running(&self) -> bool {
        platform::matching_pids(|path| path.ends_with(b"/agy")).is_none_or(|pids| !pids.is_empty())
    }
    fn desktop(&self) -> Option<Endpoint> {
        let dir = self.home.join(".gemini/antigravity/daemon");
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with("hub_") && name.ends_with(".json")) {
                continue;
            }
            let Ok(Some(info)) = platform::read_json(&entry.path()) else {
                continue;
            };
            let (Some(pid), Some(port), Some(csrf)) = (
                info["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
                info["httpPort"]
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok()),
                info["csrfToken"].as_str(),
            ) else {
                continue;
            };
            if official(pid) {
                return Some(Endpoint {
                    port,
                    csrf: csrf.into(),
                });
            }
        }
        None
    }
    fn call(&self, at: &Endpoint, method: &str, body: &Value, timeout: Duration) -> Result<Value> {
        rpc(at, method, body, timeout)
    }
    fn isolate(&self, credential: Option<&Value>) -> Result<Box<dyn Isolated>> {
        let binary = self.binary().ok_or("这台 Mac 上没有 Antigravity 桌面版")?;
        Ok(Box::new(Server::start(self, &binary, credential)?))
    }
}

/// Whether the current sign-in under `home` is the unified one.
fn unified_now(home: &Path) -> Result<bool> {
    home.join(login::UNIFIED_FLAG)
        .try_exists()
        .map_err(|_| "读不出 Antigravity 现在用的是哪一份登录")
}

fn set_unified(home: &Path, unified: bool) -> Result<()> {
    let flag = home.join(login::UNIFIED_FLAG);
    let done = if unified {
        platform::private_dir(&home.join(".gemini"))?;
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(flag)
            .map(drop)
    } else {
        match std::fs::remove_file(flag) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            done => done,
        }
    };
    done.map_err(|_| "改不了 Antigravity 现在用哪一份登录")
}

fn read_shared(platform: &Platform, service: &str, home: &Path) -> Result<Option<Vec<u8>>> {
    platform.native_read_raw(service, login::account(unified_now(home)?))
}

/// Stores a sign-in as Antigravity does: into the entry of its kind first, then the flag, so a
/// language server looking in between finds one of the two whole. A unified sign-in it takes over
/// from is deleted.
fn write_shared(platform: &Platform, service: &str, home: &Path, raw: &[u8]) -> Result<()> {
    let unified = login::unified(&login::decode(raw)?);
    platform.native_write_raw(service, login::account(unified), raw)?;
    let was = unified_now(home)?;
    set_unified(home, unified)?;
    if was && !unified {
        platform.native_delete_key(service, login::account(true))?;
    }
    Ok(())
}

/// Deletes both, the older kind first: with the flag gone it would be the current one.
fn clear_shared(platform: &Platform, service: &str, home: &Path) -> Result<()> {
    platform.native_delete_key(service, login::account(false))?;
    set_unified(home, false)?;
    platform.native_delete_key(service, login::account(true))
}

fn token_file(home: &Path, unified: bool) -> PathBuf {
    home.join(if unified {
        UNIFIED_TOKEN_FILE
    } else {
        TOKEN_FILE
    })
}

/// Gives a private server's home a sign-in as its file and makes it the current one.
fn put_file(home: &Path, credential: &Value) -> Result<()> {
    let unified = login::unified(credential);
    platform::write_json(&token_file(home, unified), credential)?;
    set_unified(home, unified)
}

/// The process is the desktop app's own language server (not a copy someone else started).
fn official(pid: i32) -> bool {
    let mut buffer = vec![0u8; 4096];
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if length <= 0 {
        return false;
    }
    let path = String::from_utf8_lossy(&buffer[..length as usize]).into_owned();
    path.ends_with(&format!("/{BINARY}"))
}

struct Server {
    child: Child,
    dir: PathBuf,
    home: PathBuf,
    binary: PathBuf,
    profile: String,
    endpoint: Endpoint,
}

impl Server {
    fn start(mac: &Mac, binary: &Path, credential: Option<&Value>) -> Result<Server> {
        platform::private_dir(&mac.runs)?;
        let dir = mac.runs.join(platform::random_id()?);
        let home = dir.join("home");
        platform::private_dir(&home.join(".gemini"))?;
        platform::private_dir(&dir.join("tmp"))?;
        let guard = Cleanup(dir.clone());
        if let Some(credential) = credential {
            put_file(&home, credential)?;
        }
        let profile = profile(&mac.home)?;
        let version = desktop_version(binary)?;
        let csrf = platform::random_id()?;
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command
            .arg("-p")
            .arg(&profile)
            .arg(binary)
            .args([
                "--standalone",
                "--override_ide_name",
                "antigravity",
                "--subclient_type",
                "hub",
                "--override_ide_version",
                &version,
                "--override_user_agent_name",
                "antigravity",
                "--https_server_port",
                "0",
                "--app_data_dir",
                "antigravity",
                "--api_server_url",
                "https://generativelanguage.googleapis.com",
                "--cloud_code_endpoint",
                CLOUD_CODE,
            ])
            .current_dir(&dir)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", SYSTEM_PATH)
            .env("TMPDIR", dir.join("tmp"))
            .env("ANTIGRAVITY_SERVER_CSRF_TOKEN", &csrf)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::network::configure(&mut command, CLOUD_CODE)?;
        command.env("NO_PROXY", "localhost,127.0.0.1,::1");
        command.env("no_proxy", "localhost,127.0.0.1,::1");
        let mut child = command
            .spawn()
            .map_err(|_| "无法启动 Antigravity 语言服务")?;
        let daemon = home.join(".gemini/antigravity/daemon");
        let deadline = Instant::now() + READY;
        let port = loop {
            if let Ok(Some(_)) = child.try_wait() {
                return Err("Antigravity 语言服务启动后马上退出了");
            }
            let found = std::fs::read_dir(&daemon).ok().and_then(|entries| {
                entries.flatten().find_map(|entry| {
                    let info = platform::read_json(&entry.path()).ok()??;
                    info["httpPort"]
                        .as_u64()
                        .and_then(|p| u16::try_from(p).ok())
                })
            });
            if let Some(port) = found {
                break port;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Antigravity 语言服务没有按时就绪");
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        std::mem::forget(guard);
        Ok(Server {
            child,
            dir,
            home,
            binary: binary.to_path_buf(),
            profile,
            endpoint: Endpoint { port, csrf },
        })
    }
}

impl Isolated for Server {
    fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }
    fn put(&mut self, credential: &Value) -> Result<()> {
        put_file(&self.home, credential)
    }
    fn saved(&self) -> Result<Option<Value>> {
        platform::read_json(&token_file(&self.home, unified_now(&self.home)?))
    }
    fn converse(&self, model: &str, prompt: &str) -> Result<()> {
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command
            .arg("-p")
            .arg(&self.profile)
            .arg(&self.binary)
            .args(["agentapi", "new-conversation"])
            .arg(format!("--model={model}"))
            .arg(prompt)
            .current_dir(&self.dir)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", SYSTEM_PATH)
            .env(
                "ANTIGRAVITY_LS_ADDRESS",
                format!("127.0.0.1:{}", self.endpoint.port),
            )
            .env("ANTIGRAVITY_CSRF_TOKEN", &self.endpoint.csrf)
            .env("NO_PROXY", "localhost,127.0.0.1,::1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| "无法发起预热对话")?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().map_err(|_| "无法发起预热对话")? {
                let mut out = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = stdout.read_to_string(&mut out);
                }
                return if status.success() && out.contains("conversationId") {
                    Ok(())
                } else {
                    Err("Antigravity 没有接受预热对话")
                };
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err("预热对话没有按时发出");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The version of the desktop app the binary came with (its CFBundleShortVersionString).
fn desktop_version(binary: &Path) -> Result<String> {
    let plist = binary
        .ancestors()
        .nth(3)
        .ok_or("找不到 Antigravity 桌面版的版本")?
        .join("Info.plist");
    let bytes = platform::pipe_command(
        Path::new("/usr/bin/plutil"),
        &[
            "-extract",
            "CFBundleShortVersionString",
            "raw",
            "-o",
            "-",
            plist.to_str().ok_or("找不到 Antigravity 桌面版的版本")?,
        ],
        &[],
        Duration::from_secs(3),
    )?;
    version_text(&bytes).ok_or("找不到 Antigravity 桌面版的版本")
}

fn version_text(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    let plain = !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.');
    plain.then(|| text.to_string())
}

/// The isolated server's sandbox: no keychain tool, no browser opener, no writes to the real
/// Antigravity folders.
fn profile(home: &Path) -> Result<String> {
    let quoted = |path: PathBuf| -> Result<String> {
        let text = path.to_str().ok_or("用户目录路径无效")?.to_string();
        if text.contains(['"', '\\', '\n']) {
            return Err("用户目录路径无效");
        }
        Ok(format!("\"{text}\""))
    };
    Ok(format!(
        "(version 1)(allow default)\
         (deny process-exec (literal \"/usr/bin/security\") (literal \"/usr/bin/open\"))\
         (deny file-write* (subpath {}) (subpath {}))",
        quoted(home.join(".gemini"))?,
        quoted(home.join("Library/Application Support/Antigravity"))?,
    ))
}

/// One Connect (JSON) call to a language server on this Mac.
pub fn rpc(at: &Endpoint, method: &str, body: &Value, timeout: Duration) -> Result<Value> {
    if !method.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("Antigravity 接口名无效");
    }
    let body = serde_json::to_vec(body).map_err(|_| "无法编码 Antigravity 请求")?;
    let address = SocketAddr::from(([127, 0, 0, 1], at.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
        .map_err(|_| "连不上 Antigravity 语言服务")?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let head = format!(
        "POST /exa.language_server_pb.LanguageServerService/{method} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Connect-Protocol-Version: 1\r\nx-codeium-csrf-token: {csrf}\r\n\
         Content-Length: {length}\r\nConnection: close\r\n\r\n",
        port = at.port,
        csrf = at.csrf,
        length = body.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(&body))
        .map_err(|_| "Antigravity 语言服务没有收下请求")?;
    let mut response = Vec::new();
    stream
        .take(4 * 1024 * 1024)
        .read_to_end(&mut response)
        .map_err(|_| "Antigravity 语言服务没有按时回应")?;
    let (status, payload) = parse_response(&response)?;
    let value: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload).map_err(|_| "Antigravity 语言服务回应格式无效")?
    };
    if status != 200 {
        return Err(match value["code"].as_str() {
            Some("unauthenticated") => EXPIRED,
            Some("resource_exhausted") => "Antigravity 额度用完或被限流",
            Some("unavailable") | Some("deadline_exceeded") => "Antigravity 服务暂时不可用",
            _ => "Antigravity 语言服务报错",
        });
    }
    Ok(value)
}

fn parse_response(bytes: &[u8]) -> Result<(u16, Vec<u8>)> {
    const BAD: &str = "Antigravity 语言服务回应格式无效";
    let split = bytes.windows(4).position(|w| w == b"\r\n\r\n").ok_or(BAD)?;
    let head = std::str::from_utf8(&bytes[..split]).map_err(|_| BAD)?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or(BAD)?;
    let chunked = lines.any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let mut body = bytes[split + 4..].to_vec();
    if chunked {
        let mut out = Vec::new();
        let mut rest = body.as_slice();
        loop {
            let end = rest.windows(2).position(|w| w == b"\r\n").ok_or(BAD)?;
            let size = usize::from_str_radix(
                std::str::from_utf8(&rest[..end])
                    .map_err(|_| BAD)?
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim(),
                16,
            )
            .map_err(|_| BAD)?;
            rest = &rest[end + 2..];
            if size == 0 {
                break;
            }
            if rest.len() < size + 2 {
                return Err(BAD);
            }
            out.extend_from_slice(&rest[..size]);
            rest = &rest[size + 2..];
        }
        body = out;
    }
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_and_chunked_responses() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n{\"hasToken\":1}";
        assert_eq!(
            parse_response(plain).unwrap(),
            (200, b"{\"hasToken\":1}".to_vec())
        );
        let chunked = b"HTTP/1.1 401 Unauthorized\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"cod\r\n9\r\ne\":\"x\"}  \r\n0\r\n\r\n";
        assert_eq!(
            parse_response(chunked).unwrap(),
            (401, b"{\"code\":\"x\"}  ".to_vec())
        );
        assert!(parse_response(b"garbage").is_err());
    }

    #[test]
    fn reads_the_desktop_version_plutil_prints() {
        assert_eq!(version_text(b"2.38.0\n").as_deref(), Some("2.38.0"));
        assert_eq!(version_text(b""), None);
        assert_eq!(version_text(b"2.38.0 --flag"), None);
    }

    #[test]
    fn the_sandbox_denies_the_keychain_tool_the_opener_and_the_real_folders() {
        let text = profile(Path::new("/Users/nova")).unwrap();
        assert!(text.contains("(literal \"/usr/bin/security\")"));
        assert!(text.contains("(literal \"/usr/bin/open\")"));
        assert!(text.contains("(subpath \"/Users/nova/.gemini\")"));
        assert!(text.contains("(subpath \"/Users/nova/Library/Application Support/Antigravity\")"));
        assert!(profile(Path::new("/Users/a\"b")).is_err());
    }

    fn sign_in(refresh: &str, unified: bool) -> Value {
        let mut made = login::record("ya29.synthetic", refresh, 1_796_652_000, "nova@example.com");
        if unified {
            made["unified"] = json!(true);
        }
        made
    }

    #[test]
    fn a_private_home_keeps_each_kind_of_sign_in_in_its_own_file() {
        let home =
            std::env::temp_dir().join(format!("ag-files-{}", platform::random_id().unwrap()));
        platform::private_dir(&home.join(".gemini")).unwrap();
        let current = || {
            platform::read_json(&token_file(&home, unified_now(&home).unwrap()))
                .unwrap()
                .unwrap()
        };
        let (older, unified) = (sign_in("1//older", false), sign_in("1//unified", true));
        put_file(&home, &unified).unwrap();
        assert!(home.join(login::UNIFIED_FLAG).is_file());
        assert!(!home.join(TOKEN_FILE).exists());
        assert_eq!(current(), unified);
        put_file(&home, &older).unwrap();
        assert!(!home.join(login::UNIFIED_FLAG).exists());
        assert_eq!(current(), older);
        put_file(&home, &unified).unwrap();
        assert_eq!(current(), unified);
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Run by hand: `cargo test --offline antigravity::system::tests::the_shared -- --ignored`.
    #[test]
    #[ignore = "writes synthetic items of a throwaway service to the login keychain, then deletes them"]
    fn the_shared_sign_in_follows_the_flag_between_the_two_entries() {
        let platform = Platform {
            helper: PathBuf::new(),
            recovery_wait: None,
            fixture_keychain: true,
        };
        let service = format!("authbaton-test-{}", platform::random_id().unwrap());
        let home = std::env::temp_dir().join(&service);
        let raw = |v: &Value| login::encode(v).unwrap().into_bytes();
        let entry = |unified| {
            platform
                .native_read_raw(&service, login::account(unified))
                .unwrap()
        };
        let read = || read_shared(&platform, &service, &home).unwrap();
        let write = |v: &Value| write_shared(&platform, &service, &home, &raw(v)).unwrap();
        let (older, unified) = (sign_in("1//older", false), sign_in("1//unified", true));

        assert_eq!(read(), None);
        write(&older);
        assert_eq!((read(), entry(true)), (Some(raw(&older)), None));
        // The desktop signs in with the unified kind: its entry, its flag, the older one left there.
        write(&unified);
        assert_eq!(read(), Some(raw(&unified)));
        assert_eq!(entry(false), Some(raw(&older)));
        // Back to an account of the older kind: the unified one is gone, as Antigravity leaves it.
        write(&older);
        assert_eq!((read(), entry(true)), (Some(raw(&older)), None));
        write(&unified);
        clear_shared(&platform, &service, &home).unwrap();
        assert_eq!((read(), entry(false), entry(true)), (None, None, None));
        assert!(!home.join(login::UNIFIED_FLAG).exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Run by hand: `cargo test --offline antigravity::system::tests::a_private -- --ignored`.
    #[test]
    #[ignore = "starts the installed Antigravity language server signed out, in a temporary folder"]
    fn a_private_server_starts_signed_out_answers_and_leaves_nothing() {
        // A space in the path, as in Application Support.
        let root =
            std::env::temp_dir().join(format!("ag smoke {}", platform::random_id().unwrap()));
        let mac = Mac {
            platform: Platform {
                helper: PathBuf::new(),
                recovery_wait: None,
                // Skips the helper's lock check; the read below is the real keychain's.
                fixture_keychain: true,
            },
            home: PathBuf::from(std::env::var_os("HOME").unwrap()),
            runs: root.join("runs"),
        };
        assert!(mac.installed(), "Antigravity is not installed");
        assert!(desktop_version(&mac.binary().unwrap()).is_ok());
        let server = mac.isolate(None).unwrap();
        let at = server.endpoint();
        rpc(&at, "HasAuthToken", &json!({}), Duration::from_secs(10)).unwrap();
        assert_eq!(
            rpc(&at, "GetUserStatus", &json!({}), Duration::from_secs(10))
                .ok()
                .and_then(|s| s.pointer("/userStatus/email").cloned()),
            None,
            "signed out"
        );
        assert!(server.saved().unwrap().is_none());
        drop(server);
        assert_eq!(std::fs::read_dir(root.join("runs")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
        // Read only: the shared sign-in decodes and names its account.
        let signed = mac
            .read_login()
            .unwrap()
            .map(|raw| login::email(&login::decode(&raw).unwrap()).unwrap());
        // The desktop's own server, when it runs, answers as the shared sign-in (a local read).
        if let (Some(at), Some(email)) = (mac.desktop(), signed) {
            let status = rpc(&at, "GetUserStatus", &json!({}), Duration::from_secs(10)).unwrap();
            assert_eq!(
                status
                    .pointer("/userStatus/email")
                    .and_then(Value::as_str)
                    .map(str::to_ascii_lowercase),
                Some(email)
            );
        }
    }

    #[test]
    fn only_plain_method_names_are_called() {
        let at = Endpoint {
            port: 1,
            csrf: "c".into(),
        };
        assert!(rpc(&at, "../x", &json!({}), Duration::from_secs(1)).is_err());
    }
}
