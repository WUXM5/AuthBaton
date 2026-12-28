use crate::credentials::{Bundle, claims};
use crate::platform::Result;
use crate::{desktop_host, desktop_link};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub selected: Option<String>,
}

#[derive(Clone)]
pub struct Client {
    peer: Option<desktop_link::Peer>,
    #[cfg(test)]
    helper: Option<PathBuf>,
}
impl Client {
    pub fn call(&self, operation: &'static str, params: Value) -> Result<Value> {
        let value = self.raw(operation, params)?;
        if value["ok"] == true {
            Ok(value)
        } else {
            Err(error_message(value["code"].as_str()))
        }
    }
    pub fn raw(&self, operation: &'static str, params: Value) -> Result<Value> {
        #[cfg(test)]
        if let Some(helper) = &self.helper {
            let input = json!({"operation":operation,"params":params});
            let data = crate::platform::pipe_command(
                helper,
                &[],
                &serde_json::to_vec(&input).unwrap(),
                Duration::from_secs(25),
            )?;
            return serde_json::from_slice(&data).map_err(|_| "测试响应无效");
        }
        match &self.peer {
            Some(peer) => Ok(peer.execute(operation, params)),
            None => Ok(
                json!({"ok":false,"code":if desktop_running()?{"shared_server_missing"}else{"desktop_closed"}}),
            ),
        }
    }
}
/// The same read-only request a quota read makes; only a 401 means OpenAI refused the access.
#[cfg(not(test))]
fn access_status(bundle: &Bundle) -> Option<u16> {
    let access = crate::codex_api::Access::from_bundle(bundle).ok()?;
    crate::codex_api::http(&access, &crate::codex_api::Request::Usage)
        .ok()
        .map(|r| r.status)
}
pub const STILL_REFUSED: &str = "云端换来的 Access 也被 OpenAI 拒绝了，请重新登录这个号";
pub const UNCONFIRMED: &str = "桌面尚未确认切换结果";
pub const INCOMPATIBLE: &str = "当前 Codex 桌面服务接口不兼容，请更新 AuthBaton";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionIssue {
    Closed,
    Reopen,
    Incompatible,
    Service,
    Other,
}

impl ConnectionIssue {
    pub fn from_code(code: Option<&str>) -> Self {
        match code {
            Some("desktop_closed") => Self::Closed,
            Some("shared_server_missing") => Self::Reopen,
            Some("protocol_incompatible") => Self::Incompatible,
            Some(
                "rpc_failed"
                | "rpc_timeout"
                | "rpc_delivery_failed"
                | "account_unauthorized"
                | "unsupported_auth",
            ) => Self::Service,
            _ => Self::Other,
        }
    }
}
pub fn error_message(code: Option<&str>) -> &'static str {
    match code {
        Some("login_unconfirmed") => UNCONFIRMED,
        Some("account_unauthorized") => "OpenAI 拒绝了这个号的 Access",
        Some("desktop_closed") => "Codex 桌面未打开，请从这里打开桌面",
        Some("shared_server_missing") => desktop_host::MISSING,
        Some("protocol_incompatible") => INCOMPATIBLE,
        Some("rpc_timeout") => "Codex 桌面服务响应超时，请稍后重试",
        Some("rpc_delivery_failed") => "桌面服务连接中断，正在重新连接",
        Some("rpc_failed") => "Codex 桌面服务返回了错误，请查看桌面登录状态",
        Some("unsupported_auth") => "桌面尚无可用的 ChatGPT 订阅登录，请在 Codex 中确认登录状态",
        Some("task_probe_failed") => "无法确认桌面任务状态；切换尚未开始，请稍后重试",
        Some("tasks_active") => "Codex 桌面仍有运行或等待中的任务，请结束后切换",
        Some("tasks_waiting") => "Codex 桌面有任务正在等待审批或输入；自动切换已延后",
        Some("tasks_changed") => "任务已被其他操作改变；已停止本次自动切换，请核对会话",
        Some("pause_unconfirmed") => "任务暂停尚未确认；没有继续切换，请核对会话",
        Some("resume_unconfirmed") => "任务接续结果尚未确认；不会重复发送继续指令",
        Some("batch_unavailable" | "batch_busy" | "invalid_batch") => {
            "桌面任务批次已失效；请核对原会话后结束本次流程"
        }
        Some("identity_changed" | "identity_mismatch") => "桌面账号已被其他操作改变，请重新核对",
        _ => "无法连接 Codex 桌面服务，请查看连接详情",
    }
}
// A refused preflight, naming up to three busy threads reported by app-server.
pub fn refusal(value: &Value) -> String {
    let base = error_message(value["code"].as_str());
    let tasks: Vec<String> = value["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .map(|task| {
            let flags: Vec<&str> = task["flags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let state = if flags.contains(&"waitingOnApproval") {
                "等待审批"
            } else if flags.contains(&"waitingOnUserInput") {
                "等待输入"
            } else {
                "运行中"
            };
            // A thread without a title is described by where it came from; `user` is a conversation.
            match task["name"].as_str().filter(|name| !name.is_empty()) {
                Some(name) => format!("「{}」{state}", name.chars().take(24).collect::<String>()),
                None => match task["source"].as_str().filter(|source| !source.is_empty()) {
                    Some("user") => format!("无标题对话（{state}）"),
                    Some(source) => format!("无标题任务（{source}，{state}）"),
                    None => format!("无标题任务（{state}）"),
                },
            }
        })
        .collect();
    if tasks.is_empty() {
        base.into()
    } else {
        format!("{base}：{}", tasks.join("、"))
    }
}
// The busy threads of a refused preflight for the desktop log: id, source, status and flags, no titles.
pub fn busy_threads(value: &Value) -> String {
    let text = |v: &Value| {
        v.as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("-")
            .to_string()
    };
    value["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|task| {
            let flags: Vec<&str> = task["flags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let state = [vec![task["status"].as_str().unwrap_or("-")], flags].concat();
            format!(
                "{} {} {}",
                text(&task["id"]),
                text(&task["source"]),
                state.join("+")
            )
        })
        .collect::<Vec<_>>()
        .join("；")
}
// The server answered and declined because of task state; the connection itself is fine.
pub fn declined_for_tasks(value: &Value) -> bool {
    matches!(
        value["code"].as_str(),
        Some("tasks_active" | "tasks_waiting")
    )
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LoginIntent {
    Switch,
    // Follow a verified native login. Never authorize a change of account or a sign-in.
    TakeOver,
}
pub enum Completion {
    Observe(Result<Value>),
    Preflight {
        id: String,
        intent: LoginIntent,
        result: Result<Value>,
    },
    // `renewed`: the lease the cloud renewed because OpenAI refused the one the switch began with.
    Activate {
        id: String,
        intent: LoginIntent,
        result: Result<Value>,
        renewed: Option<crate::cloud::Patch>,
    },
    Bind(Result<Value>),
    Relaunch { id: String, result: Result<()> },
    Restart(Result<()>),
}
#[derive(Clone)]
pub struct Refresh {
    pub reply: std::sync::mpsc::SyncSender<Option<Value>>,
    pub owner: String,
    pub switching: bool,
    pub account_id: String,
    pub deadline: std::time::Instant,
    pub hash: String,
    pub attempted: bool,
}
// The hash is what the desktop was given at login, not the last reply we
// attempted. The desktop can ask twice for the same refused generation.
pub struct Applying {
    pub owner: String,
    pub login_hash: String,
    pub replacement: Option<Bundle>,
}
pub type Target = std::sync::Arc<std::sync::Mutex<Option<Applying>>>;
pub struct Runtime {
    pub link: Option<desktop_link::Connection>,
    pub applying: Option<(String, Target)>,
    pub action: Option<Value>,
    pub auto_takeover: bool,
    // Keep a failed login visible. A manual retry or a completed external login can proceed at once.
    pub takeover_after: u64,
    pub bound: bool,
    pub other_clients: fn(Option<&desktop_host::Endpoint>) -> bool,
    pub dot_running: fn() -> bool,
    pub relaunch: fn(&Path) -> Result<()>,
    pub turns_running: fn(&Path) -> Result<bool>,
    pub running: fn() -> Result<bool>,
    // A switch asked for but not started yet, with a deadline: it waits for a desktop restarted
    // for it to connect, or for a poll or check that holds the slots a switch needs.
    pub pending_switch: Option<(String, u64)>,
    // When the desktop may next be checked for a login AuthManager made but did not record.
    pub finish_after: u64,
    pub process: fn(DesktopProcess) -> Result<DesktopProcess>,
    pub startup_finished: fn(&Path, u32, u64) -> Option<u64>,
    // The last such desktop already handled: restarted, or left running.
    pub settled: DesktopProcess,
    pub last_watch: u64,
    pub restart_failed: bool,
    pub skip_quit_confirmation: fn(bool) -> Result<()>,
    // How the usage endpoint answers a login's access: None when no answer came.
    pub access_status: fn(&Bundle) -> Option<u16>,
    // What the login session was last told; set again after every reset of this runtime.
    pub quit_confirmation_skipped: Option<bool>,
    #[cfg(test)]
    pub helper: Option<PathBuf>,
    pub instance: Option<String>,
    pub owner: Option<String>,
    pub mode: Option<String>,
    pub hash: Option<String>,
    pub message: String,
    pub connected: bool,
    pub issue: Option<ConnectionIssue>,
    pub observed_at: Option<u64>,
    pub last_poll: u64,
    pub job: Option<JoinHandle<Completion>>,
    pub refresh: Option<Refresh>,
}
impl Default for Runtime {
    fn default() -> Self {
        Self {
            action: None,
            auto_takeover: false,
            takeover_after: 0,
            link: None,
            applying: None,
            bound: false,
            other_clients: other_codex_clients,
            #[cfg(not(test))]
            dot_running: desktop_host::dot_running,
            #[cfg(test)]
            dot_running: || false,
            relaunch,
            turns_running,
            running: desktop_running,
            pending_switch: None,
            finish_after: 0,
            #[cfg(not(test))]
            process: desktop_process,
            #[cfg(test)]
            process: |_| Ok(None),
            #[cfg(not(test))]
            startup_finished,
            // Tests treat every desktop as having finished starting when it launched.
            #[cfg(test)]
            startup_finished: |_, _, age| Some(crate::status::now().saturating_sub(age)),
            settled: None,
            last_watch: 0,
            restart_failed: false,
            #[cfg(not(test))]
            skip_quit_confirmation,
            #[cfg(test)]
            skip_quit_confirmation: |_| Ok(()),
            quit_confirmation_skipped: None,
            #[cfg(not(test))]
            access_status,
            // Tests never reach the network; one that needs an answer sets it.
            #[cfg(test)]
            access_status: |_| None,
            #[cfg(test)]
            helper: None,
            instance: None,
            owner: None,
            mode: None,
            hash: None,
            message: "热切换关着".into(),
            connected: false,
            issue: None,
            observed_at: None,
            last_poll: 0,
            job: None,
            refresh: None,
        }
    }
}
impl Runtime {
    pub fn channel_ready(&self) -> bool {
        self.link.as_ref().map_or(cfg!(test), |link| link.live())
    }
    pub fn has_other_clients(&self) -> bool {
        let endpoint = self
            .link
            .as_ref()
            .filter(|l| l.live())
            .map(|l| &l.peer.endpoint);
        (self.other_clients)(endpoint)
    }
    pub fn connect(&mut self, root: &Path) {
        if self.link.as_ref().is_some_and(|l| l.live()) {
            return;
        }
        if self.link.take().is_some() {
            self.connected = false;
            self.bound = false;
            self.instance = None;
            self.owner = None;
            self.mode = None;
            self.hash = None;
        }
        self.link = desktop_host::Endpoint::load(root)
            .and_then(|ep| desktop_link::Connection::connect(ep).ok());
    }
    pub fn client(&self) -> Client {
        Client {
            peer: self.link.as_ref().map(|l| l.peer.clone()),
            #[cfg(test)]
            helper: self.helper.clone(),
        }
    }
    pub fn observed(&mut self, value: &Value) -> Result<()> {
        let field = |name| {
            value[name]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .ok_or("桌面未返回可确认的身份")
        };
        self.instance = Some(field("instance")?);
        // Signed out: Codex has no login it can use, so there is no identity to confirm.
        if value["signedOut"] == true {
            (self.owner, self.mode, self.hash) = (None, None, None);
        } else {
            self.owner = Some(field("owner")?);
            self.mode = Some(field("mode")?);
            self.hash = Some(field("hash")?);
        }
        self.bound = self.owner.is_some() && value["boundOwner"].as_str() == self.owner.as_deref();
        self.connected = true;
        self.issue = None;
        self.observed_at = Some(crate::status::now());
        Ok(())
    }
    // The last poll, in the shape a preflight reports it.
    pub fn observation(&self) -> Value {
        json!({"owner":self.owner,"mode":self.mode,"instance":self.instance,"hash":self.hash,"boundOwner":if self.bound {self.owner.as_deref()} else {None}})
    }
    // A switch is under way from the moment it is asked for until it completes or fails.
    pub fn switching(&self) -> Option<&str> {
        if let Some((id, _)) = &self.pending_switch {
            return Some(id);
        }
        self.action
            .as_ref()
            .filter(|a| {
                matches!(
                    a["state"].as_str(),
                    Some("checking" | "switching" | "relaunching")
                )
            })
            .and_then(|a| a["id"].as_str())
    }
    pub fn snapshot(&self, config: &Config) -> Value {
        json!({"enabled":config.enabled,"selected":config.selected,"connected":self.connected,"issue":self.issue,"busy":self.job.is_some(),"message":self.message,"action":self.action})
    }
    pub fn action_feedback(&mut self, id: &str, state: &str) {
        // The time lets the UI present a finished attempt as history rather than current state.
        self.action =
            Some(json!({"id":id,"state":state,"message":self.message,"at":crate::status::now()}));
    }
}
pub fn access_hash(bundle: &Bundle) -> Option<String> {
    use sha2::{Digest, Sha256};
    Some(format!(
        "{:x}",
        Sha256::digest(
            bundle.credential["tokens"]["access_token"]
                .as_str()?
                .as_bytes()
        )
    ))
}
pub fn external_auth(bundle: &Bundle) -> Result<Value> {
    let metadata = bundle.access_metadata()?;
    if bundle.provider != "codex" {
        return Err("热切换只支持 Codex");
    }
    let access = bundle.credential["tokens"]["access_token"]
        .as_str()
        .ok_or("缺少 Access token")?;
    let data = claims(access)?;
    let auth = &data["https://api.openai.com/auth"];
    let user = auth["chatgpt_user_id"]
        .as_str()
        .or(auth["user_id"].as_str())
        .ok_or("Access token 缺少用户身份")?;
    let workspace = bundle.credential["tokens"]["account_id"]
        .as_str()
        .ok_or("缺少工作区身份")?;
    if auth["chatgpt_account_id"] != workspace
        || metadata.owner != format!("codex:{user}:{workspace}")
    {
        return Err("Access token 与保存的账号不一致");
    }
    Ok(json!({"accessToken":access,"chatgptAccountId":workspace,"chatgptPlanType":metadata.plan}))
}

// Codex desktop reads this once at launch; "1" quits without its confirmation, which otherwise
// waits for a click whenever scheduled tasks are on.
const QUIT_CONFIRMATION_SWITCH: &str = "CODEX_ELECTRON_DISABLE_QUIT_CONFIRMATION";
// While hot switch is on, a desktop opened from the Dock or restarted by its updater gets the
// switch from the login session, so its relaunch never waits for that click.
#[cfg_attr(test, allow(dead_code))]
pub fn skip_quit_confirmation(skip: bool) -> Result<()> {
    let mut launchctl = std::process::Command::new("/bin/launchctl");
    if skip {
        launchctl.args(["setenv", QUIT_CONFIRMATION_SWITCH, "1"]);
    } else {
        launchctl.args(["unsetenv", QUIT_CONFIRMATION_SWITCH]);
    }
    match launchctl.status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err("无法设置 Codex 桌面的退出确认"),
    }
}
// Starts the desktop on the private socket. The desktop AuthManager starts keeps its quit
// confirmation: the session switch above is only for desktops about to be restarted.
// `open` passes its own environment on to the app, so it gets none: the desktop then starts with
// the login session's, as from the Dock, and never inherits whatever started AuthManager (a
// Claude Code shell's session id and messaging token reached every Codex task this way).
pub fn open_desktop(app: &str, socket: &Path) -> std::process::Command {
    let mut open = std::process::Command::new("/usr/bin/open");
    open.env_clear()
        .args(["-a", app, "--env"])
        .arg(format!("{QUIT_CONFIRMATION_SWITCH}=0"))
        .arg("--env")
        .arg(format!(
            "CODEX_APP_SERVER_WS_URL=ws+unix://localhost{}:/rpc",
            socket.display()
        ));
    open
}
const PROCESS_CHECK_FAILED: &str = "无法检查桌面进程";
fn is_desktop(path: &[u8]) -> bool {
    path == desktop_host::DESKTOP.as_bytes()
}
fn desktop_pids() -> Result<Vec<u32>> {
    crate::platform::matching_pids(is_desktop).ok_or(PROCESS_CHECK_FAILED)
}
pub fn desktop_running() -> Result<bool> {
    Ok(!desktop_pids()?.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopInstance {
    pub pid: u32,
    pub started: std::time::SystemTime,
}
pub type DesktopProcess = Option<DesktopInstance>;

impl DesktopInstance {
    fn read(pid: u32) -> DesktopProcess {
        // SAFETY: proc_pidinfo fills the supplied BSD info struct. Only a
        // complete record for this user and the official desktop is accepted.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of_val(&info) as i32;
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if bytes != size
            || info.pbi_pid != pid
            || info.pbi_uid != unsafe { libc::geteuid() }
            || !desktop_host::executable(pid, desktop_host::DESKTOP)
        {
            return None;
        }
        let started = std::time::UNIX_EPOCH
            + Duration::from_secs(info.pbi_start_tvsec)
            + Duration::from_micros(info.pbi_start_tvusec);
        Some(Self { pid, started })
    }

    pub fn age(self) -> u64 {
        self.started.elapsed().unwrap_or_default().as_secs()
    }
}

// Seconds after its startup finished that a desktop counts as just started; one running longer
// may be in use.
pub const FRESH_DESKTOP_SECS: u64 = 60;
// How long to wait for a desktop to finish starting, such as after an update that rebuilds its
// history; one still starting after this is left alone.
pub const STARTUP_WAIT_SECS: u64 = 600;
// Codex desktop logs this once its startup has finished. Quitting it earlier makes it show
// "failed to start" and stay open, so a restart waits for the line.
const STARTUP_FINISHED: &str = "Host startup critical-path phases completed";
// When the desktop with this pid finished starting, from its own main log; None while it is
// still starting. `age` is how long the process has run.
pub fn startup_finished(home: &Path, pid: u32, age: u64) -> Option<u64> {
    let now = crate::status::now();
    let launched = now.saturating_sub(age + 1);
    let logs = home.join("Library/Logs/com.openai.codex");
    let name = format!("-{pid}-t0-");
    // Each process's main log is under the UTC date it started on.
    let mut days = vec![utc_day(launched)?, utc_day(now)?];
    days.dedup();
    for day in days {
        let Ok(entries) = std::fs::read_dir(logs.join(day)) else {
            continue;
        };
        for entry in entries.flatten() {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            // A log last written before this process started belongs to an earlier one.
            let current = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .is_some_and(|t| t.as_secs() >= launched);
            if !file.starts_with("codex-desktop-") || !file.contains(&name) || !current {
                continue;
            }
            let text = std::fs::read(entry.path()).ok()?;
            return String::from_utf8_lossy(&text)
                .lines()
                .find(|line| line.contains(STARTUP_FINISHED))
                .and_then(|line| crate::resets::parse_expiry(line.split(' ').next()?));
        }
    }
    None
}
fn utc_day(secs: u64) -> Option<String> {
    let time = libc::time_t::try_from(secs).ok()?;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::gmtime_r(&time, &mut tm) }.is_null() {
        return None;
    }
    Some(format!(
        "{}/{:02}/{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    ))
}
// A positive match only skips rediscovery. Every connection still verifies
// the app-server and its peer. Never cache absence across watcher rounds.
pub fn desktop_process(previous: DesktopProcess) -> Result<DesktopProcess> {
    observe_desktop(previous, DesktopInstance::read, desktop_pids)
}
fn observe_desktop(
    previous: DesktopProcess,
    read: impl Fn(u32) -> DesktopProcess,
    discover: impl FnOnce() -> Result<Vec<u32>>,
) -> Result<DesktopProcess> {
    if let Some(instance) = previous
        && read(instance.pid) == Some(instance)
    {
        return Ok(previous);
    }
    match discover()?.as_slice() {
        [] => Ok(None),
        [pid] => read(*pid).map(Some).ok_or(PROCESS_CHECK_FAILED),
        // Do not choose a process to restart when more than one matches.
        _ => Err(PROCESS_CHECK_FAILED),
    }
}
// Quits a running desktop the normal way (never forcibly), then starts it on the private socket.
pub fn relaunch(root: &Path) -> Result<()> {
    let app = desktop_host::installed()?;
    if desktop_running()? {
        let mut quit = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &format!("tell application \"{app}\" to quit")])
            .spawn()
            .map_err(|_| "无法请求 Codex 桌面退出")?;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while desktop_running()? {
            if std::time::Instant::now() > deadline {
                let _ = quit.kill();
                return Err("Codex 桌面没有退出，可能在等待确认；请手动退出后再试");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = quit.kill();
        let _ = quit.wait();
    }
    desktop_host::start(root)
}
// A Codex turn is running when the latest one in a recently written rollout started and has
// not finished. Codex writes each event as it happens and creates a thread's file with its
// first message, so a running turn is already on disk.
pub fn turns_running(codex_home: &Path) -> Result<bool> {
    let cutoff = std::time::SystemTime::now() - Duration::from_secs(86400);
    Ok(!open_turns(codex_home, cutoff)?.is_empty())
}
// A running turn that started at or after `since`; one without a readable start time counts.
pub fn turns_started_since(codex_home: &Path, since: u64) -> Result<bool> {
    let cutoff = std::time::UNIX_EPOCH + Duration::from_secs(since);
    Ok(open_turns(codex_home, cutoff)?
        .into_iter()
        .any(|started| started.is_none_or(|t| t >= since)))
}
// Start times of the open turns in rollouts written since `cutoff`.
fn open_turns(codex_home: &Path, cutoff: std::time::SystemTime) -> Result<Vec<Option<u64>>> {
    let mut starts = Vec::new();
    let mut dirs = vec![codex_home.join("sessions")];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let metadata = entry.metadata().map_err(|_| "无法读取 Codex 会话记录")?;
            if metadata.is_dir() {
                dirs.push(path);
                continue;
            }
            let rollout = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"));
            if !rollout || metadata.modified().map_or(true, |t| t < cutoff) {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|_| "无法读取 Codex 会话记录")?;
            let mut open = None;
            for line in text.lines() {
                match turn_event(line) {
                    Some(TurnEvent::Started(at)) => open = Some(at),
                    Some(TurnEvent::Ended) => open = None,
                    None => {}
                }
            }
            starts.extend(open);
        }
    }
    Ok(starts)
}

pub enum TurnEvent {
    /// With the start time, when it is readable.
    Started(Option<u64>),
    Ended,
}

// What one rollout line says about its thread's turn, if anything. Safe network switching reads
// Codex's conversations the same way.
pub fn turn_event(line: &str) -> Option<TurnEvent> {
    if !line.contains("\"event_msg\"") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    match value["payload"]["type"].as_str()? {
        "task_started" => Some(TurnEvent::Started(
            value["timestamp"]
                .as_str()
                .and_then(crate::resets::parse_expiry),
        )),
        "task_complete" | "turn_aborted" => Some(TurnEvent::Ended),
        _ => None,
    }
}

// The desktop may launch a remote execution helper from the same binary as
// the CLI. Check only a direct child of the verified desktop, never a shell's
// descendants. Keep arguments local to this check and out of logs and IPC.
fn executor_command(command: &str) -> bool {
    let mut args = command.split_whitespace();
    if args.next() != Some(desktop_host::CLI) {
        return false;
    }
    let mut last_setting = None;
    while let Some(arg) = args.next() {
        match arg {
            "-c" => last_setting = args.next(),
            "exec-server" if last_setting == Some(r#"forced_login_method="chatgpt""#) => {
                return args.next() == Some("--concurrent-requests")
                    && args
                        .next()
                        .is_some_and(|s| s.parse::<u32>().is_ok_and(|n| n > 0))
                    && args.next() == Some("--remote")
                    && args.next().is_some_and(|s| s.starts_with("https://"))
                    && args.next() == Some("--environment-id")
                    && args.next().is_some()
                    && args.next().is_none();
            }
            _ => return false,
        }
    }
    false
}

fn desktop_executor(pid: u32, parent: u32, name: &str, desktop: u32) -> bool {
    if parent != desktop || name != desktop_host::CLI || !desktop_host::executable(pid, name) {
        return false;
    }
    std::process::Command::new("/bin/ps")
        .args(["-ww", "-p", &pid.to_string(), "-o", "args="])
        .output()
        .is_ok_and(|o| o.status.success() && executor_command(&String::from_utf8_lossy(&o.stdout)))
}

// The desktop's Dot keeps a Codex server of its own for as long as the desktop runs. Once the
// default file belongs to another account, that server neither renews nor writes the login it
// read, so it never stands in the way of a switch. It does renew the login in use ahead of its
// expiry; `desktop_owns` leaves that to it.
fn dot_server(
    (pid, dot, name): (u32, u32, &str),
    dot_parent: Option<u32>,
    desktop: u32,
    executable: impl Fn(u32, &str) -> bool,
) -> bool {
    name == desktop_host::CLI
        && dot_parent == Some(desktop)
        && executable(pid, name)
        && executable(dot, desktop_host::DOT)
}

// This process snapshot is deliberately not described as an OS-wide refresh lock.
pub fn other_codex_clients(owned: Option<&desktop_host::Endpoint>) -> bool {
    let Ok(output) = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,comm="])
        .output()
    else {
        return true;
    };
    if !output.status.success() {
        return true;
    }
    independent_client(
        &String::from_utf8_lossy(&output.stdout),
        owned.map(|ep| (ep.server, ep.desktop)),
        desktop_host::executable,
    )
}

fn independent_client(
    processes: &str,
    owned: Option<(u32, u32)>,
    executable: impl Fn(u32, &str) -> bool + Copy,
) -> bool {
    let rows: Vec<_> = processes
        .lines()
        .filter_map(|line| {
            let mut parts = line.trim().splitn(2, char::is_whitespace);
            let pid = parts.next()?.parse::<u32>().ok()?;
            let mut rest = parts.next()?.trim().splitn(2, char::is_whitespace);
            Some((pid, rest.next()?.parse::<u32>().ok()?, rest.next()?.trim()))
        })
        .collect();
    let desktops: Vec<_> = rows
        .iter()
        .filter(|(_, _, name)| *name == desktop_host::DESKTOP)
        .map(|r| r.0)
        .collect();
    rows.iter().any(|(pid, parent, name)| {
        if !crate::credentials::official_client("codex", name) {
            return false;
        }
        if let Some((server, desktop)) = owned {
            let grandparent = rows.iter().find(|r| r.0 == *parent).map(|r| r.1);
            return *pid != server
                && !desktop_executor(*pid, *parent, name, desktop)
                && !dot_server((*pid, *parent, name), grandparent, desktop, executable);
        }
        let mut p = *pid;
        for _ in 0..64 {
            if desktops.contains(&p) {
                return false;
            }
            let Some(row) = rows.iter().find(|r| r.0 == p) else {
                break;
            };
            if row.1 == p || row.1 <= 1 {
                break;
            }
            p = row.1;
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_executor_is_distinct_from_independent_cli_commands() {
        let cli = desktop_host::CLI;
        let flags = r#"-c forced_login_method="chatgpt" exec-server --concurrent-requests 8 --remote https://example.invalid --environment-id test"#;
        assert!(executor_command(&format!("{cli} {flags}")));
        assert!(executor_command(&format!(
            "{cli} -c sandbox_mode=read-only {flags}"
        )));
        for cmd in [
            format!("{cli} app-server --listen stdio://"),
            format!("{cli} exec {flags}"),
            format!("{cli} exec-server --listen stdio://"),
            format!("{cli} {flags} unexpected"),
            format!("{cli} {}", flags.replace("exec-server", "app-server")),
            format!("/usr/local/bin/codex {flags}"),
        ] {
            assert!(!executor_command(&cmd));
        }
        assert!(!desktop_executor(101, 123, cli, 456));
        assert!(!desktop_executor(101, 456, "/usr/local/bin/codex", 456));
    }

    #[test]
    fn the_desktops_dot_server_is_not_an_independent_client() {
        // The tree seen on 2026-12-19: the desktop, its Dot (listed by the bundle's link to it)
        // and the Dot's server. The desktop's own server is launchd's.
        let (cli, desktop) = (desktop_host::CLI, desktop_host::DESKTOP);
        let dot = "/Applications/ChatGPT.app/Contents/Resources/Spot.app/Contents/MacOS/Spot";
        let tree = format!(
            "59870     1 {cli}\n59881     1 {desktop}\n60077 59881 {dot}\n60117 60077 {cli}\n"
        );
        let running = |pid: u32, path: &str| match pid {
            59881 => path == desktop,
            60077 | 70003 => path == desktop_host::DOT,
            59870 | 60117 | 70001 => path == cli,
            70002 => path == "/usr/local/bin/codex",
            _ => false,
        };
        let independent = |more: &str| {
            independent_client(&format!("{tree}{more}"), Some((59870, 59881)), running)
        };
        assert!(!independent(""));
        // The same program started from a shell, by the desktop itself, after the Dot is gone or
        // by the Dot of another desktop, and another codex under the Dot, are still independent.
        assert!(independent(&format!("70001 501 {cli}\n")));
        assert!(independent(&format!("70003 1 {dot}\n70001 70003 {cli}\n")));
        assert!(independent(&format!("70001 59881 {cli}\n")));
        assert!(independent(&format!("70001 60078 {cli}\n")));
        assert!(independent("70002 60077 /usr/local/bin/codex\n"));
    }

    #[test]
    fn desktop_watch_reuses_only_the_same_verified_process() {
        let now = std::time::SystemTime::now();
        let old = DesktopInstance {
            pid: 42,
            started: now - Duration::from_secs(600),
        };
        let new = DesktopInstance {
            pid: 42,
            started: now,
        };
        assert!(is_desktop(
            b"/Applications/ChatGPT.app/Contents/MacOS/ChatGPT"
        ));
        assert!(!is_desktop(b"/tmp/ChatGPT"));
        assert!(old.age() >= 600);
        let same = observe_desktop(
            Some(old),
            |pid| (pid == old.pid).then_some(old),
            || panic!("stable process must not enumerate other PIDs"),
        );
        assert_eq!(same, Ok(Some(old)));
        let recycled = observe_desktop(Some(old), |_| Some(new), || Ok(vec![42]));
        assert_eq!(recycled, Ok(Some(new)));
        let closed = observe_desktop(Some(old), |_| None, || Ok(vec![]));
        assert_eq!(closed, Ok(None));
        let reopened = observe_desktop(None, |_| Some(new), || Ok(vec![42]));
        assert_eq!(reopened, Ok(Some(new)));
        assert!(observe_desktop(None, |_| None, || Ok(vec![42])).is_err());
        assert!(observe_desktop(None, |_| Some(new), || Ok(vec![42, 43])).is_err());
        assert!(observe_desktop(None, |_| None, || Err(PROCESS_CHECK_FAILED)).is_err());
    }
    #[test]
    fn startup_finished_reads_the_line_from_this_processs_own_log() {
        let home = std::env::temp_dir().join(format!("authmanager-startup-{}", std::process::id()));
        let day = home
            .join("Library/Logs/com.openai.codex")
            .join(utc_day(crate::status::now()).unwrap());
        std::fs::create_dir_all(&day).unwrap();
        let log =
            day.join("codex-desktop-00000000-0000-0000-0000-000000000000-4242-t0-i1-043653-0.log");
        let starting = "2026-10-14T04:36:53.942Z info Launching app buildFlavor=prod\n";
        std::fs::write(&log, starting).unwrap();
        assert_eq!(startup_finished(&home, 4242, 3), None);
        std::fs::write(&log, format!("{starting}2026-10-14T04:36:55.000Z info [startup] [1.040] Host startup critical-path phases completed startupElapsedMs=1175\n")).unwrap();
        assert_eq!(
            startup_finished(&home, 4242, 3),
            crate::resets::parse_expiry("2026-10-14T04:36:55.000Z")
        );
        // Another process's log, or one last written before this process started, does not count.
        assert_eq!(startup_finished(&home, 424, 3), None);
        let earlier = std::time::SystemTime::now() - Duration::from_secs(120);
        std::fs::File::options()
            .write(true)
            .open(&log)
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        assert_eq!(startup_finished(&home, 4242, 3), None);
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn a_desktop_started_here_keeps_its_quit_confirmation() {
        let open = open_desktop(
            "/Applications/ChatGPT.app",
            Path::new("/private/tmp/guest/app.sock"),
        );
        let args: Vec<_> = open.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(open.get_program(), "/usr/bin/open");
        assert_eq!(
            args,
            [
                "-a",
                "/Applications/ChatGPT.app",
                "--env",
                "CODEX_ELECTRON_DISABLE_QUIT_CONFIRMATION=0",
                "--env",
                "CODEX_APP_SERVER_WS_URL=ws+unix://localhost/private/tmp/guest/app.sock:/rpc"
            ]
        );
        // Nothing from AuthManager's own environment is passed on.
        assert!(format!("{open:?}").starts_with("env -i "), "{open:?}");
        assert_eq!(open.get_envs().count(), 0);
    }
}
