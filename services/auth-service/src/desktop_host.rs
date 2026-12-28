//! One app-server per desktop lifetime. A transient launchd job gives Codex
//! its own macOS privacy identity without registering a second Dock app.
use crate::desktop::open_desktop;
use crate::platform::{self, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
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
// The bundle's Spot is a link to this program.
pub(super) const DOT: &str =
    "/Applications/ChatGPT.app/Contents/Resources/Spot.app/Contents/MacOS/ChatGPT Dot";
const REPL: &str = "/Applications/ChatGPT.app/Contents/Resources/cua_node/bin/node_repl";
const STATE: &str = "desktop-server.json";
pub const MISSING: &str = "尚未连接专用服务，请等任务结束后重新打开 Codex 桌面";
const FAILED: &str = "无法启动 Codex 专用桌面服务";
const SERVER_EXITED: &str = "Codex 专用桌面服务启动后退出了";
const NOT_CONNECTED: &str = "ChatGPT 打开了，但 60 秒内没有连上专用服务，请再重新打开一次";
const DIRECTORY: &str = "/private/tmp/authbaton-";
const INPUT: &str = "launchd.stdin";
const PLIST: &str = "server.plist";
const HOST_ENV: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "LANG",
    "PATH",
    "CODEX_HOME",
];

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
// An unreadable process list counts as running.
#[cfg_attr(test, allow(dead_code))]
pub fn dot_running() -> bool {
    platform::matching_pids(|path| path == DOT.as_bytes()).is_none_or(|pids| !pids.is_empty())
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
pub fn known_desktop(root: &Path, instance: crate::desktop::DesktopInstance) -> bool {
    let state = root.join(STATE);
    if fs::metadata(&state)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t < instance.started)
    {
        return false;
    }
    platform::read_json(&state)
        .ok()
        .flatten()
        .is_some_and(|v| v["desktop"] == instance.pid)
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
            && self.supervisor > 1
            // SAFETY: signal 0 checks that the supervisor still exists.
            && unsafe { libc::kill(self.supervisor as i32, 0) } == 0
            && executable(self.desktop, DESKTOP)
            && fs::symlink_metadata(self.path().with_file_name(INPUT))
                .is_ok_and(|input| is_server(self.server, &input))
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

fn server_job(
    label: &str,
    home: &Path,
    codex: &Path,
    socket: &Path,
    proxy: Vec<(String, String)>,
) -> Result<serde_json::Value> {
    let mut env: std::collections::BTreeMap<_, _> = HOST_ENV
        .iter()
        .filter_map(|&key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
        .collect();
    env.extend(proxy);
    let home = home.to_str().ok_or(FAILED)?;
    let codex = codex.to_str().ok_or(FAILED)?;
    // Opening the APPL bundle adds a Dock item even with open -gj. Spawning
    // the binary as our own child attributes its Apple Events to AuthBaton.
    Ok(serde_json::json!({
        "Label": label,
        "RunAtLoad": true,
        "LaunchOnlyOnce": true,
        "ProcessType": "Interactive",
        "WorkingDirectory": home,
        "StandardInPath": socket.with_file_name(INPUT),
        "EnvironmentVariables": env,
        "ProgramArguments": [
            CLI, "-c", "features.code_mode_host=true", "app-server", "--listen",
            format!("unix://{}", socket.display()),
            "-c", "plugins.codex-app-tools@openai-bundled.mcp_servers.codex_app.enabled=true",
            "--plugin-mcp-launch-cwd", "unified-computer-use@openai-bundled", "cua_repl", codex,
            "--mcp-launch-cwd", "node_repl", REPL, codex,
            "--mcp-launch-cwd", "artifact_session", REPL, codex
        ]
    }))
}

// Only the host that registered a fresh label owns it. Reconnecting to a
// desktop never reconstructs a service target from desktop-server.json.
struct Job(String);
impl Job {
    fn start(nonce: &str, home: &Path, codex: &Path, socket: &Path) -> Result<Self> {
        let label = format!("io.github.wuxm5.authbaton.codex.{nonce}");
        // SAFETY: geteuid has no preconditions.
        let domain = format!("gui/{}", unsafe { libc::geteuid() });
        let proxy = crate::network::environment("https://chatgpt.com/backend-api/")?;
        let spec = server_job(&label, home, codex, socket, proxy)?;
        let bytes = platform::pipe_command(
            Path::new("/usr/bin/plutil"),
            &["-convert", "binary1", "-o", "-", "-"],
            &serde_json::to_vec(&spec).map_err(|_| FAILED)?,
            Duration::from_secs(3),
        )
        .map_err(|_| FAILED)?;
        let path = socket.with_file_name(PLIST);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(|_| FAILED)?;
        let mut bootstrap = Command::new("/bin/launchctl");
        bootstrap.args(["bootstrap", &domain]).arg(&path);
        let status = platform::pipe_status_of(bootstrap, &[], Duration::from_secs(10), None);
        let _ = fs::remove_file(&path);
        let target = format!("{domain}/{label}");
        match status {
            Ok((Some(0), _)) => Ok(Self(target)),
            Ok((Some(_), _)) => Err(FAILED),
            _ => {
                // The registrar may have accepted the job before timing out.
                drop(Self(target));
                Err(FAILED)
            }
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        // LaunchOnlyOnce already unloads a server that exited on its own.
        let _ = platform::pipe_command(
            Path::new("/bin/launchctl"),
            &["bootout", &self.0],
            &[],
            Duration::from_secs(5),
        );
    }
}

fn is_server(pid: u32, input: &fs::Metadata) -> bool {
    input.is_file()
        && input.uid() == unsafe { libc::geteuid() }
        && input.mode() & 0o777 == 0o600
        && executable(pid, CLI)
        // SAFETY: only scalar values are passed to the process inspector.
        && unsafe { am_desktop_instance(pid as i32, input.dev() as u32, input.ino()) }
}

struct Server {
    pid: u32,
    input: fs::Metadata,
    _job: Job,
}
impl Server {
    fn launch(
        nonce: &str,
        home: &Path,
        codex: &Path,
        socket: &Path,
        deadline: Instant,
    ) -> Result<Self> {
        let path = socket.with_file_name(INPUT);
        let input = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|f| f.metadata())
            .map_err(|_| FAILED)?;
        let path =
            std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| FAILED)?;
        let job = Job::start(nonce, home, codex, socket)?;
        loop {
            // SAFETY: path is a live, NUL-terminated pathname for this launch.
            let pid =
                unsafe { am_desktop_find_instance(path.as_ptr(), input.dev() as u32, input.ino()) };
            if pid > 1 && is_server(pid as u32, &input) {
                return Ok(Self {
                    pid: pid as u32,
                    input,
                    _job: job,
                });
            }
            if Instant::now() >= deadline {
                return Err(FAILED);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn alive(&self) -> bool {
        is_server(self.pid, &self.input)
    }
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
    for name in HOST_ENV {
        if let Some(value) = std::env::var_os(name) {
            host.env(name, value);
        }
    }
    let mut child = host.spawn().map_err(|_| FAILED)?;
    let output = child.stdout.take().ok_or(FAILED)?;
    let (send, received) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        if BufReader::new(output).read_line(&mut line).is_ok() {
            let _ = send.send(outcome(&line));
        }
        drop(send);
        let _ = child.wait();
    });
    let ep = received
        .recv_timeout(Duration::from_secs(100))
        .map_err(|_| FAILED)??;
    if !ep.live() {
        return Err(FAILED);
    }
    platform::write_json(&root.join(STATE), &serde_json::to_value(ep).unwrap())
}

// The host's one line: the session, or which of the known reasons ended the start.
fn outcome(line: &str) -> Result<Endpoint> {
    serde_json::from_str(line).map_err(|_| {
        [SERVER_EXITED, NOT_CONNECTED]
            .into_iter()
            .find(|reason| *reason == line.trim_end())
            .unwrap_or(FAILED)
    })
}

// Waits for the desktop just opened to connect. While it starts it spawns its helpers, and each
// one has the desktop's own path until its program replaces it: a scan that then sees two
// desktops, or loses one, says nothing about the start and is made again.
fn wait_for_desktop(
    deadline: Instant,
    alive: impl Fn() -> bool,
    find: impl Fn() -> Result<crate::desktop::DesktopProcess>,
    connected: impl Fn(u32) -> Option<Endpoint>,
) -> Result<Endpoint> {
    loop {
        if !alive() {
            return Err(SERVER_EXITED);
        }
        if let Ok(Some(instance)) = find()
            && let Some(ep) = connected(instance.pid)
        {
            return Ok(ep);
        }
        if Instant::now() >= deadline {
            return Err(NOT_CONNECTED);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

unsafe extern "C" {
    fn am_desktop_instance(pid: libc::pid_t, device: u32, inode: u64) -> bool;
    fn am_desktop_find_instance(path: *const libc::c_char, device: u32, inode: u64) -> libc::pid_t;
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
        let deadline = Instant::now() + Duration::from_secs(15);
        let server = Server::launch(&nonce, home, codex, &socket, deadline)?;
        while socket_meta(&socket).is_none() {
            if Instant::now() >= deadline || !server.alive() {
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
        let ep = wait_for_desktop(
            Instant::now() + Duration::from_secs(60),
            || server.alive(),
            || crate::desktop::desktop_process(None),
            |desktop| {
                let ep = Endpoint {
                    desktop,
                    server: server.pid,
                    supervisor: std::process::id(),
                    nonce: nonce.clone(),
                    device: meta.dev(),
                    inode: meta.ino(),
                };
                ep.live().then_some(ep)
            },
        )?;
        let _ = writeln!(
            std::io::stdout().lock(),
            "{}",
            serde_json::to_string(&ep).unwrap()
        );
        while executable(ep.desktop, DESKTOP) && server.alive() {
            std::thread::sleep(Duration::from_millis(400));
        }
        Ok(())
    })();
    let _ = fs::remove_file(socket);
    let _ = fs::remove_file(dir.join(PLIST));
    let _ = fs::remove_file(dir.join(INPUT));
    let _ = fs::remove_dir(&dir);
    if let Err(reason) = run {
        let _ = writeln!(std::io::stdout().lock(), "{reason}");
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(desktop: u32) -> Endpoint {
        Endpoint {
            desktop,
            server: 2,
            supervisor: 3,
            nonce: "0".repeat(32),
            device: 4,
            inode: 5,
        }
    }

    #[test]
    fn an_unclear_scan_while_the_desktop_starts_does_not_end_the_wait() {
        use std::cell::Cell;
        let later = || Instant::now() + Duration::from_secs(30);
        let instance = crate::desktop::DesktopInstance {
            pid: 42,
            started: std::time::SystemTime::now(),
        };
        // Not there yet, two processes with the desktop's path, then the desktop, first without
        // its connection.
        let scans = Cell::new(0);
        let find = || {
            scans.set(scans.get() + 1);
            match scans.get() {
                1 => Ok(None),
                2 => Err("无法检查桌面进程"),
                _ => Ok(Some(instance)),
            }
        };
        let connected = |pid| (scans.get() >= 4).then(|| endpoint(pid));
        let ep = wait_for_desktop(later(), || true, find, connected).unwrap();
        assert_eq!((ep.desktop, scans.get()), (42, 4));
        // A server that exits, or a desktop that never connects, still ends it, each with its reason.
        let unclear = || Err("无法检查桌面进程");
        assert_eq!(
            wait_for_desktop(later(), || false, unclear, |_| None).err(),
            Some(SERVER_EXITED)
        );
        assert_eq!(
            wait_for_desktop(Instant::now(), || true, unclear, |_| None).err(),
            Some(NOT_CONNECTED)
        );
    }

    #[test]
    fn the_hosts_line_is_the_session_or_a_known_reason() {
        let line = format!("{}\n", serde_json::to_string(&endpoint(42)).unwrap());
        assert_eq!(outcome(&line).unwrap().desktop, 42);
        for reason in [SERVER_EXITED, NOT_CONNECTED, FAILED] {
            assert_eq!(outcome(&format!("{reason}\n")).err(), Some(reason));
        }
        assert_eq!(outcome("").err(), Some(FAILED));
        assert_eq!(outcome("anything else\n").err(), Some(FAILED));
    }

    #[test]
    fn launchd_runs_the_bundled_binary_once_on_the_private_transport() {
        let home = Path::new("/Users/test user");
        let codex = home.join(".codex");
        let socket = Path::new("/private/tmp/session/app.sock");
        let proxy = vec![("https_proxy".into(), "http://127.0.0.1:3128".into())];
        let spec = server_job("test.session", home, &codex, socket, proxy).unwrap();
        assert_eq!(spec["Label"], "test.session");
        assert_eq!(spec["RunAtLoad"], true);
        assert_eq!(spec["LaunchOnlyOnce"], true);
        assert!(spec.get("KeepAlive").is_none());
        assert_eq!(spec["WorkingDirectory"], "/Users/test user");
        assert_eq!(spec["StandardInPath"], "/private/tmp/session/launchd.stdin");
        assert_eq!(
            spec["EnvironmentVariables"]["https_proxy"],
            "http://127.0.0.1:3128"
        );
        let args: Vec<_> = spec["ProgramArguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        assert_eq!(args[0], CLI);
        assert!(args.windows(3).any(|w| w
            == [
                "app-server",
                "--listen",
                "unix:///private/tmp/session/app.sock"
            ]));
        assert_eq!(
            args.iter()
                .filter(|a| **a == codex.to_str().unwrap())
                .count(),
            3
        );
    }
}
