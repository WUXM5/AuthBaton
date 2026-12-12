//! One app-server per desktop lifetime. The host survives an AuthBaton update,
//! but owns only the child it started and never adopts another user's daemon.
use crate::desktop::open_desktop;
use crate::platform::{self, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    net::UnixStream,
    process::CommandExt,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const APP: &str = "/Applications/ChatGPT.app";
pub const DESKTOP: &str = "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT";
const CLI: &str =
    "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex";
const REPL: &str = "/Applications/ChatGPT.app/Contents/Resources/cua_node/bin/node_repl";
const STATE: &str = "desktop-server.json";
pub const MISSING: &str = "未连接专用桌面服务，请在任务结束后以调试模式重新打开";
const FAILED: &str = "无法启动 Codex 专用桌面服务";
const DIRECTORY: &str = "/private/tmp/authbaton-";

#[derive(Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub desktop: u32,
    pub server: u32,
    port: u16,
    nonce: String,
    device: u64,
    inode: u64,
}

pub fn executable(pid: u32, path: &str) -> bool {
    let mut bytes = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is valid for the supplied length.
    let n =
        unsafe { libc::proc_pidpath(pid as i32, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    n > 0 && bytes[..n as usize] == *path.as_bytes()
}
fn socket_meta(path: &Path) -> Option<fs::Metadata> {
    use sha2::{Digest, Sha256};
    let dir = fs::symlink_metadata(path.parent()?).ok()?;
    let alias = fs::symlink_metadata(path).ok()?;
    let uid = unsafe { libc::geteuid() };
    // The bundled CLI always publishes a link to its private, path-hashed
    // macOS listener, even for short custom socket names.
    let runtime = PathBuf::from(format!("/private/tmp/codex-daemon-{uid}"));
    let actual = runtime.join(format!(
        "{:x}",
        Sha256::digest(path.as_os_str().as_encoded_bytes())
    ));
    if !alias.is_symlink() || alias.uid() != uid || fs::read_link(path).ok()? != actual {
        return None;
    }
    let parent = fs::symlink_metadata(&runtime).ok()?;
    let sock = fs::symlink_metadata(actual).ok()?;
    (dir.is_dir()
        && dir.uid() == uid
        && dir.mode() & 0o777 == 0o700
        && parent.is_dir()
        && parent.uid() == uid
        && parent.mode() & 0o777 == 0o700
        && sock.file_type().is_socket()
        && sock.uid() == uid
        && sock.mode() & 0o777 == 0o600)
        .then_some(sock)
}
impl Endpoint {
    fn path(&self) -> PathBuf {
        PathBuf::from(format!("{DIRECTORY}{}/app.sock", self.nonce))
    }
    pub fn load(root: &Path, port: u16) -> Option<Self> {
        let value = platform::read_json(&root.join(STATE)).ok()??;
        let ep: Self = serde_json::from_value(value).ok()?;
        (ep.port == port && ep.live()).then_some(ep)
    }
    pub fn live(&self) -> bool {
        self.nonce.len() == 32
            && self.nonce.bytes().all(|b| b.is_ascii_hexdigit())
            && executable(self.desktop, DESKTOP)
            && executable(self.server, CLI)
            && socket_meta(&self.path())
                .is_some_and(|s| s.dev() == self.device && s.ino() == self.inode)
    }
    pub fn connect(&self) -> Result<UnixStream> {
        if !self.live() {
            return Err(MISSING);
        }
        let socket = UnixStream::connect(self.path()).map_err(|_| MISSING)?;
        platform::same_user(&socket).map_err(|_| MISSING)?;
        let mut pid: libc::pid_t = 0;
        let mut size = std::mem::size_of_val(&pid) as libc::socklen_t;
        // SAFETY: both out-parameters point to initialized values of the required size.
        let rc = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&mut pid as *mut libc::pid_t).cast(),
                &mut size,
            )
        };
        if rc != 0 || pid as u32 != self.server || !self.live() {
            return Err(MISSING);
        }
        Ok(socket)
    }
}

pub fn installed() -> Result<&'static str> {
    if !Path::new(DESKTOP).is_file() || !Path::new(CLI).is_file() || !Path::new(REPL).is_file() {
        return Err("请安装包含 Codex CLI 和桌面工具的当前版 ChatGPT 桌面");
    }
    Ok(APP)
}

fn server_command(home: &Path, codex: &Path, socket: &Path) -> Command {
    let mut cmd = Command::new(CLI);
    cmd.current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-c",
            "features.code_mode_host=true",
            "app-server",
            "--listen",
        ])
        .arg(format!("unix://{}", socket.display()))
        .args([
            "-c",
            "plugins.codex-app-tools@openai-bundled.mcp_servers.codex_app.enabled=true",
            "--plugin-mcp-launch-cwd",
            "unified-computer-use@openai-bundled",
            "cua_repl",
        ])
        .arg(codex);
    for name in ["node_repl", "artifact_session"] {
        cmd.args(["--mcp-launch-cwd", name, REPL]).arg(codex);
    }
    cmd
}

// The session is published only after both processes exist. The descriptor
// contains process/socket identities only. No token or account is persisted.
pub fn start(root: &Path, port: u16) -> Result<()> {
    let mut host = Command::new(std::env::current_exe().map_err(|_| FAILED)?);
    host.env_clear()
        .arg("desktop-host")
        .arg(port.to_string())
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TMPDIR",
        "LANG",
        "PATH",
        "CODEX_HOME",
    ] {
        if let Some(value) = std::env::var_os(name) {
            host.env(name, value);
        }
    }
    let mut child = host.spawn().map_err(|_| FAILED)?;
    let output = child.stdout.take().ok_or(FAILED)?;
    let (send, received) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        if BufReader::new(output).read_line(&mut line).is_ok()
            && let Ok(endpoint) = serde_json::from_str::<Endpoint>(&line)
        {
            let _ = send.send(endpoint);
        }
        drop(send);
        let _ = child.wait();
    });
    let ep = received
        .recv_timeout(Duration::from_secs(95))
        .map_err(|_| FAILED)?;
    if ep.port != port || !ep.live() {
        return Err(FAILED);
    }
    platform::write_json(&root.join(STATE), &serde_json::to_value(ep).unwrap())
}

pub fn main_pid(port: u16) -> Option<u32> {
    let out = Command::new("/bin/ps")
        .args(["-axo", "pid=,args="])
        .output()
        .ok()?;
    let flag = format!("--remote-debugging-port={port}");
    let listing = String::from_utf8_lossy(&out.stdout);
    let mut pids = listing.lines().filter_map(|row| {
        let mut cols = row.split_whitespace();
        let pid = cols.next()?.parse().ok()?;
        (cols.next()? == DESKTOP && cols.any(|arg| arg == flag)).then_some(pid)
    });
    let pid = pids.next()?;
    (pids.next().is_none() && executable(pid, DESKTOP)).then_some(pid)
}

pub fn supervise(home: &Path, codex: &Path, port: u16) -> Result<()> {
    let app = installed()?;
    if port < 1024 || crate::desktop::desktop_running()? {
        return Err(FAILED);
    }
    let nonce = platform::random_id()?;
    let dir = PathBuf::from(format!("{DIRECTORY}{nonce}"));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| FAILED)?;
    let socket = dir.join("app.sock");
    let run = (|| {
        let mut command = server_command(home, codex, &socket);
        crate::network::configure(&mut command, "https://chatgpt.com/backend-api/")?;
        let mut server = command.spawn().map_err(|_| FAILED)?;
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(15);
            while socket_meta(&socket).is_none() {
                if Instant::now() >= deadline || server.try_wait().map_err(|_| FAILED)?.is_some() {
                    return Err(FAILED);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let meta = socket_meta(&socket).ok_or(FAILED)?;
            let open = open_desktop(app, port, &socket);
            if !matches!(
                platform::pipe_status_of(open, &[], Duration::from_secs(15), None),
                Ok((Some(0), _))
            ) {
                return Err(FAILED);
            }
            let deadline = Instant::now() + Duration::from_secs(60);
            let desktop = loop {
                if let Some(pid) = main_pid(port) {
                    break pid;
                }
                if Instant::now() >= deadline || server.try_wait().map_err(|_| FAILED)?.is_some() {
                    return Err(FAILED);
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            let ep = Endpoint {
                desktop,
                server: server.id(),
                port,
                nonce,
                device: meta.dev(),
                inode: meta.ino(),
            };
            if !ep.live() {
                return Err(FAILED);
            }
            // A disconnected parent must never take down a running desktop.
            let _ = writeln!(
                std::io::stdout().lock(),
                "{}",
                serde_json::to_string(&ep).unwrap()
            );
            while executable(desktop, DESKTOP) && server.try_wait().map_err(|_| FAILED)?.is_none() {
                std::thread::sleep(Duration::from_millis(400));
            }
            Ok(())
        })();
        if server.try_wait().is_ok_and(|s| s.is_none()) {
            // SAFETY: this is our un-reaped child, never a PID loaded from disk.
            unsafe {
                libc::kill(server.id() as i32, libc::SIGTERM);
            }
            let _ = server.wait();
        }
        result
    })();
    let _ = fs::remove_file(socket);
    let _ = fs::remove_dir(&dir);
    run
}
