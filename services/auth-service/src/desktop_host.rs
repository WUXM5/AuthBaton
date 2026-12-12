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
pub(super) const CLI: &str =
    "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex";
const REPL: &str = "/Applications/ChatGPT.app/Contents/Resources/cua_node/bin/node_repl";
const STATE: &str = "desktop-server.json";
pub const MISSING: &str = "尚未连接专用服务，请等任务结束后重新打开 Codex 桌面";
const FAILED: &str = "无法启动 Codex 专用桌面服务";
const DIRECTORY: &str = "/private/tmp/authbaton-";

#[derive(Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub desktop: u32,
    pub server: u32,
    supervisor: u32,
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
// A desktop launched here remains ours if its backend goes away. Automatic
// recovery must not restart a live workspace in that case.
pub fn known_desktop(root: &Path, pid: u32) -> bool {
    platform::read_json(&root.join(STATE))
        .ok()
        .flatten()
        .is_some_and(|v| v["desktop"] == pid)
}
impl Endpoint {
    fn path(&self) -> PathBuf {
        PathBuf::from(format!("{DIRECTORY}{}/app.sock", self.nonce))
    }
    pub fn load(root: &Path) -> Option<Self> {
        let value = platform::read_json(&root.join(STATE)).ok()??;
        let ep: Self = serde_json::from_value(value).ok()?;
        ep.valid().then_some(ep)
    }
    fn valid(&self) -> bool {
        self.nonce.len() == 32
            && self.nonce.bytes().all(|b| b.is_ascii_hexdigit())
            && self.supervisor>1
            // SAFETY: signal 0 checks that the supervisor still exists.
            && unsafe {libc::kill(self.supervisor as i32,0)}==0
            && executable(self.desktop, DESKTOP)
            && executable(self.server, CLI)
            && socket_meta(&self.path())
                .is_some_and(|s| s.dev() == self.device && s.ino() == self.inode)
    }
    pub fn live(&self) -> bool {
        if !self.valid() {
            return false;
        }
        let Ok(address) = fs::read_link(self.path()) else {
            return false;
        };
        let Ok(path) = std::ffi::CString::new(address.as_os_str().as_encoded_bytes()) else {
            return false;
        };
        // SAFETY: both process IDs are checked above. The string is live
        // through the call and is never retained by the inspector.
        unsafe { am_desktop_peer(self.desktop as i32, self.server as i32, path.as_ptr()) }
    }
    pub fn connect(&self) -> Result<UnixStream> {
        if !self.live() {
            return Err(MISSING);
        }
        let socket = UnixStream::connect(self.path()).map_err(|_| MISSING)?;
        if local_pid(&socket)? != self.server || !self.valid() {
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
pub fn start(root: &Path) -> Result<()> {
    let mut host = Command::new(std::env::current_exe().map_err(|_| FAILED)?);
    host.env_clear()
        .arg("desktop-host")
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
    if !ep.live() {
        return Err(FAILED);
    }
    platform::write_json(&root.join(STATE), &serde_json::to_value(ep).unwrap())
}

unsafe extern "C" {
    fn am_desktop_peer(
        desktop: libc::pid_t,
        server: libc::pid_t,
        path: *const libc::c_char,
    ) -> bool;
}

fn local_pid(stream: &UnixStream) -> Result<u32> {
    platform::same_user(stream).map_err(|_| MISSING)?;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of_val(&pid) as libc::socklen_t;
    // SAFETY: both out-parameters have the required size and alignment.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        )
    };
    if rc != 0 || pid <= 1 {
        return Err(MISSING);
    }
    Ok(pid as u32)
}

pub fn supervise(home: &Path, codex: &Path) -> Result<()> {
    let app = installed()?;
    if crate::desktop::desktop_running()? {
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
            let open = open_desktop(app, &socket);
            if !matches!(
                platform::pipe_status_of(open, &[], Duration::from_secs(15), None),
                Ok((Some(0), _))
            ) {
                return Err(FAILED);
            }
            let deadline = Instant::now() + Duration::from_secs(60);
            let ep = loop {
                if Instant::now() >= deadline || server.try_wait().map_err(|_| FAILED)?.is_some() {
                    return Err(FAILED);
                }
                if let Some((desktop, _)) = crate::desktop::desktop_process()? {
                    let ep = Endpoint {
                        desktop,
                        server: server.id(),
                        supervisor: std::process::id(),
                        nonce: nonce.clone(),
                        device: meta.dev(),
                        inode: meta.ino(),
                    };
                    if ep.live() {
                        break ep;
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            let _ = writeln!(
                std::io::stdout().lock(),
                "{}",
                serde_json::to_string(&ep).unwrap()
            );
            while executable(ep.desktop, DESKTOP)
                && server.try_wait().map_err(|_| FAILED)?.is_none()
            {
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
