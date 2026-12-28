use super::*;
use crate::desktop::{self, Completion, ConnectionIssue, LoginIntent, Refresh};

const DEFAULT_MISMATCH: &str = "桌面账号与默认登录不一致，已暂停自动接管。";
const LOGIN_CHANGED: &str = "桌面登录有变化，已停止本次自动接管。";
const UNKNOWN_LOGIN: &str = "桌面账号还没添加到 AuthBaton，无法自动接管。";

impl Accounts {
    pub fn configure_desktop(&mut self, enabled: Option<bool>) -> Result<()> {
        self.ensure_idle()?;
        if enabled == Some(false)
            && self.db.desktop.selected.is_some()
            && (self.client_running)("codex")
        {
            return Err("关闭热切换前请先退出 Codex 桌面；不会自动注销账号");
        }
        if let Some(enabled) = enabled {
            self.db.desktop.enabled = enabled;
        }
        self.desktop = desktop::Runtime::default();
        self.save()?;
        if self.db.desktop.enabled {
            self.desktop.message = "正在检查桌面连接".into();
        }
        Ok(())
    }
    // Opens the desktop on the private server. One that is open is first quit the normal way, and
    // only while no Codex turn is running in it.
    pub fn launch_desktop(&mut self) -> Result<()> {
        if !self.db.desktop.enabled {
            return Err("请先开启热切换");
        }
        if self.desktop.job.is_some() || self.desktop.pending_switch.is_some() {
            return Err("请等待当前桌面操作完成");
        }
        if self.desktop.connected {
            return Err("Codex 桌面已经连上，不用重新打开");
        }
        if self.desktop.issue == Some(ConnectionIssue::Incompatible) {
            return Err(desktop::INCOMPATIBLE);
        }
        let running = (self.desktop.running)()?;
        if running && (self.desktop.turns_running)(&self.sources.codex_home)? {
            return Err("Codex 里还有任务在运行，桌面不会被重启；等任务结束后再点");
        }
        // Quit before its startup has finished, the desktop shows "failed to start" and stays open.
        if running
            && let Some(instance) = (self.desktop.process)(None)?
            && instance.age() <= desktop::STARTUP_WAIT_SECS
            && (self.desktop.startup_finished)(&self.home, instance.pid, instance.age()).is_none()
        {
            return Err("Codex 桌面还在启动，等它启动完再点");
        }
        let root = self.root.clone();
        let relaunch = self.desktop.relaunch;
        self.desktop.message = if running {
            "正在重新打开 Codex 桌面；没有任务在运行"
        } else {
            "正在打开 Codex 桌面"
        }
        .into();
        self.desktop_log("restart", None, "用户点了重新打开桌面");
        self.desktop.job = Some(std::thread::spawn(move || {
            Completion::Restart(relaunch(&root))
        }));
        Ok(())
    }
    pub(super) fn desktop_owns(&self, id: &str) -> bool {
        let Ok(index) = self.index(id) else {
            return false;
        };
        self.db.accounts[index].native
            && self.db.desktop.enabled
            && self.db.desktop.selected.as_deref() == Some(id)
            && self.desktop_managed()
            && !self.desktop.has_other_clients()
            && !(self.desktop.dot_running)()
    }
    // AuthManager supplies the desktop's login: the desktop is connected in external mode and
    // bound to the selected account. A successful probe alone also includes signed out.
    pub(super) fn desktop_managed(&self) -> bool {
        let Some(index) = self
            .db
            .desktop
            .selected
            .as_deref()
            .and_then(|id| self.index(id).ok())
        else {
            return false;
        };
        self.desktop.connected
            && self.desktop.channel_ready()
            && self.desktop.bound
            && self.desktop.mode.as_deref() == Some("chatgptAuthTokens")
            && self.db.accounts[index]
                .metadata
                .as_ref()
                .is_some_and(|m| Some(&m.owner) == self.desktop.owner.as_ref())
    }
    pub(super) fn desktop_snapshot(&self) -> Value {
        let mut value = self.desktop.snapshot(&self.db.desktop);
        let managed = self.desktop_managed();
        value["managed"] = json!(managed);
        value["auto_takeover"] =
            json!(self.desktop.connected && !managed && self.desktop.auto_takeover);
        value
    }
    // A short local record of what AuthManager asked of the desktop and why, so a reload or a
    // second login can be traced afterwards. Only the time, the operation, the account id and a
    // fixed reason: never credentials, responses or task names.
    pub(super) fn desktop_log(&self, op: &str, account: Option<&str>, reason: &str) {
        self.append_log(
            "desktop-log",
            &json!({"at":now(),"op":op,"account":account,"reason":reason}),
        );
    }
    /// Adds a line to `<name>.jsonl`, one earlier file kept.
    pub(super) fn append_log(&self, name: &str, line: &Value) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.root.join(format!("{name}.jsonl"));
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 512 * 1024) {
            let _ = std::fs::rename(&path, self.root.join(format!("{name}.1.jsonl")));
        }
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut file| writeln!(file, "{line}"));
    }
    // A switch the person asks for. A poll, a scheduled check or a reset in flight only delays
    // it: it starts once they finish instead of being refused.
    pub(super) fn request_desktop_switch(&mut self, id: &str) -> Result<()> {
        if self.automation.job.is_some() || self.db.automation.run.is_some() {
            return Err("自动额度流程正在处理或待核对；请先停止并核对");
        }
        if self.storage_fault.get() {
            return Err("账号数据库不可写，已停止切换");
        }
        if self.cloud.job.is_some() || self.pending_login.is_some() {
            return Err("登录或云端操作正在进行，请完成后再切换");
        }
        if self.db.switch.is_some() {
            return Err("请先恢复上次切换的登录状态");
        }
        if self.desktop.switching().is_some() {
            return Err("正在切换账号，请等这次切换结束");
        }
        self.switch_ready(&self.db.accounts[self.index(id)?])?;
        if self.switch_waits() {
            self.desktop.pending_switch = Some((id.into(), now() + 30));
            self.desktop.message = "等当前的检查或桌面轮询结束后开始切换".into();
            self.desktop.action_feedback(id, "checking");
            return Ok(());
        }
        self.activate_desktop(id)
    }
    // Work that holds the slots a switch needs, and finishes by itself.
    fn switch_waits(&self) -> bool {
        self.job.is_some()
            || !self.check_queue.is_empty()
            || self.reset_job.is_some()
            || self.desktop.job.is_some()
            || self.desktop.refresh.is_some()
    }
    pub(super) fn activate_desktop(&mut self, id: &str) -> Result<()> {
        self.desktop_switch_ready(id)?;
        self.desktop.auto_takeover = false;
        let owner = self.db.accounts[self.index(id)?]
            .metadata
            .as_ref()
            .map(|m| m.owner.clone());
        // Already logged in to this account by AuthManager: only the default file and the record
        // are left, so there is no login and running tasks do not matter.
        if self.desktop.connected
            && self.desktop.channel_ready()
            && self.desktop.mode.as_deref() == Some("chatgptAuthTokens")
            && owner.is_some()
            && self.desktop.owner == owner
        {
            return self.commit_desktop(id, self.desktop.observation(), LoginIntent::Switch);
        }
        self.desktop.message = "正在检查桌面连接与任务状态；尚未开始切换".into();
        self.desktop.action_feedback(id, "checking");
        self.desktop_log("preflight", Some(id), "切换或接管前检查桌面");
        self.preflight(id.to_owned(), LoginIntent::Switch);
        Ok(())
    }
    fn preflight(&mut self, id: String, intent: LoginIntent) {
        let client = self.desktop.client();
        self.desktop.job = Some(std::thread::spawn(move || Completion::Preflight {
            id,
            intent,
            result: client.raw("preflight", Value::Null),
        }));
    }
    // A full login belongs to the local row, even if Codex changed the default outside
    // AuthBaton. A projection alone cannot choose between cloud and external sources.
    fn takeover_target(&self, login: &Bundle) -> Result<&Account> {
        let owner = login.access_metadata()?.owner;
        if self.desktop.owner.as_ref() != Some(&owner) {
            return Err(DEFAULT_MISMATCH);
        }
        let full = login.metadata().is_ok();
        let account = self
            .db
            .accounts
            .iter()
            .find(|a| {
                if a.provider != "codex" || a.metadata.as_ref().is_none_or(|m| m.owner != owner) {
                    return false;
                }
                if full {
                    self.cloud_binding(&a.id).is_none() && !self.is_external(&a.id)
                } else {
                    a.native && (self.cloud_lease_id(&a.id).is_some() || self.is_external(&a.id))
                }
            })
            .ok_or(UNKNOWN_LOGIN)?;
        self.transfer_guard(&account.id, false)?;
        self.switch_ready(account)?;
        Ok(account)
    }
    fn follow_desktop_login(&mut self) -> Result<()> {
        self.ensure_idle()?;
        let native = self.native("codex")?;
        if native.mode != "file" {
            return Err("热切换暂只支持 Codex file 认证后端");
        }
        let login = native
            .login_or_projection(&self.platform)?
            .ok_or(DEFAULT_MISMATCH)?;
        let id = self.takeover_target(&login)?.id.clone();
        self.ensure_desktop_exclusive()?;
        if !self.desktop.auto_takeover {
            self.desktop.message = "已核对桌面账号，空闲后自动接管。".into();
        }
        self.desktop.auto_takeover = true;
        self.preflight(id, LoginIntent::TakeOver);
        Ok(())
    }
    // Hot switch is on but the desktop runs without its private server: restart it on the private server
    // when no Codex turn is running, and switch once it connects.
    pub fn relaunch_desktop_and_activate(&mut self, id: &str) -> Result<()> {
        if !self.db.desktop.enabled {
            return Err("请先开启热切换");
        }
        if self.desktop.issue == Some(ConnectionIssue::Incompatible) {
            return Err(desktop::INCOMPATIBLE);
        }
        if self.automation.job.is_some() || self.db.automation.run.is_some() {
            return Err("请等待自动额度流程完成");
        }
        if self.db.switch.is_some() {
            return Err("请先处理上次未完成的切换");
        }
        if self.is_external(id) {
            self.external_use_gate(id)?;
        }
        self.desktop_switch_ready(id)?;
        if self.db.accounts[self.index(id)?].provider != "codex" {
            return Err("只有 Codex 账号可以通过桌面切换");
        }
        if (self.desktop.turns_running)(&self.sources.codex_home)? {
            return Err("Codex 里还有任务在运行，桌面不会被重启；等任务结束后再切换");
        }
        let root = self.root.clone();
        let (relaunch, id) = (self.desktop.relaunch, id.to_string());
        self.desktop.message = "正在重新打开 Codex 桌面；没有任务在运行".into();
        self.desktop.action_feedback(&id, "relaunching");
        self.desktop_log("relaunch", Some(&id), "重新打开桌面，连上后切换");
        self.desktop.job = Some(std::thread::spawn(move || Completion::Relaunch {
            id,
            result: relaunch(&root),
        }));
        Ok(())
    }
    fn ensure_desktop_exclusive(&self) -> Result<()> {
        if self.desktop.has_other_clients() {
            return Err("检测到 VS Code 的 Codex 插件或独立 Codex CLI，切换未开始");
        }
        Ok(())
    }
    fn desktop_switch_ready(&self, id: &str) -> Result<()> {
        if self.switch_waits() || self.pending_login.is_some() {
            return Err("请等待当前检查或桌面操作完成");
        }
        if self.storage_fault.get() {
            return Err("账号数据库不可写，已停止切换");
        }
        self.ensure_desktop_exclusive()?;
        let index = self.index(id)?;
        self.switch_ready(&self.db.accounts[index])?;
        let target = self.bundle(&self.db.accounts[index])?;
        let metadata = target.access_metadata()?;
        if metadata.expires_at.is_none_or(|t| t <= now() + 60) {
            return Err("目标账号的 Access 已到期或即将到期，请先做一次认证检查或重新登录");
        }
        Ok(())
    }
    // No journal: a switch that stops part way leaves the desktop either on its old login or on
    // the target's external one, which only AuthManager makes; the poll finishes the latter.
    // A cloud row's access-only login reaches the default file on completion, under the cloud's
    // own journal; the access-only login of a cloud row switched away from is never saved.
    pub(super) fn commit_desktop(
        &mut self,
        id: &str,
        observed: Value,
        intent: LoginIntent,
    ) -> Result<()> {
        self.ensure_desktop_exclusive()?;
        // A cloud or external row: its leased access reaches the default file on completion.
        let to_cloud = self.cloud_lease_id(id).is_some() || self.is_external(id);
        let native = self.native("codex")?;
        if native.mode != "file" {
            return Err("热切换暂只支持 Codex file 认证后端");
        }
        let old = native
            .login_or_projection(&self.platform)?
            .ok_or("原生凭据不存在")?;
        let old_owner = old.access_metadata()?.owner;
        let takeover = intent == LoginIntent::TakeOver;
        if takeover {
            self.ensure_idle()?;
            if observed["mode"] != "chatgpt"
                || observed["owner"] != old_owner
                || self.takeover_target(&old)?.id != id
            {
                return Err(LOGIN_CHANGED);
            }
        }
        // An out-of-band sign-in can be newer than the local row's vault copy.
        let target = if takeover && !to_cloud {
            old.clone()
        } else {
            self.bundle(&self.db.accounts[self.index(id)?])?
        };
        let metadata = target.access_metadata()?;
        if takeover && metadata.owner != old_owner {
            return Err(LOGIN_CHANGED);
        }
        if metadata.expires_at.is_none_or(|t| t <= now() + 60) {
            return Err("目标账号的 Access 已到期或即将到期，切换未开始");
        }
        desktop::external_auth(&target)?;
        // A signed-out desktop has no identity to compare; it gets the target's login.
        if !observed["owner"].is_null()
            && observed["owner"] != old_owner
            && observed["owner"] != metadata.owner
        {
            return Err("桌面与默认文件身份不一致，切换未开始");
        }
        self.desktop.observed(&observed)?;
        let from_cloud = old.metadata().is_err();
        let previous = if from_cloud {
            None
        } else if takeover {
            // The row already exists. Publish the new native flag only after confirmation.
            Some((id.to_owned(), old.clone()))
        } else {
            self.adopt_native(old.clone(), "")?;
            let previous = self
                .db
                .accounts
                .iter()
                .find(|a| {
                    a.provider == "codex"
                        && a.native
                        && self.cloud_binding(&a.id).is_none()
                        && !self.is_external(&a.id)
                })
                .map(|a| a.id.clone())
                .ok_or("请先纳管当前原生登录")?;
            let previous_bundle = Bundle::decode(self.platform.vault_read(&previous)?)?;
            if !old.same_owner(&previous_bundle)? && old_owner != metadata.owner {
                return Err("原生账号已被其他操作改变，未覆盖登录");
            }
            Some((previous, previous_bundle))
        };
        self.save()?;
        let logged_in =
            observed["owner"] == metadata.owner && observed["mode"] == "chatgptAuthTokens";
        let client = self.desktop.client();
        let platform = self.platform.clone();
        let id = id.to_string();
        // Before the desktop logs in with a cloud row's access, check that OpenAI still takes it
        // (12-03: one was refused days before its expiry, and Codex could not load the account).
        // Only a 401 counts as refused; no answer, or any other, leaves the switch as it was.
        let refused = (!logged_in)
            .then(|| self.cloud_lease_id(&id).map(str::to_string))
            .flatten()
            .map(|cloud_id| {
                let version = self.cloud.lease(&cloud_id).and_then(|l| l["version"].as_u64());
                (cloud_id, self.cloud.config.clone(), version)
            });
        let renew = {
            let (status, platform, checked) =
                (self.desktop.access_status, self.platform.clone(), target.clone());
            move || -> (Option<crate::cloud::Patch>, Result<Option<Bundle>>) {
                let Some((cloud_id, cfg, version)) = refused else {
                    return (None, Ok(None));
                };
                if status(&checked) != Some(401) {
                    return (None, Ok(None));
                }
                match crate::cloud::renew_refused(cfg, platform, cloud_id, version) {
                    Err(e) => (None, Err(e)),
                    Ok((fresh, patch)) if status(&fresh) == Some(401) => {
                        (Some(patch), Err(desktop::STILL_REFUSED))
                    }
                    Ok((fresh, patch)) => (Some(patch), Ok(Some(fresh))),
                }
            }
        };
        // Tests run it here, where their synthetic cloud transport lives.
        #[cfg(test)]
        let renewal = renew();
        self.desktop.message = "正在确认桌面身份并更新全局默认".into();
        self.desktop.action_feedback(&id, "switching");
        if logged_in {
            self.desktop_log("finish", Some(&id), "桌面已登录这个账号，只同步默认文件");
        } else {
            self.desktop_log("apply", Some(&id), "把这个账号登录到桌面并写入默认文件");
        }
        let applying = desktop::Target::default();
        self.desktop.applying = Some((id.clone(), applying.clone()));
        self.desktop.job = Some(std::thread::spawn(move || {
            #[cfg(not(test))]
            let renewal = renew();
            let (renewed, fresh) = renewal;
            let result = (|| {
                let fresh = fresh?;
                // A just-renewed cloud lease is merged at completion. Until then
                // the lease in the directory is the one we already rejected.
                if fresh.is_none() {
                    let login_hash = if logged_in {
                        observed["hash"].as_str().map(str::to_owned)
                    } else {
                        desktop::access_hash(&target)
                    }
                    .ok_or("无法确认桌面登录凭据")?;
                    *applying.lock().unwrap() = Some(desktop::Applying {
                        owner: metadata.owner.clone(),
                        login_hash,
                        replacement: None,
                    });
                }
                let target = fresh.unwrap_or(target);
                let auth = desktop::external_auth(&target)?;
                let mut value = if logged_in {
                    client.call("bind", json!({"owner":metadata.owner}))?
                } else {
                    client.call(
                        "apply",
                        json!({"previousOwner":old_owner,"owner":metadata.owner,"auth":auth,"currentOnly":takeover}),
                    )?
                };
                validate_applied(&value, &metadata.owner)?;
                let replacement = applying.lock().unwrap().take().and_then(|t| t.replacement);
                let target = if let Some(replacement) = replacement {
                    if desktop::access_hash(&replacement).as_deref() != value["hash"].as_str() {
                        return Err("桌面尚未采用续期后的凭据，稍后重新核对");
                    }
                    replacement
                } else {
                    target
                };
                // Re-read after the desktop relinquishes managed auth, preserving its latest generation.
                let latest = native
                    .login_or_projection(&platform)?
                    .ok_or("默认文件在切换中被其他程序改动；桌面已是新账号，稍后重新核对")?;
                let mut committed = target.clone();
                match &previous {
                    Some((previous, previous_bundle))
                        if latest.metadata().is_ok() && latest.same_owner(previous_bundle)? =>
                    {
                        platform.vault_write(previous, &latest.encoded())?;
                        if to_cloud {
                            // The default file follows on completion.
                        } else if previous_bundle.same_owner(&target)? {
                            // The desktop can rotate the default login while we
                            // adopt it. Preserve that generation and supply it
                            // on demand. A second login would reload the window.
                            committed = latest;
                        } else {
                            native.apply(&platform, &latest, &target)?;
                        }
                    }
                    None if !to_cloud && latest.credential == old.credential => {
                        native.apply(&platform, &latest, &target)?;
                    }
                    _ if to_cloud || latest == target => {}
                    _ => {
                        return Err("默认文件在切换中被其他程序改动；桌面已是新账号，稍后重新核对");
                    }
                }
                if !to_cloud && native.read(&platform)? != committed {
                    return Err("默认文件写入后读回核对未通过；稍后重新核对");
                }
                value["metadata"] = serde_json::to_value(committed.access_metadata()?).unwrap();
                Ok(value)
            })();
            Completion::Activate {
                id,
                intent,
                result,
                renewed,
            }
        }));
        Ok(())
    }
    pub(super) fn desktop_tick(&mut self) {
        let skip = self.db.desktop.enabled;
        if self.desktop.quit_confirmation_skipped != Some(skip) {
            // Tried once per change: if it fails, a desktop about to be restarted still asks
            // before quitting, as it did before.
            let _ = (self.desktop.skip_quit_confirmation)(skip);
            self.desktop.quit_confirmation_skipped = Some(skip);
            self.desktop_log(
                "quit_confirmation",
                None,
                if skip {
                    "热切换开启：登录会话跳过桌面退出确认"
                } else {
                    "热切换关闭：撤回跳过退出确认"
                },
            );
        }
        // A 401 blocks account/read, including one in bind or apply. Always service
        // the socket before waiting on any desktop operation or automation batch.
        if self.db.desktop.enabled
            && self.desktop.refresh.is_none()
            && let Some(request) = self.desktop.link.as_ref().and_then(|l| l.take_request())
        {
            self.accept_refresh(request);
        }
        if self.desktop.refresh.is_some() {
            self.advance_refresh();
            return;
        }
        if self.desktop.job.as_ref().is_some_and(|j| j.is_finished()) {
            // Retry delay starts at completion, so slow or unavailable servers cannot
            // keep configuration controls perpetually occupied.
            self.desktop.last_poll = now();
            let completion = self.desktop.job.take().unwrap().join();
            self.desktop.applying = None;
            match completion {
                Ok(Completion::Preflight { id, intent, result }) => {
                    if intent == LoginIntent::TakeOver {
                        if self.desktop.pending_switch.is_some() || self.db.automation.run.is_some()
                        {
                            self.desktop.auto_takeover = false;
                            return;
                        }
                        if result.as_ref().is_ok_and(desktop::declined_for_tasks) {
                            self.desktop.message =
                                "桌面任务结束后，AuthBaton 会自动接管当前账号。".into();
                            return;
                        }
                    }
                    // A refusal for busy threads logs which ones, so a block can be traced later.
                    if let Ok(value) = &result
                        && value["ok"] != true
                        && !desktop::declined_for_tasks(value)
                    {
                        self.desktop.issue =
                            Some(ConnectionIssue::from_code(value["code"].as_str()));
                    }
                    let (failure, busy) = match result {
                        Err(message) => (Some(message.to_string()), None),
                        Ok(value) if value["ok"] != true => (
                            Some(desktop::refusal(&value)),
                            desktop::declined_for_tasks(&value)
                                .then(|| desktop::busy_threads(&value)),
                        ),
                        Ok(value) => (
                            self.commit_desktop(&id, value, intent)
                                .err()
                                .map(str::to_string),
                            None,
                        ),
                    };
                    if let Some(message) = failure {
                        self.desktop.auto_takeover = false;
                        if intent == LoginIntent::TakeOver {
                            self.desktop.message = message;
                            return;
                        }
                        let declined = busy.is_some();
                        let reason = match busy.as_deref() {
                            None => "检查未通过".to_string(),
                            Some("") => "桌面有任务在运行".to_string(),
                            Some(threads) => format!("桌面有任务在运行：{threads}"),
                        };
                        self.desktop_log("preflight_failed", Some(&id), &reason);
                        if !declined {
                            self.desktop.connected = false;
                            self.desktop.instance = None;
                        }
                        // Reported on the attempt itself, with its time; nothing is left standing.
                        self.desktop.message = format!("{message}；切换未开始");
                        self.desktop.action_feedback(&id, "failed");
                    }
                }
                Ok(Completion::Activate {
                    id,
                    intent,
                    result,
                    renewed,
                }) => match {
                    self.desktop.auto_takeover = false;
                    self.merge_renewed(&id, renewed);
                    result
                } {
                    Ok(value) => {
                        if self.desktop.observed(&value).is_ok() {
                            // The desktop is on the target now; the default file follows it.
                            if let Err(message) = self.default_file_follows(&id) {
                                self.desktop_log("apply_failed", Some(&id), message);
                                self.desktop.connected = false;
                                self.desktop.message =
                                    format!("{message}；桌面已是新账号，默认文件稍后再同步");
                                self.desktop.action_feedback(&id, "failed");
                                return;
                            }
                            for a in &mut self.db.accounts {
                                if a.provider == "codex" {
                                    a.native = a.id == id;
                                }
                            }
                            self.db.desktop.selected = Some(id.clone());
                            self.db.switch = None;
                            // The desktop holds this login either way; whether Codex can use it is told apart.
                            let refused = value["account"] == "unauthorized";
                            if refused {
                                self.desktop_log("apply_refused", Some(&id), "已换上，但 OpenAI 拒绝了这个号的 Access");
                            } else {
                                self.desktop_log("apply_done", Some(&id), "已切换");
                            }
                            let cloud = self.cloud_binding(&id).is_some() || self.is_external(&id);
                            if let Ok(i) = self.index(&id) {
                                let a = &mut self.db.accounts[i];
                                a.metadata = serde_json::from_value(value["metadata"].clone()).ok();
                                // A cloud row stays the cloud's to renew.
                                if !cloud {
                                    if intent == LoginIntent::Switch {
                                        a.automatic = true;
                                    }
                                    a.next_check = now() + 60;
                                    a.message =
                                        "桌面与全局默认已切换；桌面凭据由 AuthBaton 维护".into();
                                    a.state = "saved".into();
                                }
                            }
                            self.desktop.message = if refused {
                                "Codex 桌面已换上这个号，但 OpenAI 拒绝了它的 Access，读不出账户信息".into()
                            } else {
                                "桌面与全局默认一致，已由 AuthBaton 接管".into()
                            };
                            if let Err(e) = self.save() {
                                self.desktop.message = e.into();
                                self.desktop.action_feedback(&id, "failed");
                            } else {
                                self.desktop.action_feedback(&id, if refused { "failed" } else { "complete" });
                            }
                        } else {
                            self.desktop.connected = false;
                            self.desktop.message =
                                "桌面返回的身份不完整；切换没有完成，稍后重新核对".into();
                            self.desktop.action_feedback(&id, "failed");
                        }
                    }
                    // Nothing is held: the next poll reads the desktop again, and a login that
                    // did land is finished from there.
                    Err(message) => {
                        self.desktop_log("apply_failed", Some(&id), message);
                        self.desktop.takeover_after = now() + 30;
                        self.desktop.connected = false;
                        self.desktop.message = if message == desktop::UNCONFIRMED {
                            format!("{message}；稍后按桌面实际登录的账号收尾")
                        } else {
                            format!("{message}；切换没有完成")
                        };
                        self.desktop.action_feedback(&id, "failed");
                    }
                },
                Ok(Completion::Observe(result)) => match result {
                    Ok(value) if value["ok"] != true => {
                        let code = value["code"].as_str();
                        let issue = ConnectionIssue::from_code(code);
                        let message = desktop::error_message(code);
                        // A failed poll used to leave no trace. Record a transition once,
                        // using only our fixed messages, never raw server messages.
                        if self.desktop.issue != Some(issue) {
                            self.desktop_log("connection_failed", None, message);
                        }
                        self.desktop.connected = false;
                        self.desktop.instance = None;
                        self.desktop.issue = Some(issue);
                        self.desktop.message = message.into();
                        if issue == ConnectionIssue::Incompatible
                            && let Some((id, _)) = self.desktop.pending_switch.take()
                        {
                            self.desktop.message = format!("{message}；切换未开始");
                            self.desktop.action_feedback(&id, "failed");
                        }
                    }
                    Ok(value) => {
                        self.observe_strategy_usage(&value);
                        if let Err(message) = self.desktop.observed(&value) {
                            self.desktop.connected = false;
                            self.desktop.message = message.into();
                            return;
                        }
                        // A switch asked for meanwhile starts below, in this same tick.
                        if self.desktop.pending_switch.is_none() {
                            self.reconcile_desktop(&value);
                            return;
                        }
                    }
                    Err(e) => {
                        self.desktop.connected = false;
                        self.desktop.message = e.into();
                        self.desktop.instance = None;
                        self.desktop.issue = Some(ConnectionIssue::Other);
                    }
                },
                Ok(Completion::Relaunch { id, result }) => match result {
                    Ok(()) => {
                        // A new desktop instance: the previous connection no longer exists, and
                        // the switch waits until the new one has been polled.
                        self.desktop.instance = None;
                        self.desktop.connected = false;
                        self.desktop.issue = None;
                        self.desktop.pending_switch = Some((id.clone(), now() + 60));
                        self.desktop.last_poll = 0;
                        self.desktop.message = "桌面已重新打开，正在连接并切换".into();
                        self.desktop.action_feedback(&id, "relaunching");
                    }
                    Err(message) => {
                        self.desktop.message = format!("{message}；切换未开始");
                        self.desktop.action_feedback(&id, "failed");
                    }
                },
                Ok(Completion::Restart(result)) => match result {
                    Ok(()) => {
                        self.desktop.instance = None;
                        self.desktop.issue = None;
                        self.desktop.last_poll = 0;
                        self.desktop.message = "Codex 桌面已重新打开".into();
                    }
                    Err(message) => {
                        self.desktop_log("restart_failed", None, message);
                        // Never retry in a loop: the person restarts it once instead.
                        self.desktop.restart_failed = true;
                        self.desktop.message = format!("Codex 桌面未能重新打开：{message}");
                    }
                },
                Ok(Completion::Bind(result)) => match result {
                    Ok(value) if value["confirmed"] == true => {
                        let _ = self.desktop.observed(&value);
                    }
                    _ => {
                        self.desktop_log("bind_unconfirmed", None, "桌面账号绑定尚未确认");
                        self.desktop.connected = false;
                        self.desktop.message = "桌面账号绑定尚未确认，稍后重新核对".into();
                    }
                },
                Err(_) => {
                    self.desktop.connected = false;
                    self.desktop.message = "桌面操作中断；下次轮询会重新核对".into();
                    if let Some(id) = self.desktop.switching().map(String::from) {
                        self.desktop.pending_switch = None;
                        self.desktop.action_feedback(&id, "failed");
                    }
                }
            }
        }
        // A relay run waiting on the switch, or stopped for the person to check, still needs the poll:
        // it finishes a login whose reply was lost.
        if !self.db.desktop.enabled
            || self.storage_fault.get()
            || self.desktop.job.is_some()
            || self.automation.job.is_some()
            || self.db.automation.run.as_ref().is_some_and(|r| {
                !matches!(
                    r.phase,
                    crate::automation::Phase::Switching | crate::automation::Phase::Attention
                )
            })
        {
            return;
        }
        if let Some((id, deadline)) = self.desktop.pending_switch.clone() {
            if self.desktop.connected && !self.switch_waits() {
                self.desktop.pending_switch = None;
                if let Err(message) = self.activate_desktop(&id) {
                    self.desktop.message = format!("{message}；切换未开始");
                    self.desktop.action_feedback(&id, "failed");
                }
                return;
            }
            if now() >= deadline {
                self.desktop.pending_switch = None;
                self.desktop.message = if self.desktop.connected {
                    "等待其他检查结束超时；切换未开始，可以再试一次".into()
                } else {
                    format!("桌面没有连上：{}；切换未开始", self.desktop.message)
                };
                self.desktop.action_feedback(&id, "failed");
                return;
            }
            // Connected: wait for the work in the way. Otherwise poll until the desktop answers.
            if self.desktop.connected {
                return;
            }
        }
        if self.restart_unmanaged_desktop() {
            return;
        }
        if now() < self.desktop.last_poll + 2 {
            return;
        }
        self.desktop.last_poll = now();
        self.desktop.connect(&self.root);
        let client = self.desktop.client();
        self.desktop.job = Some(std::thread::spawn(move || {
            Completion::Observe(client.raw("poll", Value::Null))
        }));
    }
    fn reconcile_desktop(&mut self, value: &Value) {
        if self.desktop.mode.as_deref() == Some("chatgpt") {
            // Never sign the desktop back into a historical selection.
            if self.db.automation.run.is_some() || now() < self.desktop.takeover_after {
                self.desktop.auto_takeover = false;
                return;
            }
            if let Err(message) = self.follow_desktop_login() {
                self.desktop.auto_takeover = false;
                self.desktop.message = message.into();
            }
            return;
        }
        self.desktop.auto_takeover = false;
        let Some(owner) = self.desktop.owner.clone() else {
            self.log_in_signed_out_desktop();
            return;
        };
        if self.finish_desktop_login(value) {
            return;
        }
        let Some(id) = self.db.desktop.selected.as_deref().filter(|id| {
            self.index(id)
                .ok()
                .and_then(|i| self.db.accounts[i].metadata.as_ref())
                .is_some_and(|m| m.owner == owner)
        }) else {
            self.desktop.message = UNKNOWN_LOGIN.into();
            return;
        };
        if self.desktop.bound {
            self.desktop.message = "桌面与全局默认一致，已由 AuthBaton 接管".into();
            return;
        }
        let client = self.desktop.client();
        self.desktop.job = Some(std::thread::spawn(move || {
            Completion::Bind(client.call("bind", json!({"owner":owner})))
        }));
        self.desktop.message = "正在恢复桌面账号绑定".into();
        self.desktop_log("bind", Some(id), "恢复桌面账号绑定");
    }
    // Codex itself never logs in with external tokens; only AuthManager does. So a desktop on such
    // a login whose account is not the selected one is a switch that stopped part way, or outlived
    // a restart of the service: finish it from what the desktop shows. True while that is handled.
    fn finish_desktop_login(&mut self, observed: &Value) -> bool {
        if self.desktop.mode.as_deref() != Some("chatgptAuthTokens") {
            return false;
        }
        let Some(id) = self
            .db
            .accounts
            .iter()
            .find(|a| {
                a.provider == "codex"
                    && a.metadata.as_ref().map(|m| &m.owner) == self.desktop.owner.as_ref()
            })
            .map(|a| a.id.clone())
        else {
            return false;
        };
        if self.db.desktop.selected.as_deref() == Some(&id) {
            return false;
        }
        // The default file has a writer of its own while a check or login runs; wait for it.
        if now() < self.desktop.finish_after
            || self.job.is_some()
            || self.reset_job.is_some()
            || self.pending_login.is_some()
            || self.db.switch.is_some()
        {
            return true;
        }
        self.desktop.finish_after = now() + 30;
        if let Err(message) = self.commit_desktop(&id, observed.clone(), LoginIntent::Switch) {
            self.desktop_log("finish_failed", Some(&id), message);
            self.desktop.message = format!("桌面已登录另一个账号，默认文件还没同步：{message}");
        }
        true
    }
    // A signed-out desktop whose default file holds a registered account's login could not use it:
    // a cloud row's access-only login written by 0.34.0 or earlier in a form Codex ignores when it
    // starts. Log the desktop in to that account. Signing out of Codex deletes the file, so a
    // person's sign-out is never undone.
    fn log_in_signed_out_desktop(&mut self) {
        self.desktop.message = "Codex 桌面未登录".into();
        if now() < self.desktop.finish_after
            || self.desktop.pending_switch.is_some()
            || self.job.is_some()
            || self.reset_job.is_some()
            || self.pending_login.is_some()
            || self.db.switch.is_some()
            || self.automation.job.is_some()
            || self.db.automation.run.is_some()
        {
            return;
        }
        self.desktop.finish_after = now() + 30;
        let Some((id, owner)) = self
            .signed_in("codex")
            .and_then(|a| Some((a.id.clone(), a.metadata.as_ref()?.owner.clone())))
        else {
            return;
        };
        let held = self
            .native("codex")
            .and_then(|n| n.login_or_projection(&self.platform))
            .ok()
            .flatten()
            .and_then(|b| b.access_metadata().ok())
            .map(|m| m.owner);
        if held.as_ref() != Some(&owner) {
            return;
        }
        self.desktop_log(
            "login_signed_out",
            Some(&id),
            "桌面未登录，登录默认文件里的账号",
        );
        if let Err(message) = self.activate_desktop(&id) {
            self.desktop.message = format!("Codex 桌面未登录：{message}");
        }
    }
    // While AuthManager runs, a desktop that starts without the private server (opened from the Dock,
    // or restarted by its updater) is restarted on the private server once it has finished starting and
    // before any turn starts in it. One that has run for a while is left alone: the person may be
    // in the middle of work.
    fn restart_unmanaged_desktop(&mut self) -> bool {
        if self.desktop.restart_failed
            || self.desktop.pending_switch.is_some()
            || now() < self.desktop.last_watch + 2
        {
            return false;
        }
        self.desktop.last_watch = now();
        let Ok(observed) = (self.desktop.process)(self.desktop.settled) else {
            return false;
        };
        if self.desktop.settled == observed {
            return false;
        }
        self.desktop.settled = None;
        let Some(instance) = observed else {
            return false;
        };
        if crate::desktop_host::known_desktop(&self.root, instance) {
            self.desktop.settled = observed;
            return false;
        }
        let (pid, age) = (instance.pid, instance.age());
        // Quitting a desktop before its startup finishes makes it show "failed to start" and stay
        // open, so look again on the next round.
        let Some(started) = (self.desktop.startup_finished)(&self.home, pid, age) else {
            if age > desktop::STARTUP_WAIT_SECS {
                self.desktop.settled = observed;
            }
            return false;
        };
        self.desktop.settled = observed;
        if now().saturating_sub(started) > desktop::FRESH_DESKTOP_SECS
            // The age is rounded down to whole seconds.
            || desktop::turns_started_since(&self.sources.codex_home, now().saturating_sub(age + 1))
                .unwrap_or(true)
        {
            return false;
        }
        let root = self.root.clone();
        let relaunch = self.desktop.relaunch;
        self.desktop_log(
            "restart",
            None,
            "桌面未连接专用服务，启动完成且没有任务，重新打开",
        );
        self.desktop.message = "Codex 桌面没有开启热切换，正在重新打开".into();
        self.desktop.job = Some(std::thread::spawn(move || {
            Completion::Restart(relaunch(&root))
        }));
        true
    }
    pub(super) fn accept_refresh(&mut self, request: crate::desktop_link::Request) {
        let Some((id, owner, hash)) = self.refresh_binding() else {
            return;
        };
        if request.deadline <= std::time::Instant::now()
            || !owner
                .rsplit_once(':')
                .is_some_and(|(_, w)| w == request.workspace)
        {
            return;
        }
        self.desktop_log("refresh_requested", Some(&id), "桌面请求续期");
        self.desktop.refresh = Some(Refresh {
            reply: request.reply,
            owner,
            account_id: id,
            hash,
            switching: self.desktop.applying.is_some(),
            deadline: request.deadline,
            attempted: false,
        });
    }

    // Bind only to the confirmed login or the one target that passed preflight.
    // Never look up an account by the workspace supplied in a server request.
    fn refresh_binding(&self) -> Option<(String, String, String)> {
        if let Some((id, ctx)) = &self.desktop.applying {
            let target = ctx.lock().ok()?;
            let target = target.as_ref()?;
            return Some((id.clone(), target.owner.clone(), target.login_hash.clone()));
        }
        let id = self.db.desktop.selected.as_ref()?;
        let owner = self.desktop.owner.as_ref()?;
        let account = &self.db.accounts[self.index(id).ok()?];
        if !self.desktop.connected
            || !account.native
            || self.desktop.mode.as_deref() != Some("chatgptAuthTokens")
            || &account.metadata.as_ref()?.owner != owner
        {
            return None;
        }
        Some((id.clone(), owner.clone(), self.desktop.hash.clone()?))
    }

    fn advance_refresh(&mut self) {
        let refresh = self.desktop.refresh.clone().unwrap();
        if std::time::Instant::now() >= refresh.deadline
            || self.storage_fault.get()
            || self.db.switch.is_some()
            || !self.db.desktop.enabled
            || self.desktop.applying.is_some() != refresh.switching
            || !self.desktop.channel_ready()
            || !self.refresh_binding().is_some_and(|(id, owner, hash)| {
                id == refresh.account_id && owner == refresh.owner && hash == refresh.hash
            })
        {
            self.reply_refresh(None);
            return;
        }
        // A cloud row's newest login is its lease in memory; without one, a lease is asked for below.
        let cloud_id = self.cloud_lease_id(&refresh.account_id).map(str::to_string);
        let external = self.is_external(&refresh.account_id);
        let bundle = match self
            .index(&refresh.account_id)
            .and_then(|index| self.bundle(&self.db.accounts[index]))
        {
            Ok(bundle) => Some(bundle),
            Err(_) if cloud_id.is_some() || external => None,
            Err(_) => {
                self.reply_refresh(None);
                return;
            }
        };
        // A newly issued generation goes straight back over the original
        // socket, without waiting for a second UI round trip.
        if let Some(bundle) = bundle
            && desktop::access_hash(&bundle).is_some_and(|current| current != refresh.hash)
        {
            // Whoever else uses this login, the renewal's own CLI included, loses nothing by it.
            if !bundle
                .access_metadata()
                .is_ok_and(|m| m.owner == refresh.owner)
            {
                self.reply_refresh(None);
                return;
            }
            self.reply_refresh(Some(bundle));
            return;
        }
        if let Some(cloud_id) = cloud_id {
            self.refresh_from_cloud(&refresh, cloud_id);
            return;
        }
        if external {
            if self.external_refreshing(&refresh.account_id) {
                return;
            }
            if refresh.attempted {
                self.reply_refresh(None);
                return;
            }
            if let Some(r) = self.desktop.refresh.as_mut() {
                r.attempted = true;
            }
            if self.refresh_from_external(&refresh.account_id) {
                self.desktop_log(
                    "refresh_start",
                    Some(&refresh.account_id),
                    "向外部来源要新的 Access 给桌面",
                );
            } else {
                self.reply_refresh(None);
            }
            return;
        }
        if self.job.is_none() {
            if refresh.attempted {
                self.reply_refresh(None);
                return;
            }
            if let Some(r) = self.desktop.refresh.as_mut() {
                r.attempted = true;
            }
            self.start_desktop_refresh(&refresh.account_id);
        }
    }
    /// The desktop was refused with the cloud row's newest access: the cloud renews it when asked
    /// for a lease naming the refused version. Its answer is merged on the next tick, and the
    /// desktop gets it then; one that brings nothing new ends in the usual empty reply.
    fn refresh_from_cloud(&mut self, refresh: &Refresh, cloud_id: String) {
        let tag = format!("lease:{cloud_id}");
        if self.cloud.light_running(&tag) {
            return;
        }
        if refresh.attempted {
            self.reply_refresh(None);
            return;
        }
        if let Some(r) = self.desktop.refresh.as_mut() {
            r.attempted = true;
        }
        let rejected = self
            .cloud
            .lease(&cloud_id)
            .and_then(|l| l["version"].as_u64());
        let started = self
            .cloud
            .start_light(&tag, self.platform.clone(), move |cfg, p| {
                crate::cloud::lease(cfg, p, cloud_id, rejected)
            });
        match started {
            Ok(()) => self.desktop_log(
                "refresh_start",
                Some(&refresh.account_id),
                "向云端要新的 Access 以回复桌面",
            ),
            Err(e) => {
                self.desktop_log("refresh_unavailable", Some(&refresh.account_id), e);
                self.desktop.message = e.into();
                self.reply_refresh(None);
            }
        }
    }
    fn start_desktop_refresh(&mut self, id: &str) {
        let result = (|| -> Result<()> {
            // The cloud renews a cloud row; the desktop gets its next leased access when it asks.
            if self.cloud_binding(id).is_some() {
                return Err("这个账号由云端续期；新的 Access 到了再给桌面");
            }
            if self.is_external(id) {
                return Err("这个账号由外部来源续期；新的 Access 到了再给桌面");
            }
            if self.desktop.has_other_clients() {
                return Err("当前登录被其他 Codex 客户端占用，桌面续期已延后");
            }
            let index = self.index(id)?;
            if matches!(
                self.db.accounts[index].state.as_str(),
                "reauth" | "unsaved" | "uncertain" | "attention"
            ) {
                return Err("账号需处理，桌面续期已停止");
            }
            let bundle = self.bundle(&self.db.accounts[index])?;
            let cancel = Arc::new(AtomicBool::new(false));
            let work = Work {
                renewed: Default::default(),
                transport: crate::maintenance::http,
                cancel: cancel.clone(),
                id: id.into(),
                bundle,
                platform: self.platform.clone(),
                profile: self.root.join("profiles").join(format!("check-{id}")),
                codex: self.codex.clone(),
                native: self.db.accounts[index]
                    .native
                    .then(|| self.native("codex"))
                    .transpose()?,
            };
            self.db.accounts[index].state = "checking".into();
            self.db.accounts[index].message = "正在为 Codex 桌面续期".into();
            self.save()?;
            self.job = Some(Job {
                id: id.into(),
                cancel,
                handle: std::thread::spawn(move || {
                    JobResult::Check(Box::new(work.run_force_refresh()))
                }),
            });
            Ok(())
        })();
        match result {
            Ok(()) => self.desktop_log("refresh_start", Some(id), "联网续期以回复桌面"),
            Err(e) => {
                self.desktop_log("refresh_unavailable", Some(id), e);
                self.desktop.message = e.into();
                self.reply_refresh(None);
            }
        }
    }
    fn reply_refresh(&mut self, bundle: Option<Bundle>) {
        let Some(r) = self.desktop.refresh.take() else {
            return;
        };
        let auth = bundle.as_ref().and_then(|b| desktop::external_auth(b).ok());
        // A queued reply is not an acknowledgement. The next verified status
        // is the only writer of the observed hash. During a switch keep the
        // replacement until the apply worker can compare it to that status.
        let mut guard = self
            .desktop
            .applying
            .as_ref()
            .map(|(_, target)| target.lock().unwrap());
        let success = auth.is_some();
        let sent = r.reply.try_send(auth).is_ok();
        if sent
            && success
            && let Some(t) = guard.as_deref_mut().and_then(Option::as_mut)
        {
            t.replacement = bundle;
        }
        drop(guard);
        self.desktop_log(
            "refresh_reply",
            Some(&r.account_id),
            if sent && success {
                "回复新令牌"
            } else {
                "没有回复令牌（超时、账号已变或续期失败）"
            },
        );
    }
    fn merge_renewed(&mut self, id: &str, renewed: Option<crate::cloud::Patch>) {
        if let Some(patch) = renewed {
            self.cloud.merge(patch);
            self.desktop_log(
                "apply_renewed",
                Some(id),
                "OpenAI 拒绝了这个号原来的 Access，已让云端换了新的",
            );
        }
    }
    /// After the desktop logged in to `id`: a cloud row's access-only login goes into the default
    /// file and becomes the cloud row in use; a local row's login is already there.
    fn default_file_follows(&mut self, id: &str) -> Result<()> {
        if self.is_external(id) {
            let native = self.native("codex")?;
            return self.publish_external(id, &native);
        }
        let Some(cloud_id) = self.cloud_lease_id(id).map(str::to_string) else {
            self.release_cloud_use("codex");
            return Ok(());
        };
        let target = self.cloud.lease_bundle(&cloud_id)?;
        let native = self.native("codex")?;
        if let Some(b) = self.cloud.config.bindings.get_mut(id) {
            b.used = true;
        }
        self.cloud
            .activate(&self.platform, &native, &cloud_id, &target)?;
        self.release_external_selection("codex");
        Ok(())
    }
    pub(super) fn desktop_stop(&mut self) {
        if let Some(job) = self.desktop.job.take() {
            let _ = job.join();
        }
        // Without AuthManager nothing restarts a desktop, so every desktop keeps its confirmation.
        if self.desktop.quit_confirmation_skipped == Some(true) {
            let _ = (self.desktop.skip_quit_confirmation)(false);
        }
        self.desktop.link = None;
    }
}
fn validate_applied(value: &Value, owner: &str) -> Result<()> {
    if value["confirmed"] != true || value["owner"] != owner || value["mode"] != "chatgptAuthTokens"
    {
        return Err("桌面凭据可能已应用，但尚未确认登录完成");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ack_and_changed_memory_do_not_commit_global_selection() {
        assert!(
            validate_applied(
                &json!({"owner":"target","mode":"chatgptAuthTokens","confirmed":false}),
                "target"
            )
            .is_err()
        );
        assert!(
            validate_applied(
                &json!({"owner":"other","mode":"chatgptAuthTokens","confirmed":true}),
                "target"
            )
            .is_err()
        );
        assert!(
            validate_applied(
                &json!({"owner":"target","mode":"chatgptAuthTokens","confirmed":true}),
                "target"
            )
            .is_ok()
        );
    }
}
