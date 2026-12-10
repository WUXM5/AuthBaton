mod accounts;
mod antigravity;
mod auto_order;
mod automation;
mod cf;
mod chrome_sync;
mod claude;
mod claude_desktop;
mod claude_desktop_relay;
mod claude_locks;
mod claude_mod;
mod claude_resets;
mod clients;
mod cloud;
mod codex_api;
mod credentials;
mod desktop;
mod desktop_quota;
mod external;
mod habit;
mod login;
mod maintenance;
mod network;
mod network_switch;
mod network_watch;
mod pac;
mod pi_broker;
mod platform;
mod quota;
mod resets;
mod status;
mod usage;
mod warmup;

use serde::Deserialize;
use serde_json::{Value, json};
use status::Sources;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    id: String,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct AccountParams {
    provider: Option<String>,
    id: Option<String>,
    label: Option<String>,
    online: Option<bool>,
    confirm: Option<bool>,
    automatic: Option<bool>,
    path: Option<PathBuf>,
    port: Option<u16>,
    enabled: Option<bool>,
    credit_id: Option<String>,
    next_grant: Option<bool>,
    // The Claude reset kind a person chose; only with next_grant.
    reset_kind: Option<String>,
    reset_id: Option<String>,
    cloud_action: Option<String>,
    external_action: Option<String>,
    enrollment: Option<String>,
    switch_back: Option<bool>,
    // An external row's mode (accounts.external). Views from before each account had its own
    // renewer still send it with accounts.cloud, where it is ignored.
    mode: Option<String>,
    endpoint: Option<String>,
    cloud_account_id: Option<String>,
    strategy: Option<automation::Config>,
    before: Option<String>,
    limit: Option<usize>,
    hour: Option<u8>,
    // accounts.warmup (v0.40): follow the person's habits; without it a plan switched on runs from `hour`.
    auto: Option<bool>,
    desktop_action: Option<String>,
    account: Option<String>,
    number: Option<u32>,
    snapshot: Option<String>,
    network_action: Option<String>,
    // accounts.auto_order: on, off, resume (end the hold now) or dismiss (the one-time notice).
    order_action: Option<String>,
    // accounts.strategy from a drag of one tool's queue (with provider): that queue holds the person's
    // order for 10 hours. After an undone drag, hold_until puts the hold back as it was (0 for none).
    drag: Option<bool>,
    hold_until: Option<u64>,
    phone: Option<String>,
    ssid: Option<String>,
    password: Option<String>,
    // accounts.antigravity: the action, a whole relay order (ids) or one account's rule.
    antigravity_action: Option<String>,
    ids: Option<Vec<String>>,
    rule: Option<antigravity::RuleInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptParams {
    attempt_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeParams {
    attempt_id: String,
    code: String,
}

fn sources(home: &Path) -> Sources {
    let find_binary = || {
        let mut candidates = vec![
            home.join(".local/bin/claude"),
            PathBuf::from("/opt/homebrew/bin/claude"),
            PathBuf::from("/usr/local/bin/claude"),
        ];
        if let Some(paths) = env::var_os("PATH") {
            candidates.extend(env::split_paths(&paths).map(|path| path.join("claude")));
        }
        candidates.extend(npm_claude(home));
        // Pure Claude Desktop users without a standalone CLI still have the official Claude Code
        // binary bundled by Desktop's Code tab; use it as the final fallback for isolated login/warmup.
        candidates.extend(desktop_claude(home));
        candidates.into_iter().find(|path| path.is_file())
    };
    Sources {
        codex_home: env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex")),
        pi_home: env::var_os("PI_CODING_AGENT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".pi/agent")),
        claude_bin: find_binary(),
    }
}

/// Official Claude Code CLI downloaded by Claude Desktop for its Code tab under
/// `~/Library/Application Support/Claude/claude-code/<version>/[<hash>/]claude.app/Contents/MacOS/claude`,
/// ordered newest semantic version first.
pub(crate) fn desktop_claude(home: &Path) -> Vec<PathBuf> {
    let base = home.join("Library/Application Support/Claude/claude-code");
    let mut versions: Vec<((u32, u32, u32), PathBuf)> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let mut parts = name.trim_start_matches('v').split('.').map(|p| p.parse().ok());
            let version = (parts.next()??, parts.next()??, parts.next()??);
            Some((version, entry.path()))
        })
        .collect();
    versions.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
    let mut found = Vec::new();
    for (_, ver_dir) in versions {
        found.push(ver_dir.join("claude.app/Contents/MacOS/claude"));
        found.push(ver_dir.join("claude"));
        let mut subdirs: Vec<PathBuf> = std::fs::read_dir(&ver_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n != "claude.app"))
            .collect();
        subdirs.sort();
        for sub in subdirs {
            found.push(sub.join("claude.app/Contents/MacOS/claude"));
            found.push(sub.join("claude"));
        }
    }
    found
}

/// Where `npm install -g` puts `claude` outside the paths above, for a service started from Finder
/// without the user's shell PATH: the prefix set in ~/.npmrc, ~/.npm-global, then nvm's Node
/// versions from newest to oldest.
fn npm_claude(home: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_to_string(home.join(".npmrc"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "prefix").then_some(value.trim())
        })
        .map(|prefix| {
            ["~/", "${HOME}/", "$HOME/"]
                .iter()
                .find_map(|home_prefix| prefix.strip_prefix(home_prefix))
                .map_or_else(|| PathBuf::from(prefix), |rest| home.join(rest))
        })
        .filter(|prefix| prefix.is_absolute())
        .map(|prefix| prefix.join("bin/claude"))
        .collect();
    found.push(home.join(".npm-global/bin/claude"));
    let mut versions: Vec<((u32, u32, u32), PathBuf)> =
        std::fs::read_dir(home.join(".nvm/versions/node"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let mut parts = name.strip_prefix('v')?.split('.').map(|p| p.parse().ok());
                let version = (parts.next()??, parts.next()??, parts.next()??);
                Some((version, entry.path().join("bin/claude")))
            })
            .collect();
    versions.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
    found.extend(versions.into_iter().map(|(_, path)| path));
    found
}

fn response(
    input: &[u8],
    sources: &Sources,
    _codex: Option<&Path>,
    login: &mut login::LoginManager,
    shutdown: &mut bool,
    accounts: &mut Option<accounts::Accounts>,
) -> Value {
    let request = match serde_json::from_slice::<Request>(input) {
        Ok(request) if request.version == 1 && !request.id.is_empty() && request.id.len() <= 80 => {
            request
        }
        _ => {
            return json!({"version":1,"id":null,"error":{"code":"invalid_request","message":"请求格式无效"}});
        }
    };
    login.poll();
    if let Some(accounts) = accounts.as_mut() {
        accounts.finish_login(login);
    }
    let operation = || -> Result<Value, &'static str> {
        if !request.method.starts_with("accounts.")
            && !matches!(
                request.method.as_str(),
                "login.start" | "login.cancel" | "login.code"
            )
            && !request.params.is_null()
        {
            return Err("此操作不接受参数");
        }
        Ok(match request.method.as_str() {
            "ping" => json!({"service_version":env!("CARGO_PKG_VERSION")}),
            "snapshot" => serde_json::to_value(status::snapshot(sources)).unwrap(),
            "login.status" => json!({"attempt":login.state}),
            "login.start" => return Err("请从账号列表添加或重新登录"),
            method if method.starts_with("accounts.") => {
                let manager = accounts.as_mut().ok_or("账号存储服务不可用")?;
                let params: AccountParams = if request.params.is_null() {
                    AccountParams::default()
                } else {
                    serde_json::from_value(request.params).map_err(|_| "账号操作参数无效")?
                };
                let mut answer: Option<Value> = None;
                match method {
                    // `mode` is still accepted from older views and ignored: each account has its
                    // own renewer now.
                    "accounts.cloud" => manager.cloud_command(
                        params.cloud_action.as_deref().unwrap_or("refresh"),
                        params.endpoint.as_deref(),
                        params.label.as_deref(),
                        params.id.as_deref(),
                        params.confirm == Some(true),
                    )?,
                    // A disconnect while an external row is in use answers `needs_switch` too.
                    "accounts.external" => {
                        answer = manager.external_command(
                            params.external_action.as_deref().ok_or("缺少外部来源操作")?,
                            params.enrollment.as_deref(),
                            params.id.as_deref(),
                            params.mode.as_deref(),
                            params.confirm == Some(true),
                            params.switch_back == Some(true),
                        )?
                    }
                    "accounts.list" => {}
                    "accounts.reset_history" => {
                        return manager.reset_history(
                            params.id.as_deref(),
                            params.before.as_deref(),
                            params.limit,
                        );
                    }
                    "accounts.strategy" => {
                        manager.configure_strategy(
                            params.strategy.ok_or("缺少额度策略")?,
                            params.confirm == Some(true),
                        )?;
                        let provider = params.provider.as_deref();
                        match (params.hold_until, params.drag) {
                            (Some(until), _) => {
                                manager.restore_hold(provider.ok_or("缺少账号类型")?, until)?
                            }
                            (None, Some(true)) => {
                                manager.hold_after_drag(provider.ok_or("缺少账号类型")?)?
                            }
                            _ => {}
                        }
                    }
                    "accounts.auto_order" => manager.auto_order_command(
                        params.provider.as_deref().ok_or("缺少账号类型")?,
                        params.order_action.as_deref().ok_or("缺少自动排序操作")?,
                    )?,
                    "accounts.strategy_stop" => manager.stop_strategy(
                        params.provider.as_deref().ok_or("缺少账号类型")?,
                        params.confirm == Some(true),
                    )?,
                    "accounts.strategy_forget" => {
                        manager.forget_strategy(params.confirm == Some(true))?
                    }
                    "accounts.clients" => manager.refresh_clients()?,
                    "accounts.quota" => manager.request_quota(params.id.as_deref())?,
                    "accounts.warmup" => manager.configure_warmup(
                        params.id.as_deref().ok_or("缺少账号标识")?,
                        params.enabled.ok_or("缺少预热开关")?,
                        params.auto,
                        params.hour,
                    )?,
                    "accounts.warmup_now" => {
                        manager.warmup_now(params.id.as_deref().ok_or("缺少账号标识")?)?
                    }
                    "accounts.reset_quota" => {
                        let id = params.id.as_deref().ok_or("缺少账号标识")?;
                        let reset_id = params.reset_id.as_deref().ok_or("缺少重置操作标识")?;
                        let credit_id = match params.credit_id {
                            Some(credit_id) => credit_id,
                            // Claude grant IDs never reach the views: a new Claude reset names a kind, or
                            // without one asks for the official next grant.
                            None if params.next_grant == Some(true) => {
                                manager.next_grant(id, params.reset_kind.as_deref())?
                            }
                            None => manager.retry_credit(reset_id)?,
                        };
                        manager.reset_quota(
                            id,
                            &credit_id,
                            reset_id,
                            params.confirm == Some(true),
                        )?
                    }
                    "accounts.remove" => manager.remove(
                        params.id.as_deref().ok_or("缺少账号标识")?,
                        params.confirm == Some(true),
                    )?,
                    "accounts.desktop" => manager.configure_desktop(params.enabled, params.port)?,
                    "accounts.desktop_launch" => manager.launch_desktop()?,
                    "accounts.desktop_relaunch_switch" => {
                        manager.relaunch_by_person(params.id.as_deref().ok_or("缺少账号标识")?)?
                    }
                    "accounts.import" => manager.import(
                        params.provider.as_deref().ok_or("缺少账号类型")?,
                        params.label.as_deref().unwrap_or(""),
                    )?,
                    "accounts.import_file" => manager.import_codex_file(
                        params.path.as_deref().ok_or("缺少认证文件路径")?,
                        params.label.as_deref().ok_or("缺少账号名称")?,
                    )?,
                    "accounts.login" if params.cloud_account_id.is_some() => manager
                        .begin_cloud_login(params.cloud_account_id.as_deref().unwrap(), login)?,
                    "accounts.login" => manager.begin_login(
                        params.provider.as_deref().ok_or("缺少账号类型")?,
                        params.label.as_deref().ok_or("缺少账号名称")?,
                        params.id.as_deref(),
                        login,
                    )?,
                    "accounts.check" => {
                        let id = params.id.as_deref().ok_or("缺少账号标识")?;
                        if params.online == Some(true) {
                            manager.request_check(id, true)?;
                        } else {
                            manager.local_check(id)?;
                        }
                    }
                    "accounts.activate" => manager.activate_by_person(
                        params.id.as_deref().ok_or("缺少账号标识")?,
                        params.confirm == Some(true),
                    )?,
                    "accounts.update" => manager.configure(
                        params.id.as_deref().ok_or("缺少账号标识")?,
                        params.label.as_deref(),
                        params.automatic,
                    )?,
                    "accounts.recover" => manager.recover()?,
                    "accounts.claude_desktop" => {
                        manager.claude_desktop(claude_desktop::Command {
                            action: params
                                .desktop_action
                                .as_deref()
                                .ok_or("缺少 Claude 桌面操作")?,
                            account: params.account.as_deref(),
                            label: params.label.as_deref(),
                            enabled: params.enabled,
                            number: params.number,
                            snapshot: params.snapshot.as_deref(),
                            confirm: params.confirm == Some(true),
                        })?
                    }
                    "accounts.antigravity" => manager.antigravity(antigravity::Command {
                        action: params
                            .antigravity_action
                            .as_deref()
                            .ok_or("缺少 Antigravity 操作")?,
                        account: params.account.as_deref(),
                        label: params.label.as_deref(),
                        enabled: params.enabled,
                        auto: params.auto,
                        hour: params.hour,
                        ids: params.ids.as_deref(),
                        rule: params.rule,
                        reset_id: params.reset_id.as_deref(),
                        drag: params.drag == Some(true),
                        confirm: params.confirm == Some(true),
                    })?,
                    "accounts.network" => manager.network(network_switch::Command {
                        action: params.network_action.as_deref().ok_or("缺少网络操作")?,
                        phone: params.phone.as_deref(),
                        ssid: params.ssid.as_deref(),
                        password: params.password.as_deref(),
                    })?,
                    "accounts.retry_save" => {
                        manager.retry_save(params.id.as_deref().ok_or("缺少账号标识")?)?
                    }
                    _ => return Err("不支持的账号操作"),
                }
                let mut directory = manager.snapshot();
                let cloud = manager.cloud_snapshot();
                directory["busy"] = json!(directory["busy"] == true || cloud["busy"] == true);
                directory["cloud"] = cloud;
                let mut result = json!({"directory":directory,"attempt":login.state});
                if let (Some(result), Some(Value::Object(answer))) = (result.as_object_mut(), answer)
                {
                    result.extend(answer);
                }
                result
            }
            "login.cancel" => {
                let params: AttemptParams =
                    serde_json::from_value(request.params).map_err(|_| "取消请求无效")?;
                login.cancel(&params.attempt_id)?;
                json!({"attempt":login.state})
            }
            "login.code" => {
                let params: CodeParams =
                    serde_json::from_value(request.params).map_err(|_| "授权请求无效")?;
                login.submit_code(&params.attempt_id, &params.code)?;
                json!({"attempt":login.state})
            }
            // Usage statistics: the page reads the usage database itself through the bundled
            // usage-service; the service only imports. `usage.sync` asks for an import now.
            "usage.status" => accounts
                .as_ref()
                .ok_or("账号存储服务不可用")?
                .usage_snapshot(),
            "usage.sync" => {
                let manager = accounts.as_mut().ok_or("账号存储服务不可用")?;
                manager.usage_sync_soon();
                manager.usage_snapshot()
            }
            "shutdown" => {
                *shutdown = true;
                json!({"service_version":env!("CARGO_PKG_VERSION")})
            }
            _ => return Err("不支持的操作"),
        })
    };
    match operation() {
        Ok(result) => json!({"version":1,"id":request.id,"result":result}),
        Err(message) => {
            json!({"version":1,"id":request.id,"error":{"code":"operation_failed","message":message}})
        }
    }
}

struct SocketOwner {
    path: PathBuf,
    _lock: File,
}

impl Drop for SocketOwner {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn bind_socket(path: &Path) -> Result<(UnixListener, SocketOwner), &'static str> {
    let parent = path.parent().ok_or("socket 路径无效")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|_| "无法创建运行目录")?;
    let metadata = fs::symlink_metadata(parent).map_err(|_| "无法检查运行目录")?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err("运行目录必须是私有目录（0700）；服务不会修改已有目录权限");
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(parent.join("service.lockfile"))
        .map_err(|_| "无法打开服务锁")?;
    lock.try_lock()
        .map_err(|_| "认证服务已在运行，或服务锁不可用")?;
    // Only the lock owner may retire a socket left by an earlier process.
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            fs::remove_file(path).map_err(|_| "无法移除旧 socket")?
        }
        Ok(_) => return Err("socket 路径已被其他文件占用"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("无法检查 socket 路径"),
    }
    let listener = UnixListener::bind(path).map_err(|_| "无法监听本地 socket")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| "无法设置 socket 权限")?;
    Ok((
        listener,
        SocketOwner {
            path: path.to_path_buf(),
            _lock: lock,
        },
    ))
}

fn handle(
    stream: &mut UnixStream,
    sources: &Sources,
    codex: Option<&Path>,
    login: &mut login::LoginManager,
    shutdown: &mut bool,
    accounts: &mut Option<accounts::Accounts>,
) -> std::io::Result<()> {
    // An accepted socket inherits the listener's non-blocking flag on macOS.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut input = Vec::new();
    let mut reader = BufReader::new(&mut *stream);
    // A small, single-line protocol; oversized requests never reach credential reads.
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(());
        }
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|i| i + 1)
            .unwrap_or(available.len());
        if input.len() + count > 4096 {
            return Ok(());
        }
        input.extend_from_slice(&available[..count]);
        reader.consume(count);
        if input.last() == Some(&b'\n') {
            break;
        }
    }
    let output = response(&input, sources, codex, login, shutdown, accounts);
    serde_json::to_writer(&mut *stream, &output)?;
    stream.write_all(b"\n")
}

fn run() -> Result<(), &'static str> {
    let home = env::var_os("HOME").map(PathBuf::from).ok_or("缺少 HOME")?;
    let args: Vec<String> = env::args().skip(1).collect();
    let sources = sources(&home);
    match args.as_slice() {
        [command] if command == "snapshot" => {
            serde_json::to_writer_pretty(std::io::stdout(), &status::snapshot(&sources))
                .map_err(|_| "无法输出状态")?;
            println!();
            Ok(())
        }
        [command, flag, socket, ..] if command == "chrome-native-host" && flag == "--socket" => {
            chrome_sync::run_native_host(Path::new(socket))
        }
        [command, flag, socket, rest @ ..]
            if command == "serve"
                && flag == "--socket"
                && (rest.is_empty() || rest == ["--managed"]) =>
        {
            let (listener, _owner) = bind_socket(Path::new(socket))?;
            listener
                .set_nonblocking(true)
                .map_err(|_| "无法设置服务监听")?;
            let parent_closed = Arc::new(AtomicBool::new(false));
            if !rest.is_empty() {
                let closed = parent_closed.clone();
                std::thread::spawn(move || {
                    let mut buffer = [0u8; 1];
                    while matches!(std::io::stdin().read(&mut buffer), Ok(1..)) {}
                    closed.store(true, Ordering::Release);
                });
            }
            let codex = login::find_codex(&home);
            let mut login = login::LoginManager::new();
            let root = Path::new(socket).parent().ok_or("运行目录无效")?;
            let mut accounts = Some(accounts::Accounts::open(
                root,
                &home,
                sources.clone(),
                codex.clone(),
            )?);
            let mut shutdown = false;
            let pi = pi_broker::Listener::bind(root)?;
            let mut claude_mod = claude_mod::Listener::bind(root)?;
            while !shutdown && !parent_closed.load(Ordering::Acquire) {
                login.poll();
                if let Some(manager) = accounts.as_mut() {
                    manager.finish_login(&mut login);
                    manager.tick();
                    pi.poll(manager);
                    claude_mod.poll(manager);
                }
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = handle(
                            &mut stream,
                            &sources,
                            codex.as_deref(),
                            &mut login,
                            &mut shutdown,
                            &mut accounts,
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(25))
                    }
                    Err(_) => return Err("本地连接中断"),
                }
            }
            if let Some(state) = login.state.clone().filter(login::LoginState::active) {
                let _ = login.cancel(&state.attempt_id);
                while login.state.as_ref().is_some_and(login::LoginState::active) {
                    login.poll();
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            if let Some(manager) = accounts.as_mut() {
                manager.finish_login(&mut login);
                manager.stop();
            }
            Ok(())
        }
        _ => Err("用法：auth-service snapshot | serve --socket <absolute-path> [--managed]"),
    }
}

fn main() {
    if let Err(message) = run() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unused_sources() -> Sources {
        Sources {
            codex_home: PathBuf::from("/unused"),
            pi_home: PathBuf::from("/unused"),
            claude_bin: None,
        }
    }

    #[test]
    fn rejects_unknown_versions_and_extra_fields() {
        for request in [
            br#"{"version":2,"id":"a","method":"ping"}"#.as_slice(),
            br#"{"version":1,"id":"a","method":"ping","token":"synthetic-secret"}"#.as_slice(),
        ] {
            let result = response(
                request,
                &unused_sources(),
                None,
                &mut login::LoginManager::new(),
                &mut false,
                &mut None,
            );
            assert_eq!(result["error"]["code"], "invalid_request");
            assert!(!result.to_string().contains("synthetic-secret"));
        }
    }

    #[test]
    fn external_source_commands_take_their_parameters_and_nothing_else() {
        let params: AccountParams = serde_json::from_value(json!({
            "external_action": "disconnect", "confirm": true, "switch_back": true,
            "id": "row", "mode": "switch", "enrollment": "e30"
        }))
        .unwrap();
        assert_eq!(params.external_action.as_deref(), Some("disconnect"));
        assert_eq!(params.mode.as_deref(), Some("switch"));
        assert_eq!(params.switch_back, Some(true));
        assert!(
            serde_json::from_value::<AccountParams>(
                json!({"external_action": "connect", "device_key": "synthetic-secret"})
            )
            .is_err()
        );
    }

    #[test]
    fn the_warmup_setting_takes_auto_beside_the_hour() {
        let params: AccountParams =
            serde_json::from_value(json!({"id": "a", "enabled": true, "auto": true})).unwrap();
        assert_eq!((params.auto, params.hour), (Some(true), None));
        let older: AccountParams =
            serde_json::from_value(json!({"id": "a", "enabled": true, "hour": 8})).unwrap();
        assert_eq!((older.auto, older.hour), (None, Some(8)));
    }

    #[test]
    fn npm_installs_outside_the_shell_path_are_found_newest_nvm_first() {
        let home = env::temp_dir().join(format!("auth-manager-npm-{}", std::process::id()));
        for version in ["v20.1.0", "v22.10.0", "v22.9.3", "system"] {
            fs::create_dir_all(home.join(".nvm/versions/node").join(version)).unwrap();
        }
        fs::write(
            home.join(".npmrc"),
            "registry=https://example.invalid/\nprefix = ~/custom\nprefix=relative\n",
        )
        .unwrap();
        let found = npm_claude(&home);
        fs::remove_dir_all(&home).unwrap();
        let node = |v: &str| home.join(".nvm/versions/node").join(v).join("bin/claude");
        assert_eq!(
            found,
            vec![
                home.join("custom/bin/claude"),
                home.join(".npm-global/bin/claude"),
                node("v22.10.0"),
                node("v22.9.3"),
                node("v20.1.0"),
            ]
        );
    }

    #[test]
    fn login_requires_explicit_confirmation_and_strict_parameters() {
        let mut login = login::LoginManager::new();
        for params in [
            json!({"provider":"codex","confirm_replace":false}),
            json!({"provider":"codex","confirm_replace":true,"extra":"synthetic-secret"}),
            json!({"provider":"pi","confirm_replace":true}),
        ] {
            let request = json!({"version":1,"id":"test","method":"login.start","params":params});
            let result = response(
                request.to_string().as_bytes(),
                &unused_sources(),
                Some(Path::new("/unused")),
                &mut login,
                &mut false,
                &mut None,
            );
            assert!(result.get("error").is_some());
            assert!(!result.to_string().contains("synthetic-secret"));
            assert!(login.state.is_none());
        }
    }

    #[test]
    fn owner_lock_prevents_duplicate_service_and_recovers_stale_socket() {
        let directory =
            env::temp_dir().join(format!("auth-manager-socket-test-{}", std::process::id()));
        let path = directory.join("service.sock");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let old = UnixListener::bind(&path).unwrap();
        drop(old);
        let (listener, owner) = bind_socket(&path).unwrap();
        assert!(bind_socket(&path).is_err());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(listener);
        drop(owner);
        assert!(!path.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn existing_public_directory_is_rejected_without_chmod() {
        let directory =
            env::temp_dir().join(format!("auth-manager-mode-test-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bind_socket(&directory.join("service.sock")).is_err());
        assert_eq!(
            fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
            0o755
        );
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn ui_socket_answers_a_request_written_after_accept() {
        let directory = env::temp_dir().join(format!("am-ui-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let listener = UnixListener::bind(directory.join("service.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut client = UnixStream::connect(directory.join("service.sock")).unwrap();
        let late = std::thread::spawn(move || -> std::io::Result<String> {
            std::thread::sleep(Duration::from_millis(100));
            client.write_all(b"{\"version\":1,\"id\":\"late\",\"method\":\"ping\"}\n")?;
            let mut line = String::new();
            BufReader::new(client).read_line(&mut line)?;
            Ok(line)
        });
        let (mut stream, _) = listener.accept().unwrap();
        let _ = handle(
            &mut stream,
            &unused_sources(),
            None,
            &mut login::LoginManager::new(),
            &mut false,
            &mut None,
        );
        drop(stream);
        let line = late.join().unwrap();
        fs::remove_dir_all(directory).unwrap();
        let reply: Value =
            serde_json::from_str(&line.expect("service dropped the connection")).unwrap();
        assert_eq!(reply["id"], "late");
        assert!(reply.get("result").is_some());
    }

    #[test]
    fn desktop_bundled_claude_is_found_newest_version_first() {
        let home = env::temp_dir().join(format!("am-desk-cli-{}", std::process::id()));
        let old = home.join(
            "Library/Application Support/Claude/claude-code/2.1.300/aaa111/claude.app/Contents/MacOS",
        );
        let new = home.join(
            "Library/Application Support/Claude/claude-code/2.1.325/bbb222/claude.app/Contents/MacOS",
        );
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        let old_bin = old.join("claude");
        let new_bin = new.join("claude");
        fs::write(&old_bin, b"#!/bin/sh\n").unwrap();
        fs::write(&new_bin, b"#!/bin/sh\n").unwrap();
        let found: Vec<PathBuf> = desktop_claude(&home)
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
        assert_eq!(found, vec![new_bin, old_bin]);
        fs::remove_dir_all(&home).unwrap();
    }
}
