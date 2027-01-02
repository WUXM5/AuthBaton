use crate::claude_desktop::DesktopIdentity;
use crate::claude_desktop_relay::Missing;
use crate::credentials::{Bundle, Metadata, NativeStore, SIGNED_OUT, external_client_running};
use crate::login::LoginManager;
use crate::maintenance::{Outcome, Quota, Work};
use crate::platform::{Platform, Result, private_dir, random_id};
use crate::status::{Sources, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub provider: String,
    pub label: String,
    pub metadata: Option<Metadata>,
    pub native: bool,
    pub automatic: bool,
    pub state: String,
    pub message: String,
    pub last_local: Option<u64>,
    pub last_online: Option<u64>,
    pub last_refresh: Option<u64>,
    pub next_check: u64,
    pub failures: u32,
    pub quota: Vec<Quota>,
    pub pending_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmup: Option<crate::warmup::Plan>,
    /// A switched-off plan keeps its settled slot here, under its own key so a build without this
    /// field reads warm-up as off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warmup_off: Option<crate::warmup::Plan>,
}
impl Account {
    /// A row with no login and nothing recorded yet. Whether it is the default login, whether it
    /// is maintained, its state, its next check and its warm-up differ from one kind of row to
    /// the next, so whoever makes a row names those itself.
    fn new(id: String, provider: &str, label: String) -> Self {
        Self {
            id,
            provider: provider.into(),
            label,
            metadata: None,
            native: false,
            automatic: false,
            state: "saved".into(),
            message: String::new(),
            last_local: None,
            last_online: None,
            last_refresh: None,
            next_check: 0,
            failures: 0,
            quota: vec![],
            pending_profile: None,
            warmup: None,
            warmup_off: None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Switch {
    provider: String,
    target: String,
    previous: Option<String>,
    #[serde(default)]
    desktop: bool,
}
#[derive(Serialize, Deserialize)]
struct Database {
    version: u8,
    accounts: Vec<Account>,
    switch: Option<Switch>,
    #[serde(default)]
    desktop: crate::desktop::Config,
    #[serde(default)]
    reset_attempts: Vec<crate::resets::Attempt>,
    #[serde(default)]
    automation: crate::automation::Store,
    /// The person's use of Claude, for automatic warm-up (DB v11).
    #[serde(default)]
    activity: crate::habit::Activity,
}
struct Job {
    id: String,
    handle: JoinHandle<JobResult>,
    cancel: Arc<AtomicBool>,
}
enum JobResult {
    Check(Box<Outcome>),
    Observed(Bundle, Option<&'static str>),
    ReadError(&'static str),
    Recovery(Result<(Bundle, bool)>),
    Switch(Result<Option<Bundle>>),
}
#[derive(Clone)]
struct CheckRequest {
    id: String,
    online: bool,
}
pub struct Accounts {
    root: PathBuf,
    platform: Platform,
    db: Database,
    home: PathBuf,
    sources: Sources,
    codex: Option<PathBuf>,
    job: Option<Job>,
    active_check: Option<CheckRequest>,
    check_queue: VecDeque<CheckRequest>,
    pending_login: Option<String>,
    last_scan: u64,
    // Routine scans use wall-clock seconds, like their deadlines. A committed
    // account change invalidates the current pass even within the same second.
    maintenance_at: Cell<Option<u64>>,
    pub notice: Option<String>,
    unsaved: HashMap<String, (Bundle, Bundle)>,
    storage_fault: Cell<bool>,
    client_running: fn(&str) -> bool,
    desktop: crate::desktop::Runtime,
    quota: crate::quota::Runtime,
    warmup: crate::warmup::Runtime,
    client_sources: Vec<crate::clients::Source>,
    clients_checked_at: Option<u64>,
    pi_last_access: Option<(String, u64)>,
    cloud: crate::cloud::Runtime,
    cloud_native_next: u64,
    external: crate::external::Runtime,
    reset_job: Option<(String, JoinHandle<crate::resets::Outcome>)>,
    automation: crate::automation::Runtime,
    claude_mod: crate::claude_mod::Runtime,
    claude_logs: crate::claude_logs::Runtime,
    claude_desktop: crate::claude_desktop::Runtime,
    claude_desktop_relay: crate::claude_desktop_relay::Runtime,
    grok: crate::grok::Runtime,
    antigravity: crate::antigravity::Runtime,
    chrome_sync: crate::chrome_sync::Runtime,
    chrome_last_desktop_account: Option<String>,
    relay_last_sync: u64,
    relay_last_fingerprint: String,
    relay_pending_switch: Option<String>,
    /// Set by a check the moment it has saved a renewed Claude login: the access the relay lends
    /// is refused from then on, and the check itself goes on for two more requests.
    relay_renewed: Arc<AtomicBool>,
    /// When the relay's tokens were last re-read for a lease that waits for a renewed one.
    relay_wait_sync: Option<std::time::Instant>,
    /// The report of a refused terminal session that the write under way will answer.
    native_refusal: Option<u64>,
    /// When the access in the native store was last brought up to date for such a report.
    native_resynced: Option<std::time::Instant>,
    /// Since when the default account is looked at for a terminal session answered out of the
    /// grace and the time of its reading then, and when that last found that the login stays.
    native_grace: Option<(std::time::Instant, Option<u64>)>,
    native_grace_kept: Option<std::time::Instant>,
    network: crate::network_switch::Runtime,
    netwatch: crate::network_watch::Runtime,
    usage: crate::usage::Runtime,
    #[cfg(test)]
    reset_transport: Option<crate::codex_api::Transport>,
    #[cfg(test)]
    claude_reset_transport: Option<crate::claude_resets::Transport>,
    #[cfg(test)]
    native_override: Option<NativeStore>,
    #[cfg(test)]
    profile_transport: Option<crate::maintenance::Transport>,
}
impl Accounts {
    pub fn open(
        root: &Path,
        home: &Path,
        sources: Sources,
        codex: Option<PathBuf>,
    ) -> Result<Self> {
        private_dir(root)?;
        let bundled = std::env::current_exe()
            .map_err(|_| "找不到原生存储工具")?
            .with_file_name("credential-store");
        let platform = Platform {
            helper: crate::platform::install_helper(root, &bundled)?,
            recovery_wait: None,
            #[cfg(test)]
            fixture_keychain: false,
        };
        let mut manager = Self::with_platform(root, home, sources, codex, platform)?;
        // Only the real service reads and writes Claude desktop's files; tests build through
        // with_platform and keep it off.
        manager.claude_desktop = crate::claude_desktop::Runtime::start(root);
        manager.claude_desktop_relay = crate::claude_desktop_relay::Runtime::start(root, home);
        manager.grok = crate::grok::Runtime::start(root, home, manager.platform.clone());
        manager.antigravity =
            crate::antigravity::Runtime::start(root, home, manager.platform.clone());
        manager.chrome_sync =
            crate::chrome_sync::Runtime::start(root, home, manager.platform.clone());
        // Only the real service switches networks; the hotspot helper ships beside it.
        let hotspot = bundled.with_file_name("hotspot-helper");
        manager.network = crate::network_switch::Runtime::start(
            root,
            manager.platform.clone(),
            hotspot.is_file().then_some(hotspot),
            manager.sources.codex_home.clone(),
        );
        manager.netwatch = crate::network_watch::Runtime::start();
        manager.usage = crate::usage::Runtime::start(root, now());
        if let Ok(store) = manager.native("claude")
            && let Some(config) = store.settings.as_deref().and_then(Path::parent)
        {
            manager.claude_logs = crate::claude_logs::Runtime::start(config.join("projects"));
        }
        manager.keep_claude_sessions();
        Ok(manager)
    }
    /// With two Claude accounts or more, Claude Code's default login gets switched under its
    /// running sessions; setting this at startup reaches sessions opened before the next switch.
    fn keep_claude_sessions(&self) {
        if self
            .db
            .accounts
            .iter()
            .filter(|a| a.provider == "claude")
            .count()
            >= 2
            && let Ok(native) = self.native("claude")
        {
            native.keep_sessions_on_switch();
        }
    }
    fn with_platform(
        root: &Path,
        home: &Path,
        sources: Sources,
        codex: Option<PathBuf>,
        platform: Platform,
    ) -> Result<Self> {
        let value = platform.load_db(&root.join("accounts.sqlite3"))?;
        let mut before_auto_order = false;
        let mut before_auto_warmup = false;
        let mut db: Database = match value {
            Some(mut value) => {
                let version = value["version"].as_u64().ok_or("账号数据库格式无效")?;
                if !(1..=11).contains(&version) {
                    return Err("账号数据库版本不受支持，未覆盖原内容");
                }
                if version <= 7
                    && let Some(config) = value.pointer_mut("/automation/config")
                {
                    *config = serde_json::to_value(crate::automation::Config::from_legacy(
                        config.clone(),
                        version,
                    )?)
                    .map_err(|_| "无法迁移旧版额度策略")?;
                }
                // DB v8 had one relay switch for Codex and Claude; each keeps what it was.
                if version == 8
                    && let Some(enabled) = value.pointer_mut("/automation/config/enabled")
                {
                    let on = enabled.as_bool().ok_or("账号数据库格式无效")?;
                    *enabled = json!({"codex": on, "claude": on});
                }
                before_auto_order = version <= 9;
                before_auto_warmup = version <= 10;
                serde_json::from_value(value).map_err(|_| "账号数据库格式无效")?
            }
            None => Database {
                version: 11,
                accounts: vec![],
                switch: None,
                desktop: crate::desktop::Config::default(),
                reset_attempts: vec![],
                automation: crate::automation::Store::default(),
                activity: crate::habit::Activity::default(),
            },
        };
        db.version = 11;
        // Use is recorded from the first start that knows it; days before are unknown, not idle.
        if db.activity.since == 0 {
            db.activity.since = now();
        }
        db.automation.config.validate()?;
        // DB v10 brought auto order, on for Claude: a relay already on is told once, and gets the
        // shortest stay before its first switch back, so the notice comes first.
        if before_auto_order {
            db.automation.order_notice = db.automation.config.enabled.claude;
            db.automation.last_switch = crate::auto_order::Tools {
                codex: Some(now()),
                claude: Some(now()),
            };
        }
        // A POST is only possible after its Attempt is durable. Orphan admission, NotSent and
        // NoCredit receipts prove no consumption and must not lock an account's reset indefinitely.
        // A switch latch has no Attempt; it holds until the account's quota recovers.
        db.automation.latches.retain(|id, latch| {
            latch.kind == crate::automation::LatchKind::Switch
                || db.reset_attempts.iter().any(|a| {
                    a.account_id == *id
                        && a.request_id == latch.request_id
                        && !matches!(
                            a.outcome,
                            crate::resets::Outcome::NotSent | crate::resets::Outcome::NoCredit
                        )
                })
        });
        if let Some(run) = &mut db.automation.run {
            run.phase = crate::automation::Phase::Attention;
            db.automation.config.enabled.codex = false;
            db.automation.last_message =
                "上次自动流程被中断；请核对桌面会话后结束此流程，不会自动重放中断或接续".into();
        }
        for attempt in &mut db.reset_attempts {
            if attempt.outcome == crate::resets::Outcome::Pending {
                attempt.outcome = crate::resets::Outcome::Unknown;
                if let Some(execution) = attempt.executions.last_mut() {
                    execution.outcome = crate::resets::Outcome::Unknown;
                    // A restart is not evidence of when the remote request finished.
                    execution.finished_at = None;
                }
            }
        }
        let fable_at = db.automation.fable_at;
        let mut manager = Self {
            root: root.into(),
            platform,
            db,
            home: home.into(),
            sources,
            codex,
            job: None,
            active_check: None,
            check_queue: VecDeque::new(),
            pending_login: None,
            last_scan: 0,
            maintenance_at: Cell::new(None),
            notice: None,
            unsaved: HashMap::new(),
            storage_fault: Cell::new(false),
            client_running: external_client_running,
            desktop: crate::desktop::Runtime::default(),
            quota: crate::quota::Runtime::default(),
            warmup: crate::warmup::Runtime::default(),
            client_sources: vec![],
            clients_checked_at: None,
            pi_last_access: None,
            cloud: crate::cloud::Runtime::open(root)?,
            cloud_native_next: 0,
            external: crate::external::Runtime::open(root)?,
            reset_job: None,
            automation: crate::automation::Runtime::default(),
            claude_mod: crate::claude_mod::Runtime {
                fable_at,
                ..Default::default()
            },
            claude_logs: crate::claude_logs::Runtime::off(),
            claude_desktop: crate::claude_desktop::Runtime::off(),
            claude_desktop_relay: crate::claude_desktop_relay::Runtime::off(),
            grok: Default::default(),
            antigravity: crate::antigravity::Runtime::off(),
            chrome_sync: crate::chrome_sync::Runtime::off(),
            chrome_last_desktop_account: None,
            relay_last_sync: 0,
            relay_last_fingerprint: String::new(),
            relay_pending_switch: None,
            relay_renewed: Arc::new(AtomicBool::new(false)),
            relay_wait_sync: None,
            native_refusal: None,
            native_resynced: None,
            native_grace: None,
            native_grace_kept: None,
            network: crate::network_switch::Runtime::off(),
            netwatch: crate::network_watch::Runtime::off(),
            usage: crate::usage::Runtime::off(),
            #[cfg(test)]
            reset_transport: None,
            #[cfg(test)]
            claude_reset_transport: None,
            #[cfg(test)]
            native_override: None,
            #[cfg(test)]
            profile_transport: None,
        };
        for account in &mut manager.db.accounts {
            if account.provider == "claude" && account.native && account.state == "delegated" {
                account.state = if account.last_online.is_some() {
                    "healthy"
                } else {
                    "saved"
                }
                .into();
                account.message = "原生账号已支持协同维护；由自动维护开关决定".into();
                account.next_check = now() + 1;
            }
            // An interrupted Claude check, or a result that only lived in memory, may have consumed
            // a grant whose response is gone; reconcile it like any unanswered request.
            if account.provider == "claude"
                && (account.state == "checking" || (account.state == "unsaved" && !account.native))
            {
                account.state = "uncertain".into();
                account.message = crate::claude::UNCERTAIN.into();
            } else if account.state == "checking" {
                // Often a shutdown cutting a check off (the user, 11-29). The check first takes
                // back a login the CLI renewed in its profile (`codex_leftover`), so one under
                // automatic maintenance checks again now; otherwise a person starts that check.
                if account.automatic {
                    account.state = "retry".into();
                    account.message = "上次检查被中断，正在重新检查".into();
                    account.next_check = now();
                } else {
                    account.state = "attention".into();
                    account.message = "上次检查被中断，请手动检查一次".into();
                }
            }
        }
        // Desktop switches no longer keep a journal (an older version may have left one): the poll
        // reads the desktop and the default file again and finishes a login the desktop took.
        if manager.db.switch.as_ref().is_some_and(|s| s.desktop) {
            manager.db.switch = None;
        }
        // No login survives a restart: keep a staged result that can still be saved, drop the rest.
        let pending: Vec<String> = manager
            .db
            .accounts
            .iter()
            .filter(|a| a.pending_profile.is_some())
            .map(|a| a.id.clone())
            .collect();
        for id in pending {
            if matches!(manager.staged_login(&id), Ok(Some(_))) {
                let a = manager.db.accounts.iter_mut().find(|a| a.id == id).unwrap();
                a.state = "attention".into();
                a.message = "上次登录已完成但未保存，请点「本地检查」保存".into();
            } else if let Err(message) = manager.discard_login(&id, None) {
                manager.notice = Some(message.into());
            }
        }
        let mut renamed = false;
        for index in 0..manager.db.accounts.len() {
            renamed |= manager.unmask(index);
        }
        if before_auto_warmup {
            manager.warmup_migrate();
            renamed = true;
        }
        if renamed {
            // A failed save shows as the storage notice; the names are worked out again next start.
            let _ = manager.save();
        }
        Ok(manager)
    }
    /// Builds before 0.32 kept only a masked email: read the full one from the saved login again, and
    /// name an account nobody named after it.
    fn unmask(&mut self, index: usize) -> bool {
        let id = self.db.accounts[index].id.clone();
        let masked = self.db.accounts[index]
            .metadata
            .as_ref()
            .is_some_and(|m| m.display.contains("***@"));
        let mut changed = false;
        if masked
            && let Ok(Some(value)) = self.platform.vault_read_optional(&id)
            && let Ok(bundle) = Bundle::decode(value)
            && let Ok(saved) = bundle.metadata()
            && let Some(metadata) = self.db.accounts[index].metadata.as_mut()
            && metadata.owner == saved.owner
        {
            metadata.display = saved.display;
            changed = true;
        }
        name_after_email(&mut self.db.accounts[index]) || changed
    }
    fn save(&self) -> Result<()> {
        let result = self.platform.save_db(
            &self.root.join("accounts.sqlite3"),
            &serde_json::to_value(&self.db).unwrap(),
        );
        match result {
            Ok(()) => {
                self.warmup.dirty.set(None);
                self.maintenance_at.set(None);
                self.external.rows_changed();
            }
            Err(_) => self.storage_fault.set(true),
        }
        result
    }
    /// Any row, the cloud's included; work that may renew uses `local_index`.
    fn index(&self, id: &str) -> Result<usize> {
        self.db
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or("账号不存在")
    }
    /// Claude accounts with a login of their own here, each with the account and organization
    /// UUID of its owner.
    fn local_claude_owners(&self) -> impl Iterator<Item = (&Account, &str, &str)> {
        self.db.accounts.iter().filter_map(|a| {
            if a.provider != "claude" || self.is_external(&a.id) {
                return None;
            }
            let (account, org) = parse_claude_owner(&a.metadata.as_ref()?.owner)?;
            Some((a, account, org))
        })
    }
    fn ensure_idle(&self) -> Result<()> {
        self.ensure_check_admission()?;
        if self.job.is_some() || !self.check_queue.is_empty() {
            return Err("已有账号操作正在进行，请稍后重试");
        }
        Ok(())
    }
    /// A relay batch at work: a bridge call in flight, or a run from preparing to resuming. A run
    /// stopped for the person to check holds back only the next Codex desktop switch: quota, checks,
    /// renewals and cloud work go on, for Claude and for every other account.
    fn automation_busy(&self) -> bool {
        self.automation.job.is_some()
            || self
                .db
                .automation
                .run
                .as_ref()
                .is_some_and(|r| r.phase != crate::automation::Phase::Attention)
    }
    fn ensure_check_admission(&self) -> Result<()> {
        if self.automation_busy() {
            return Err("自动换号正在进行；请稍后重试");
        }
        // Only a transfer, removal, pairing or leaving holds work back; routine cloud reads do not.
        if self.cloud.job.is_some() {
            return Err("云端正在转换、移除账号或断开配对，请稍后重试");
        }
        if self.storage_fault.get() {
            return Err("账号数据库保存失败，已暂停变更；修复存储后重新连接服务");
        }
        if (self.job.is_some() && self.active_check.is_none())
            || self.reset_job.is_some()
            || self.pending_login.is_some()
            || self.desktop.job.is_some()
            || self.desktop.refresh.is_some()
        {
            return Err("已有账号操作正在进行，请稍后重试");
        }
        if self.db.switch.is_some() {
            return Err("请先恢复上次切换的登录状态");
        }
        Ok(())
    }
    fn native(&self, provider: &str) -> Result<NativeStore> {
        #[cfg(test)]
        if let Some(native) = &self.native_override
            && native.provider == provider
        {
            return Ok(native.clone());
        }
        match provider {
            "codex" => NativeStore::codex(&self.sources.codex_home, false),
            "claude" => NativeStore::claude(
                &self.home,
                std::env::var_os("CLAUDE_CONFIG_DIR")
                    .as_deref()
                    .map(Path::new),
                std::env::var("CLAUDE_SECURESTORAGE_CONFIG_DIR")
                    .ok()
                    .as_deref(),
            ),
            _ => Err("不支持的账号类型"),
        }
    }
    fn staging(&self, provider: &str, id: &str) -> Result<NativeStore> {
        let path = self.root.join("profiles").join(id);
        private_dir(&path)?;
        if provider == "codex" {
            NativeStore::codex(&path, true)
        } else {
            NativeStore::claude(&self.home, Some(&path), None)
        }
    }
    /// The login work on this account sends. A cloud row has only its leased access, without a
    /// refresh token.
    fn bundle(&self, account: &Account) -> Result<Bundle> {
        if let Some(cloud_id) = self.cloud_lease_id(&account.id) {
            return self.cloud.lease_bundle(cloud_id);
        }
        if let Some(leased) = self.external_bundle(&account.id) {
            return leased;
        }
        let native = account
            .native
            .then(|| self.native(&account.provider))
            .transpose()?;
        read_account_bundle(&self.platform, account, native.as_ref(), None)
    }
    /// The profile request that tells whose a Claude credential is; tests answer it themselves.
    fn profile_lookup(&self) -> crate::maintenance::Transport {
        #[cfg(test)]
        return self
            .profile_transport
            .unwrap_or(|_, _, _, _| Err("test transport not configured"));
        #[cfg(not(test))]
        crate::maintenance::http
    }
    /// Whose account the default Claude login is. The identity file beside its credential is
    /// shared, and a Claude desktop Code session writes its own account there, so the file is
    /// believed only for the current account or one not registered here. For another registered
    /// account, a saved copy of the same credential, or else `lookup`, must say whose it is.
    fn place_claude_login(
        &self,
        login: Bundle,
        lookup: Option<crate::maintenance::Transport>,
    ) -> Result<Bundle> {
        let owner = login.metadata()?.owner;
        // An external row has no login here: a native login of that account is this Mac's own.
        let registered = |owner: &str| {
            self.db.accounts.iter().find(|a| {
                a.provider == "claude"
                    && !self.is_external(&a.id)
                    && a.metadata.as_ref().is_some_and(|m| m.owner == owner)
            })
        };
        if registered(&owner).is_none_or(|a| a.native) {
            return Ok(login);
        }
        let saved = |a: &Account| {
            self.platform
                .vault_read(&a.id)
                .and_then(Bundle::decode)
                .ok()
        };
        if let Some(copy) = self
            .db
            .accounts
            .iter()
            .filter(|a| a.provider == "claude")
            .filter_map(saved)
            .find(|b| b.credential == login.credential)
        {
            return Ok(Bundle {
                identity: copy.identity,
                ..login
            });
        }
        let found = crate::maintenance::claude_owner(lookup.ok_or(IDENTITY_UNCONFIRMED)?, &login)?;
        if found == owner {
            return Ok(login);
        }
        let copy = registered(&found)
            .and_then(saved)
            .ok_or("Claude 默认登录属于未登记的账号，身份记录却写着另一个账号；请在官方客户端重新登录后再纳管")?;
        Ok(Bundle {
            identity: copy.identity,
            ..login
        })
    }
    fn account_usage(&self, account: &Account, paused: bool) -> Value {
        let time = now();
        let mut usage = json!(self.quota.snapshot(
            &account.id,
            time,
            quota_eligible(account) && !paused
        ));
        if account.provider == "codex"
            && let Some(mut credits) = self.quota.codex_credits(&account.id, time)
        {
            credits.subscription_exhausted = self
                .strategy_observation(account)
                .is_some_and(|o| o.remaining == 0.0);
            usage["codex_credits"] = json!(credits);
        }
        usage
    }
    pub fn snapshot(&self) -> Value {
        // Persisted identity keys never cross the UI boundary.
        let paused = self.quota_paused().is_some();
        let accounts:Vec<Value>=self.db.accounts.iter().map(|a|{let login=self.login_metadata(a);json!({"id":a.id,"provider":a.provider,"label":a.label,"identity":a.metadata.as_ref().map(|m|&m.display),"plan":a.metadata.as_ref().map(|m|&m.plan),"expires_at":a.metadata.as_ref().and_then(|m|m.expires_at),"refresh_expires_at":login.as_ref().and_then(|m|m.refresh_expires_at),"native":a.native,"automatic":a.automatic,"renewal_mode":if a.provider=="claude" && a.native{Some("claude_coordinated")}else{None},"state":a.state,"message":a.message,"staged":a.pending_profile.is_some()&&a.state=="attention","check_status":if self.active_check.as_ref().is_some_and(|r|r.id==a.id){Some("running")}else if self.check_queue.iter().any(|r|r.id==a.id){Some("queued")}else{None},"check_online":self.active_check.as_ref().filter(|r|r.id==a.id).or_else(||self.check_queue.iter().find(|r|r.id==a.id)).map(|r|r.online),"last_local":a.last_local,"last_online":a.last_online,"last_refresh":a.last_refresh,"next_check":a.next_check,"quota":a.quota,"login_notice":if self.is_external(&a.id){self.external_login_notice(a)}else{crate::clients::login_notice(&a.provider,login.as_ref(),now())},"reset":self.db.reset_attempts.iter().rev().find(|attempt|attempt.account_id==a.id).map(|attempt|attempt.snapshot(a.provider=="codex")),"usage":self.account_usage(a,paused),"warmup":self.warmup_view(a),"cloud":self.cloud_view(a),"external":self.external_view(a)})}).collect();
        // An external account read only through a setup-token has no quota to wait for.
        let accounts: Vec<Value> = accounts
            .into_iter()
            .map(|mut a| {
                if a["external"]["quota_readable"] == false {
                    a["usage"]["state"] = json!("unavailable");
                    a["usage"]["message"] = a["external"]["reason"].clone();
                    a["usage"]["refreshing"] = json!(false);
                }
                a
            })
            .collect();
        let mut desktop_snapshot = self.claude_desktop.snapshot(|uuid| {
            self.local_claude_owners()
                .find(|(_, account, _)| *account == uuid)
                .map(|(a, ..)| a.id.clone())
        });
        if let Some(obj) = desktop_snapshot.as_object_mut() {
            obj.insert(
                "code_relay".into(),
                self.claude_desktop_relay
                    .snapshot(self.claude_desktop.code_relay_enabled()),
            );
            let desktop_id = self.claude_desktop.desktop_identity();
            obj.insert(
                "chrome_sync".into(),
                self.chrome_sync
                    .snapshot(self.claude_desktop.chrome_sync_enabled(), desktop_id.as_ref()),
            );
        }
        json!({"accounts":accounts,"clients":self.clients_snapshot(),"busy":self.job.is_some()||!self.check_queue.is_empty()||self.pending_login.is_some()||self.reset_job.is_some()||self.automation_busy(),"checks_blocked":self.ensure_check_admission().is_err(),"recovery_needed":self.db.switch.is_some(),"notice":if self.storage_fault.get(){Some("账号数据库保存失败；已暂停账号变更和自动维护")}else{self.notice.as_deref()},"maintenance_running":!self.storage_fault.get(),"desktop":self.desktop_snapshot(),"strategy":self.strategy_snapshot(),"claude_mod":self.claude_mod.snapshot(),"network":self.network.snapshot(),"claude_desktop":desktop_snapshot,"external":self.external_snapshot(),"antigravity":self.antigravity.snapshot(now()),"grok":self.grok.snapshot(&self.cloud)})
    }
    pub fn grok(&mut self, request: crate::grok::Request) -> Result<()> {
        if self.storage_fault.get() {
            return Err("账号存储异常");
        }
        self.grok.command(request, &self.cloud)
    }
    pub fn antigravity(&mut self, command: crate::antigravity::Command<'_>) -> Result<()> {
        self.maintenance_at.set(None);
        if command.action.starts_with("cloud_") && !self.cloud.config.paired {
            return Err("先在「个人云端」页配对认证中心");
        }
        self.antigravity.command(command, now())
    }
    pub fn claude_desktop(&mut self, command: crate::claude_desktop::Command<'_>) -> Result<()> {
        self.maintenance_at.set(None);
        match command.action {
            "code_relay" => {
                let on = command.enabled.ok_or("缺少无感换号开关")?;
                if !on {
                    self.claude_desktop.set_code_relay_config(false)?;
                    self.relay_pending_switch = None;
                    self.sync_claude_desktop_relay(true);
                    return Ok(());
                }
                if !command.confirm {
                    return Err("需要确认后才能开启 Claude 桌面 Code 无感换号");
                }
                let state = self.claude_desktop_relay.refresh_install_state();
                match state {
                    crate::claude_desktop_relay::InstallState::BlockedRemote => {
                        return Err("当前组织启用了云端托管策略，无法使用本机插件注册");
                    }
                    crate::claude_desktop_relay::InstallState::Installed => {
                        self.claude_desktop.set_code_relay_config(true)?;
                        self.sync_claude_desktop_relay(true);
                    }
                    crate::claude_desktop_relay::InstallState::NotInstalled
                    | crate::claude_desktop_relay::InstallState::NeedsUpdate => {
                        self.claude_desktop_relay.start_install(true)?;
                    }
                }
                Ok(())
            }
            "code_relay_install" => {
                if !command.confirm {
                    return Err("需要确认后才能安装或更新系统插件");
                }
                let auto_enable = self.claude_desktop.code_relay_enabled();
                self.claude_desktop_relay.start_install(auto_enable)
            }
            "code_relay_uninstall" => {
                if !command.confirm {
                    return Err("需要确认后才能卸载系统插件");
                }
                let _ = self.claude_desktop.set_code_relay_config(false);
                self.relay_pending_switch = None;
                self.claude_desktop_relay.start_uninstall()
            }
            "chrome_sync" => {
                let on = command.enabled.ok_or("缺少 Chrome 同步开关")?;
                if !on {
                    self.claude_desktop.set_chrome_sync_config(false)?;
                    return Ok(());
                }
                if !command.confirm {
                    return Err("需要确认后才能开启 Chrome 登录同步");
                }
                self.chrome_sync.install()?;
                self.claude_desktop.set_chrome_sync_config(true)?;
                Ok(())
            }
            "chrome_sync_install" => {
                if !command.confirm {
                    return Err("需要确认后才能安装 Chrome 同步扩展");
                }
                self.chrome_sync.install()
            }
            "chrome_sync_uninstall" => {
                if !command.confirm {
                    return Err("需要确认后才能卸载 Chrome 同步扩展");
                }
                let _ = self.claude_desktop.set_chrome_sync_config(false);
                self.chrome_sync.uninstall()
            }
            "chrome_sync_capture" => self.chrome_sync.capture_current(),
            "chrome_sync_clear_login" => self.chrome_sync.clear_for_login(),
            "chrome_sync_now" => {
                let desktop_id = self.claude_desktop.desktop_identity();
                let (target_uuid, target_org) = if let Some(handle) = command.account {
                    let uuid = self
                        .claude_desktop
                        .resolve_account_handle(handle)
                        .or_else(|| self.chrome_sync.resolve_saved_handle(handle))
                        .ok_or("找不到目标账号")?;
                    let org = desktop_id
                        .as_ref()
                        .filter(|d| d.account_uuid == uuid)
                        .and_then(|d| d.org_uuid.clone());
                    (uuid, org)
                } else {
                    let desk = desktop_id.ok_or("当前没有检测到 Claude 桌面登录账号")?;
                    (desk.account_uuid, desk.org_uuid)
                };
                self.chrome_sync
                    .sync_to_account(&target_uuid, target_org.as_deref())
            }
            "chrome_sync_forget" => {
                if !command.confirm {
                    return Err("需要确认后才能移除已保存的 Chrome 网页会话");
                }
                let handle = command.account.ok_or("缺少目标账号")?;
                self.chrome_sync.forget_account_by_handle(handle)
            }
            _ => self.claude_desktop.command(command),
        }
    }
    pub fn import(&mut self, provider: &str, label: &str) -> Result<()> {
        self.ensure_idle()?;
        let native = self.native(provider)?;
        let bundle = if provider == "claude" {
            // The store can exist without a login: Claude 桌面's Code and Cowork keep their own
            // entries (mcpOAuth, coworkRemoteDevice) there but never the CLI login.
            let login = native.login(&self.platform)?.ok_or(NO_CLAUDE_CLI_LOGIN)?;
            self.place_claude_login(login, Some(self.profile_lookup()))?
        } else {
            native.read(&self.platform)?
        };
        self.adopt_native(bundle, label)?;
        self.save()
    }
    pub fn import_codex_file(&mut self, path: &Path, label: &str) -> Result<()> {
        self.ensure_idle()?;
        if !path.is_absolute() {
            return Err("请提供认证 JSON 文件的绝对路径");
        }
        let path = std::fs::canonicalize(path).map_err(|_| "认证文件不存在或不可访问")?;
        if path.extension().is_none_or(|extension| extension != "json") {
            return Err("仅支持导入认证 JSON 文件");
        }
        let bundle = Bundle {
            provider: "codex".into(),
            credential: crate::platform::read_json(&path)?.ok_or("认证文件不存在")?,
            identity: Value::Null,
        };
        let metadata = bundle.metadata()?;
        let native = std::fs::canonicalize(self.sources.codex_home.join("auth.json"))
            .is_ok_and(|current| current == path)
            && self.native("codex")?.mode == "file";
        let cloud = &self.cloud.config.bindings;
        let external = &self.external.config.rows;
        if !native
            && let Some(account) = self.db.accounts.iter_mut().find(|a| {
                a.metadata
                    .as_ref()
                    .is_some_and(|m| m.owner == metadata.owner)
                    && !cloud.get(&a.id).is_some_and(|b| b.cloud())
                    && !external.contains_key(&a.id)
            })
        {
            // A backup file must not replace a previously managed credential generation.
            account.automatic = false;
            return self.save();
        }
        self.save_import(bundle, label, native, Some(false))?;
        self.save()
    }
    fn adopt_native(&mut self, bundle: Bundle, label: &str) -> Result<()> {
        self.save_import(bundle, label, true, None)
    }
    fn save_import(
        &mut self,
        bundle: Bundle,
        label: &str,
        native: bool,
        automatic: Option<bool>,
    ) -> Result<()> {
        let metadata = bundle.metadata()?;
        // A cloud or external row has no login of its own here: a full login of that account is
        // another one.
        let found = self.db.accounts.iter().position(|a| {
            a.metadata
                .as_ref()
                .is_some_and(|m| m.owner == metadata.owner)
                && self.cloud_binding(&a.id).is_none()
                && !self.is_external(&a.id)
        });
        let mut account = if let Some(index) = found {
            self.db.accounts[index].clone()
        } else {
            Account {
                native: false,
                automatic: true,
                state: "saved".into(),
                next_check: now() + 60,
                warmup: warmup_accounts::new_warmup(&bundle.provider),
                ..Account::new(
                    random_id()?,
                    &bundle.provider,
                    // A blank import name defaults to the login email, which stays true after
                    // switching.
                    valid_label(if label.trim().is_empty() {
                        &metadata.display
                    } else {
                        label
                    })?,
                )
            }
        };
        account.native = native;
        if let Some(automatic) = automatic {
            account.automatic = automatic;
        }
        account.metadata = Some(metadata);
        account.last_local = Some(now());
        account.state = "saved".into();
        account.message = if automatic == Some(false) {
            "已从文件导入；自动维护已关闭，未执行在线检查或刷新"
        } else {
            "当前原生登录已纳管；尚未在线验证"
        }
        .into();
        // Publish only after the credential commit and readback have succeeded.
        self.platform.vault_write(&account.id, &bundle.encoded())?;
        for a in &mut self.db.accounts {
            if native && a.provider == bundle.provider {
                a.native = false;
            }
        }
        if let Some(index) = found {
            self.db.accounts[index] = account;
        } else {
            self.db.accounts.push(account);
        }
        Ok(())
    }
    pub fn begin_login(
        &mut self,
        provider: &str,
        label: &str,
        existing: Option<&str>,
        login: &mut LoginManager,
    ) -> Result<()> {
        self.ensure_idle()?;
        if !matches!(provider, "codex" | "claude") {
            return Err("不支持的账号类型");
        }
        if let Some(id) = existing {
            if self.is_external(id) {
                return Err(external_accounts::SOURCE_ONLY);
            }
            // 重新登录 of a cloud row is 更新云端登录: the new login replaces the cloud's.
            if let Some(cloud_id) = self.cloud_lease_id(id) {
                let cloud_id = cloud_id.to_string();
                return self.begin_cloud_login(&cloud_id, login);
            }
            self.transfer_guard(id, false)?;
        }
        let binary = if provider == "codex" {
            self.codex
                .clone()
                .ok_or("未找到 Codex CLI：请安装 Codex CLI 或 Codex 桌面")?
        } else {
            self.sources
                .claude_bin
                .clone()
                .or_else(|| {
                    crate::desktop_claude(&self.home)
                        .into_iter()
                        .find(|p| p.is_file())
                })
                .ok_or("未找到 Claude CLI：请安装 Claude Code CLI，或在 Claude 桌面版先打开一次 Code 模式")?
        };
        // Whatever refuses the login comes before its staging directory is made.
        if let Some(id) = existing {
            let account = &self.db.accounts[self.index(id)?];
            if account.provider != provider {
                return Err("账号类型不一致");
            }
            if account.native && (self.client_running)(provider) {
                return Err(if provider == "claude" {
                    "Claude Code CLI 仍在运行。请保存工作，等任务结束并退出相关终端会话后重试。无需退出 Claude 桌面。"
                } else {
                    "重新登录当前账号前，请先结束任务并退出相关官方客户端"
                });
            }
        }
        let profile = random_id()?;
        let location = self.staging(provider, &profile)?;
        let index = if let Some(id) = existing {
            self.index(id)?
        } else {
            self.db.accounts.push(Account {
                native: false,
                automatic: true,
                state: "pending".into(),
                message: "等待官方登录".into(),
                next_check: now() + 60,
                warmup: warmup_accounts::new_warmup(provider),
                ..Account::new(
                    random_id()?,
                    provider,
                    // No name yet: the login's email replaces the placeholder once it is saved.
                    valid_label(if label.trim().is_empty() {
                        placeholder_label(provider)
                    } else {
                        label
                    })?,
                )
            });
            self.db.accounts.len() - 1
        };
        let id = self.db.accounts[index].id.clone();
        let previous = self.db.accounts[index].pending_profile.replace(profile);
        self.save()?;
        if let Err(message) = login.start(provider, &binary, &location.directory) {
            // The official login never started, so nothing may wait on it.
            self.discard_login(&id, previous)?;
            return Err(message);
        }
        self.pending_login = Some(id);
        // The login staged before gives way to this one, and nothing else names its staging now.
        if let Some(previous) = previous
            && self.clear_staging(provider, &previous).is_err()
        {
            self.notice =
                Some("上一次的临时授权未能清理，不影响这次登录；可在钥匙串中手动删除".into());
        }
        Ok(())
    }
    /// Clears what a login attempt left in its staging: the credential, then the directory.
    fn clear_staging(&self, provider: &str, profile: &str) -> Result<()> {
        let staging = self.staging(provider, profile)?;
        staging.remove_staging(&self.platform)?;
        remove_owned_profile(&staging.directory)
    }
    /// Ends a login attempt that left nothing to save: its staging goes, and an account that
    /// never received an identity goes with it, so no account is left waiting on the attempt.
    fn discard_login(&mut self, id: &str, restore: Option<String>) -> Result<()> {
        let index = self
            .db
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or("账号不存在")?;
        let account = self.db.accounts[index].clone();
        if let Some(profile) = &account.pending_profile {
            self.clear_staging(&account.provider, profile)?;
        }
        if account.metadata.is_none() {
            self.db.accounts.remove(index);
            if self.cloud.config.reauthorizations.remove(id).is_some() {
                self.cloud.save()?;
            }
        } else {
            self.db.accounts[index].pending_profile = restore;
        }
        self.save()
    }
    pub fn finish_login(&mut self, login: &mut LoginManager) {
        let Some(id) = self.pending_login.clone() else {
            return;
        };
        if login.state.as_ref().is_some_and(|s| s.active()) {
            return;
        }
        self.pending_login = None;
        let result = self.capture_login(&id);
        if let Err(message) = result {
            // A staged login is kept only while it can still be saved, e.g. once the official
            // client quits; a cancelled, failed or foreign login leaves the account as it was.
            if matches!(self.staged_login(&id), Ok(Some(_))) {
                if let Ok(index) = self.index(&id) {
                    self.db.accounts[index].state = "attention".into();
                    self.db.accounts[index].message = message.into();
                }
            } else if let Err(cleanup) = self.discard_login(&id, None) {
                self.notice = Some(cleanup.into());
            }
            if let Some(state) = &mut login.state {
                state.phase = "failed".into();
                state.message = message.into();
            }
        } else if let Some(state) = &mut login.state {
            state.phase = "succeeded".into();
            state.account_id = Some(id.clone());
            state.message = if self.cloud.config.reauthorizations.contains_key(&id) {
                "官方登录已完成；后台将核对身份并更新同一云端账号，请在「个人云端」查看交接结果。"
            } else if self.db.accounts.iter().any(|a| a.id == id && a.native) {
                "当前账号已重新登录并完成存储校验，请重新打开官方客户端。"
            } else {
                "账号已独立保存，未替换当前默认登录。可在账号列表中切换。"
            }
            .into();
        }
        if let Err(message) = self.save() {
            self.notice = Some(message.into());
        }
    }
    /// The login waiting in this account's staging, when it can still be saved to the account.
    fn staged_login(&self, id: &str) -> Result<Option<Bundle>> {
        let account = &self.db.accounts[self.index(id)?];
        let profile = account.pending_profile.as_ref().ok_or("没有待确认的登录")?;
        let Some(bundle) = self
            .staging(&account.provider, profile)?
            .login(&self.platform)?
        else {
            return Ok(None);
        };
        let metadata = bundle.metadata()?;
        let already_listed = self.db.accounts.iter().any(|a| {
            a.id != id
                && a.metadata
                    .as_ref()
                    .is_some_and(|m| m.owner == metadata.owner)
                && !self
                    .cloud
                    .config
                    .reauthorizations
                    .get(id)
                    .is_some_and(|cloud_id| {
                        self.cloud
                            .config
                            .bindings
                            .get(&a.id)
                            .and_then(|b| b.cloud_id.as_ref())
                            == Some(cloud_id)
                    })
        });
        if let Some(expected) = account
            .metadata
            .as_ref()
            .filter(|m| m.owner != metadata.owner)
        {
            // The full owner must match. Only the guidance depends on which part differs.
            if let (Some((before, _)), Some((after, _))) = (
                parse_claude_owner(&expected.owner),
                parse_claude_owner(&metadata.owner),
            ) {
                return Err(if before == after {
                    "Claude 账号相同，但授权的组织不同。原登录未更改。请重试并选回原来的团队或个人空间。"
                } else if already_listed {
                    "这次授权的是列表中的另一个 Claude 账号。原登录未更改。请重试并在浏览器里选回原账号。"
                } else {
                    "这次授权的 Claude 账号与原账号不同。原登录未更改。请重试，复制链接到无痕窗口，用原账号授权。"
                });
            }
            return Err("登录身份与所选账号不同；未覆盖原账号，请按新账号添加");
        }
        if already_listed {
            return Err("该身份已在列表中，请在原账号上重新登录");
        }
        Ok(Some(bundle))
    }
    fn capture_login(&mut self, id: &str) -> Result<()> {
        let index = self.index(id)?;
        let account = self.db.accounts[index].clone();
        let bundle = self
            .staged_login(id)?
            .ok_or("官方登录未完成，未取得新授权")?;
        let metadata = bundle.metadata()?;
        let mut backup = None;
        let replacing = if account.native {
            if (self.client_running)(&account.provider) {
                return Err("新授权已暂存，请退出官方客户端后点「本地检查」保存");
            }
            let target = self.native(&account.provider)?;
            let old = target.login(&self.platform)?;
            if let Some(old) = &old {
                if !old.same_owner(&bundle)? {
                    return Err("原生账号已变化，未应用重新登录结果");
                }
                let key = format!("backup-{}", random_id()?);
                self.platform.vault_write(&key, &old.encoded())?;
                backup = Some(key);
            }
            Some((target, old))
        } else {
            None
        };
        self.platform.vault_write(id, &bundle.encoded())?;
        if let Some((target, old)) = replacing {
            self.db.switch = Some(Switch {
                desktop: false,
                provider: account.provider.clone(),
                target: id.into(),
                previous: backup.clone(),
            });
            self.save()?;
            if let Some(old) = old {
                target.apply(&self.platform, &old, &bundle)?;
            } else {
                target.initialize(&self.platform, &bundle)?;
            }
            self.db.switch = None;
        }
        let a = &mut self.db.accounts[index];
        a.metadata = Some(metadata);
        name_after_email(a);
        a.last_local = Some(now());
        a.state = "saved".into();
        a.message = "账号已保存，等待在线检查".into();
        a.next_check = now() + 30;
        // The credential commits succeeded; the staging reference goes with the metadata commit.
        a.pending_profile = None;
        self.unsaved.remove(id);
        self.save()?;
        if let Some(key) = backup {
            let _ = self.platform.vault_delete(&key);
        }
        // The login is saved; a staging copy that fails to clear is leftover, not pending work.
        let profile = account.pending_profile.as_ref().unwrap();
        if self.clear_staging(&account.provider, profile).is_err() {
            self.notice = Some("新登录已保存，但临时授权未能清理；可在钥匙串中手动删除".into());
        }
        Ok(())
    }
    pub fn local_check(&mut self, id: &str) -> Result<()> {
        self.no_local_check(id)?;
        if self.db.accounts[self.index(id)?].pending_profile.is_some() {
            self.ensure_idle()?;
            self.capture_login(id)?;
            return self.save();
        }
        self.request_check(id, false)
    }
    pub fn request_check(&mut self, id: &str, online: bool) -> Result<()> {
        self.ensure_check_admission()?;
        if online && self.cloud_binding(id).is_some() {
            return self.check_cloud(id);
        }
        self.no_local_check(id)?;
        self.validate_check(id, online)?;
        // The official client renews the login it is using, and a check could renew it too. Started
        // anyway, the check would only observe and leave the account looking untouched.
        let account = &self.db.accounts[self.index(id)?];
        if online
            && account.native
            && account.provider != "claude"
            && !self.desktop_owns(id)
            && (self.client_running)(&account.provider)
        {
            return Err(CLIENT_RENEWS);
        }
        if self
            .active_check
            .as_ref()
            .is_some_and(|request| request.id == id)
            || self.check_queue.iter().any(|request| request.id == id)
        {
            return Ok(());
        }
        if self.job.is_none() && self.check_queue.is_empty() {
            return self.start_check(id, online, true);
        }
        self.check_queue.push_back(CheckRequest {
            id: id.into(),
            online,
        });
        Ok(())
    }
    fn validate_check(&self, id: &str, online: bool) -> Result<()> {
        let account = &self.db.accounts[self.local_index(id)?];
        // A newer credential held in memory must be written back, never superseded by a new grant.
        if online
            && (self.unsaved.contains_key(id)
                || (account.provider == "codex" && account.state == "unsaved"))
        {
            return Err("请先重试保存未提交的凭据，或重新登录；不会重复提交旧刷新凭据");
        }
        if account.pending_profile.is_some() {
            return Err("请先完成或读取此账号的登录结果");
        }
        Ok(())
    }
    fn start_next_check(&mut self) {
        if self.storage_fault.get() || self.db.switch.is_some() || self.automation_busy() {
            self.check_queue.clear();
            return;
        }
        if self.job.is_some() || self.ensure_check_admission().is_err() {
            return;
        }
        if let Some(request) = self.check_queue.pop_front()
            && let Err(message) = self.start_check(&request.id, request.online, true)
        {
            self.notice = Some(message.into());
        }
    }
    pub fn configure(
        &mut self,
        id: &str,
        label: Option<&str>,
        automatic: Option<bool>,
    ) -> Result<()> {
        self.ensure_idle()?;
        let index = self.index(id)?;
        if self.is_external(id) {
            return Err(external_accounts::SOURCE_ONLY);
        }
        self.transfer_guard(id, false)?;
        let cloud_id = self.cloud_lease_id(id).map(str::to_string);
        if automatic.is_some() && cloud_id.is_some() {
            return Err("云端续期的账号由云端维护，本机不能开关自动维护");
        }
        if let Some(label) = label {
            self.db.accounts[index].label = valid_label(label)?;
        }
        if let Some(value) = automatic {
            let a = &mut self.db.accounts[index];
            a.automatic = value;
            if value && !matches!(a.state.as_str(), "unsaved" | "uncertain" | "reauth") {
                a.next_check = now() + 1;
            }
        }
        self.save()?;
        // The cloud's name follows, so other Macs see it too.
        if let (Some(cloud_id), Some(_)) = (cloud_id, label) {
            let label = self.db.accounts[index].label.clone();
            let tag = format!("rename:{cloud_id}");
            self.cloud
                .start_light(&tag, self.platform.clone(), move |cfg, p| {
                    crate::cloud::rename(cfg, p, cloud_id, label)
                })?;
        }
        Ok(())
    }
    pub fn remove(&mut self, id: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err("请先确认从 AuthBaton 移除账号及其保存的凭据");
        }
        if self.is_external(id) {
            return Err(external_accounts::SOURCE_ONLY);
        }
        // A cloud row goes from the cloud first; this Mac drops it after.
        if self.cloud.config.bindings.contains_key(id) {
            return self.cloud_command("remove", None, None, Some(id), true);
        }
        self.ensure_idle()?;
        let Some(index) = self.db.accounts.iter().position(|account| account.id == id) else {
            return Ok(());
        };
        let account = self.db.accounts[index].clone();
        if account.native || self.db.desktop.selected.as_deref() == Some(id) {
            return Err("当前账号不能直接移除，请先切换到其他账号");
        }
        if self
            .db
            .reset_attempts
            .iter()
            .any(|attempt| attempt.account_id == id && attempt.outcome.unresolved())
        {
            return Err("此账号的额度重置结果待确认，请先重试上次操作");
        }
        self.quota.poll(now());
        if self.quota.is_running(id) {
            return Err("此账号正在查询额度，请等查完再移除");
        }
        self.warmup_finish();
        if self.warmup.running(id) {
            return Err("此账号正在发送预热，请等发完再移除");
        }
        // Keep the durable account ID until all owned secrets are gone. Missing Vault items
        // are already a successful delete, so a partial removal can be retried after restart.
        if let Some(profile) = &account.pending_profile {
            self.clear_staging(&account.provider, profile)?;
        }
        if account.provider == "codex" {
            remove_owned_profile(&self.root.join("profiles").join(format!("check-{id}")))?;
        }
        self.platform.vault_delete(id)?;
        if account.provider == "claude" {
            self.platform.vault_delete(&crate::claude::journal_id(id))?;
        }
        self.db.accounts.remove(index);
        let reset_attempts = self.db.reset_attempts.clone();
        self.db
            .reset_attempts
            .retain(|attempt| attempt.account_id != id);
        if self.save().is_err() {
            self.db.accounts.insert(index, account);
            self.db.reset_attempts = reset_attempts;
            return Err("凭据已清理，但账号目录保存失败；请修复存储并重连服务后，再移除此账号");
        }
        self.unsaved.remove(id);
        self.quota.forget(id);
        self.warmup.forget(id);
        Ok(())
    }
    pub fn check(&mut self, id: &str, manual: bool) -> Result<()> {
        self.ensure_idle()?;
        self.start_check(id, true, manual)
    }
    fn start_check(&mut self, id: &str, online: bool, manual: bool) -> Result<()> {
        self.validate_check(id, online)?;
        let index = self.local_index(id)?;
        let account = self.db.accounts[index].clone();
        let native = account
            .native
            .then(|| self.native(&account.provider))
            .transpose()?;
        let external = account.provider == "codex" && self.desktop_owns(id);
        let lookup = online.then(|| self.profile_lookup());
        let client_running = self.client_running;
        let codex = self.codex.clone();
        let platform = self.platform.clone();
        let profile = self.root.join("profiles").join(format!("check-{id}"));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let renewed = self.relay_renewed.clone();
        if online {
            self.db.accounts[index].state = "checking".into();
            self.db.accounts[index].message = "正在读取凭据并检查认证，必要时续期".into();
        }
        self.save()?;
        self.active_check = Some(CheckRequest {
            id: id.into(),
            online,
        });
        self.job = Some(Job {
            id: id.into(),
            cancel,
            handle: std::thread::spawn(move || {
                let prepare = || -> Result<JobResult> {
                    let bundle = read_account_bundle(&platform, &account, native.as_ref(), lookup)?;
                    if worker_cancel.load(Ordering::Acquire) {
                        return Err("检查已停止；未继续认证或续期");
                    }
                    if !online {
                        return Ok(JobResult::Observed(bundle, None));
                    }
                    if account.native
                        && account.provider != "claude"
                        && !external
                        && (!manual || client_running(&account.provider))
                    {
                        let message = if manual {
                            CLIENT_RENEWS
                        } else {
                            "当前默认账号由官方客户端续期；额度可独立查询，无需退出客户端"
                        };
                        return Ok(JobResult::Observed(bundle, Some(message)));
                    }
                    let work = Work {
                        transport: crate::maintenance::http,
                        cancel: worker_cancel.clone(),
                        renewed,
                        id: account.id.clone(),
                        bundle,
                        platform: platform.clone(),
                        profile: profile.clone(),
                        codex: codex.clone(),
                        native: native.clone(),
                    };
                    Ok(JobResult::Check(Box::new(work.run())))
                };
                prepare().unwrap_or_else(JobResult::ReadError)
            }),
        });
        Ok(())
    }
    pub fn activate(&mut self, id: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err("请确认已结束相关任务后再切换");
        }
        let index = self.index(id)?;
        self.transfer_guard(id, true)?;
        // A switch asked for later replaces one still waiting for an external row's access.
        if self.external.follow.as_ref().is_some_and(|f| f.row != id) {
            self.external.follow = None;
        }
        // An external row goes in with access leased for this use; asked for first when missing.
        if self.is_external(id)
            && !self.db.accounts[index].native
            && self.external_switch_later(id)?
        {
            return Ok(());
        }
        if self.db.accounts[index].provider == "codex" && self.db.desktop.enabled {
            return self.request_desktop_switch(id);
        }
        self.ensure_idle()?;
        self.activate_native(id)
    }
    // Called only under the service's writer admission. Codex clients must have stopped;
    // running Claude clients pick the new login up within 30 s, on a new request.
    fn activate_native(&mut self, id: &str) -> Result<()> {
        let target = self.db.accounts[self.index(id)?].clone();
        if target.native {
            return Ok(());
        }
        if self.cloud_binding(id).is_some() {
            return self.activate_cloud(id);
        }
        if self.is_external(id) {
            return self.activate_external(id);
        }
        switch_target_ready(&target)?;
        if target.provider != "claude" && (self.client_running)(&target.provider) {
            return Err("官方客户端仍在运行，请退出后再切换");
        }
        if target.provider == "claude" {
            for current in self
                .db
                .accounts
                .iter()
                .filter(|a| a.provider == "claude" && a.native)
            {
                if self
                    .platform
                    .vault_read_optional(&crate::claude::journal_id(&current.id))?
                    .is_some()
                {
                    return Err("当前 Claude 账号的续期结果正在自动确认，请稍后再切换");
                }
            }
        }
        if target.provider == "codex" {
            private_dir(&self.sources.codex_home)?;
        }
        let native = self.native(&target.provider)?;
        // Held from the read of the current login until the new one is written and read back.
        let locks = native.switch_locks()?;
        let guard = || locks.as_ref().map_or(Ok(()), |l| l.check());
        let old = native.login_or_projection(&self.platform)?;
        let next = Bundle::decode(self.platform.vault_read(&target.id)?)?;
        // A cloud account's access-only login is replaced, never kept: the cloud renews it.
        let from_cloud = old.as_ref().is_some_and(|b| b.metadata().is_err());
        if let Some(old) = old.as_ref().filter(|_| !from_cloud) {
            let placed = if old.provider == "claude" {
                self.place_claude_login(old.clone(), None)
            } else {
                Ok(old.clone())
            };
            let placed = match placed {
                Ok(placed) => placed,
                Err(message) => {
                    // The current account's next authentication check asks the profile API.
                    for a in &mut self.db.accounts {
                        if a.provider == "claude" && a.native {
                            a.next_check = now();
                        }
                    }
                    return Err(message);
                }
            };
            // Keeps the source's latest material, including a refresh an official client just saved.
            self.adopt_native(placed, "")?;
        }
        let previous = self
            .db
            .accounts
            .iter()
            .find(|a| {
                a.provider == target.provider && a.native && self.cloud_binding(&a.id).is_none()
            })
            .map(|a| a.id.clone());
        self.db.switch = Some(Switch {
            desktop: false,
            provider: target.provider.clone(),
            target: target.id.clone(),
            previous,
        });
        self.save()?;
        if let Some(old) = old {
            native.apply_guarded(&self.platform, &old, &next, &guard)?;
        } else {
            guard()?;
            native.initialize(&self.platform, &next)?;
        }
        guard()?;
        drop(locks);
        self.release_cloud_use(&target.provider);
        for a in &mut self.db.accounts {
            if a.provider == target.provider {
                a.native = a.id == id;
            }
        }
        let i = self.index(id)?;
        let a = &mut self.db.accounts[i];
        a.metadata = Some(next.metadata()?);
        a.state = "saved".into();
        a.message = if target.provider == "claude" {
            "默认认证已更新；运行中的 Claude Code 约 30 秒内改用此账号"
        } else {
            "默认认证已更新；请重新打开客户端确认账号"
        }
        .into();
        a.last_local = Some(now());
        if target.provider == "claude" {
            self.claude_mod.change = Some(crate::claude_mod::Change {
                at: now(),
                kind: "switch",
                label: target.label.clone(),
            });
        }
        self.db.switch = None;
        let saved = self.save();
        if target.provider == "claude" {
            self.sync_claude_desktop_relay(true);
        }
        saved
    }
    pub fn retry_save(&mut self, id: &str) -> Result<()> {
        self.ensure_idle()?;
        let index = self.local_index(id)?;
        let account = &self.db.accounts[index];
        if account.provider == "claude" && account.native {
            let owner = account
                .metadata
                .as_ref()
                .ok_or("缺少登记身份")?
                .owner
                .clone();
            let native = self.native("claude")?;
            let id = id.to_string();
            let hint = self.unsaved.get(&id).cloned();
            let cancel = Arc::new(AtomicBool::new(false));
            let platform = self.platform.for_recovery(cancel.clone());
            // Keep the durable unsaved state while the HTTP-free worker runs.
            self.db.accounts[index].message = "正在恢复已保存的新凭据；不会发送刷新请求".into();
            self.save()?;
            self.job = Some(Job {
                id: id.clone(),
                cancel,
                handle: std::thread::spawn(move || {
                    let result = (|| {
                        let expected = if let Some(journal) =
                            platform.vault_read_optional(&crate::claude::journal_id(&id))?
                        {
                            Bundle::decode(journal["expected"].clone())?
                        } else {
                            native.read(&platform)?
                        };
                        if expected.metadata()?.owner != owner {
                            return Err("待恢复记录与登记账号不一致");
                        }
                        crate::claude::retry(&native, &platform, &id, &expected, hint.as_ref())
                    })();
                    JobResult::Recovery(result)
                }),
            });
            return Ok(());
        }
        let account = &self.db.accounts[index];
        let (previous, next) = match self.unsaved.get(id).cloned() {
            Some(held) => held,
            // After a restart, a Codex check's renewed credential may still be in its profile.
            None if account.provider == "codex" && !account.native => {
                let current = self.bundle(account)?;
                let profile = self.root.join("profiles").join(format!("check-{id}"));
                let next = crate::maintenance::codex_leftover(&profile, &current)
                    .ok_or("没有可恢复的新凭据，请重新登录此账号")?;
                (current, next)
            }
            None => return Err("没有可恢复的新凭据，请重新登录此账号"),
        };
        let current = self.bundle(&self.db.accounts[index])?;
        if current != next {
            if current != previous {
                return Err("账号凭据已被其他操作更新，未覆盖其内容");
            }
            if self.db.accounts[index].native {
                self.native(&next.provider)?
                    .refresh(&self.platform, &previous, &next)?;
            } else {
                self.platform.vault_write(id, &next.encoded())?;
            }
        }
        self.unsaved.remove(id);
        let a = &mut self.db.accounts[index];
        a.metadata = Some(next.metadata()?);
        a.last_refresh = Some(now());
        a.state = "saved".into();
        a.message = "新的续期凭据已保存；可继续在线检查".into();
        a.next_check = now() + 60;
        self.save()
    }
    pub fn recover(&mut self) -> Result<()> {
        if self.job.is_some() || self.pending_login.is_some() {
            return Err("请等待当前操作结束");
        }
        let operation = self.db.switch.clone().ok_or("没有待恢复的切换")?;
        if operation.provider != "claude" && (self.client_running)(&operation.provider) {
            return Err("请先退出相关官方客户端再恢复切换");
        }
        // A switch away from a cloud or external row that stopped before its write: the store still
        // holds that account's access-only login, which stays in use.
        if (self.cloud.config.selected.contains_key(&operation.provider)
            || self
                .external
                .config
                .selected
                .contains_key(&operation.provider))
            && let Some(projection) = self
                .platform
                .vault_read_optional(&format!("cloud-native-{}", operation.provider))?
            && self
                .native(&operation.provider)?
                .login_or_projection(&self.platform)?
                .is_some_and(|b| b.credential == projection["credential"])
        {
            self.db.switch = None;
            self.notice = None;
            return self.save();
        }
        let mut candidates = vec![Bundle::decode(
            self.platform.vault_read(&operation.target)?,
        )?];
        if let Some(id) = &operation.previous {
            candidates.push(Bundle::decode(self.platform.vault_read(id)?)?);
        }
        let native = self.native(&operation.provider)?;
        let platform = self.platform.clone();
        let transport = self.profile_lookup();
        // Placing a Claude login an official client renewed meanwhile may take a profile request.
        self.job = Some(Job {
            id: operation.target.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
            handle: std::thread::spawn(move || {
                JobResult::Switch((|| {
                    let locks = native.switch_locks()?;
                    let found = native.recover_switch(&platform, &candidates, &|bundle| {
                        crate::maintenance::claude_owner(transport, bundle)
                    })?;
                    if let Some(locks) = &locks {
                        locks.check()?;
                    }
                    Ok(found)
                })())
            }),
        });
        Ok(())
    }
    /// The official client renews the default Codex login in place. Keeping the account's own
    /// copy current means switching back later never writes a refresh token it already rotated.
    fn sync_native_codex(&mut self, index: usize, bundle: &Bundle) {
        let account = &self.db.accounts[index];
        if !account.native
            || account.provider != "codex"
            || account.metadata.as_ref().map(|m| &m.owner)
                != bundle.metadata().ok().as_ref().map(|m| &m.owner)
        {
            return;
        }
        let saved = self
            .platform
            .vault_read(&account.id)
            .and_then(Bundle::decode);
        if saved.is_ok_and(|saved| saved == *bundle) {
            return;
        }
        if let Err(message) = self.platform.vault_write(&account.id, &bundle.encoded()) {
            self.notice = Some(format!("官方客户端续期后的 Codex 凭据保存失败：{message}"));
        }
    }
    fn finish_recover(&mut self, found: Result<Option<Bundle>>) -> Result<()> {
        let operation = self.db.switch.clone().ok_or("没有待恢复的切换")?;
        // Whatever the store holds now is a local login, or none: no cloud row is in use.
        let found = found?;
        self.release_cloud_use(&operation.provider);
        match found {
            Some(bundle) => self.adopt_native(bundle, "")?,
            // The store holds no login, so no account is the default one.
            None => {
                for a in &mut self.db.accounts {
                    if a.provider == operation.provider {
                        a.native = false;
                    }
                }
            }
        }
        self.db.switch = None;
        self.notice = None;
        self.save()?;
        if let Some(id) = operation.previous.filter(|id| id.starts_with("backup-")) {
            let _ = self.platform.vault_delete(&id);
        }
        Ok(())
    }
    pub fn tick(&mut self) {
        let time = now();
        let maintenance = self.maintenance_at.replace(Some(time)) != Some(time);
        self.claude_desktop.tick();
        if maintenance {
            let owners: Vec<String> = self
                .local_claude_owners()
                .map(|(_, account, _)| account.to_string())
                .collect();
            self.claude_desktop
                .tick_quota(|uuid| owners.iter().any(|account| account == uuid));
        }
        let reread = self.poll_claude_desktop_relay();
        // Resolve the session directory once, after processing switches. Keep this
        // observation local to the tick so commands always see a fresh identity.
        let desktop = self.claude_desktop.desktop_identity();
        self.sync_relay_for_desktop(reread, desktop.as_ref());
        if maintenance || self.antigravity.needs_poll() {
            self.antigravity
                .tick(time, || self.db.activity.habits(time));
        }
        self.tick_chrome_sync(desktop.as_ref());
        let found = self.grok.tick(&self.cloud);
        for line in &found.asked {
            self.append_log("quota-log", line);
        }
        for cloud_id in found.refused {
            self.renew_refused_lease(cloud_id);
        }
        self.tick_usage(time, desktop.as_ref());
        self.network.tick();
        for provider in self.netwatch.tick(now()) {
            self.network_back(provider);
        }
        // Only idle scans are paced. Finished jobs and pending switches are
        // serviced on the very next pass, before refresh and relay decisions.
        if maintenance || self.cloud.needs_poll() {
            self.cloud_tick();
            self.antigravity_cloud();
        }
        if maintenance || self.external.needs_poll() {
            self.external_tick();
        }
        self.tick_claude_logs(time);
        self.tick_native_refused();
        self.tick_native_grace();
        if self
            .reset_job
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
        {
            self.finish_reset();
        }
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.handle.is_finished())
        {
            self.finish_job();
        }
        self.desktop_tick();
        // A completed reading must be visible to this pass's relay decision,
        // before a new check or quota request can occupy the worker.
        self.finish_quota();
        self.automation_tick();
        self.start_next_check();
        self.schedule_quota();
        // Whatever would refuse the check below waits here: a refusal there parks the account.
        if self.job.is_some()
            || self.reset_job.is_some()
            || self.pending_login.is_some()
            || self.db.switch.is_some()
            || self.storage_fault.get()
            || self.automation_busy()
            || self.cloud.job.is_some()
            || self.desktop.job.is_some()
            || self.desktop.refresh.is_some()
            || self.desktop.pending_switch.is_some()
            || !self.check_queue.is_empty()
            || now() < self.last_scan + 15
        {
            return;
        }
        self.last_scan = now();
        let id = self
            .db
            .accounts
            .iter()
            .filter(|a| {
                due(a, now())
                    && !self.cloud.config.bindings.contains_key(&a.id)
                    && !self.is_external(&a.id)
                    // Without a way to its provider only a held result is written back: that
                    // sends nothing.
                    && (!self.netwatch.down(&a.provider) || self.unsaved.contains_key(&a.id))
            })
            .min_by_key(|a| a.next_check)
            .map(|a| a.id.clone());
        let Some(id) = id else {
            return;
        };
        // Write back a held result without HTTP; otherwise a check reconciles from the stores.
        let pending = self.unsaved.contains_key(&id);
        let result = if pending {
            self.retry_save(&id)
        } else {
            self.check(&id, false)
        };
        if let Err(message) = result {
            if let Ok(index) = self.index(&id) {
                let a = &mut self.db.accounts[index];
                if pending {
                    a.failures = a.failures.saturating_add(1);
                    a.next_check = now() + backoff(a.failures);
                } else {
                    a.state = "attention".into();
                    a.next_check = now() + 300;
                }
                a.message = message.into();
            }
            let _ = self.save();
        }
    }
    /// The way to `provider` is back (the user, 11-29): its renewals and quota that did not get
    /// through go again now, their back-off cleared, instead of waiting up to an hour. Failures
    /// with an answer (refused, limited) keep their back-off.
    fn network_back(&mut self, provider: &str) {
        let time = now();
        let mut changed = false;
        let mut ids = vec![];
        for a in self
            .db
            .accounts
            .iter_mut()
            .filter(|a| a.provider == provider)
        {
            ids.push(a.id.clone());
            if a.failures > 0 && unanswered(&a.state) {
                a.failures = 0;
                a.next_check = a.next_check.min(time);
                changed = true;
            }
        }
        self.last_scan = 0;
        self.quota.network_back(&ids, time);
        if changed && let Err(message) = self.save() {
            self.notice = Some(message.into());
        }
    }
    fn finish_job(&mut self) {
        let Some(job) = self.job.take() else {
            return;
        };
        self.active_check = None;
        let result = match job.handle.join() {
            Ok(JobResult::Switch(found)) => {
                if let Err(message) = self.finish_recover(found) {
                    self.notice = Some(format!("上次切换仍待恢复：{message}"));
                }
                return;
            }
            result => result,
        };
        let Ok(index) = self.index(&job.id) else {
            return;
        };
        match result {
            Ok(JobResult::Check(result)) => {
                if let Some(pending) = result.pending {
                    self.unsaved.insert(job.id.clone(), pending);
                }
                self.sync_native_codex(index, &result.bundle);
                let a = &mut self.db.accounts[index];
                a.metadata = result.bundle.metadata().ok();
                a.last_local = Some(now());
                if result.online {
                    a.last_online = Some(now());
                    a.failures = 0;
                    a.quota = result.quota;
                } else {
                    a.failures = a.failures.saturating_add(1);
                }
                if result.refreshed {
                    a.last_refresh = Some(now());
                }
                a.state = result.state;
                a.message = result.message;
                a.next_check = if result.online || a.state == "limited" {
                    next_due(a.metadata.as_ref(), now())
                } else {
                    now() + backoff(a.failures)
                };
                if result.refreshed && self.db.desktop.selected.as_deref() == Some(&job.id) {
                    self.desktop_log(
                        "renewed",
                        Some(&job.id),
                        "AuthBaton 续期了桌面绑定的账号；桌面下次要令牌时直接给它",
                    );
                }
                // The way to its provider (11-29): an answer shows it works; a failure a missing
                // network explains has it probed.
                let a = &self.db.accounts[index];
                if result.online {
                    self.netwatch.reached(&a.provider, now());
                } else if unanswered(&a.state) {
                    self.netwatch.suspect(&a.provider, now());
                }
                // Its quota waited for this login; it need not wait out the rest of its interval.
                if result.online || result.refreshed {
                    self.quota.renewed(&job.id, now());
                }
            }
            Ok(JobResult::Observed(bundle, delegated)) => {
                self.sync_native_codex(index, &bundle);
                let a = &mut self.db.accounts[index];
                a.metadata = Some(bundle.metadata().expect("observed bundle was validated"));
                a.last_local = Some(now());
                if let Some(message) = delegated {
                    a.state = "delegated".into();
                    a.message = message.into();
                    a.next_check = now() + 300;
                } else if !matches!(
                    a.state.as_str(),
                    "reauth" | "attention" | "unsaved" | "uncertain" | "backup_pending"
                ) {
                    // A preserved state keeps the message that explains it.
                    a.state = "saved".into();
                    a.message = "本地凭据已读取；不代表远端可用".into();
                }
            }
            Ok(JobResult::ReadError(message)) => {
                let a = &mut self.db.accounts[index];
                // Preparation did not produce a grant; keep identity and unresolved recovery state.
                if message == IDENTITY_CHANGED {
                    a.native = false;
                }
                if !matches!(
                    a.state.as_str(),
                    "reauth" | "unsaved" | "uncertain" | "backup_pending"
                ) {
                    a.state = "attention".into();
                }
                a.message = message.into();
                // Preserved recovery states stay scheduled; back off instead of rereading every scan.
                a.failures = a.failures.saturating_add(1);
                a.next_check = now() + backoff(a.failures);
            }
            Ok(JobResult::Switch(_)) => unreachable!("handled before the account lookup"),
            Ok(JobResult::Recovery(result)) => {
                let a = &mut self.db.accounts[index];
                match result {
                    Ok((bundle, refreshed)) => {
                        self.unsaved.remove(&job.id);
                        a.metadata = bundle.metadata().ok();
                        if refreshed {
                            a.last_refresh = Some(now());
                        }
                        a.last_local = Some(now());
                        a.state = "saved".into();
                        a.message = "原生凭据与备份已同步；恢复过程未发送刷新请求".into();
                        a.next_check = now() + 60;
                    }
                    Err(message) => {
                        // A timeout can happen after the native commit: retain the journal and identity.
                        a.state = if message == crate::claude::UNCERTAIN {
                            "uncertain"
                        } else {
                            "unsaved"
                        }
                        .into();
                        a.message = message.into();
                        a.failures = a.failures.saturating_add(1);
                        a.next_check = now() + backoff(a.failures);
                    }
                }
            }
            Err(_) => {
                let a = &mut self.db.accounts[index];
                a.state = "attention".into();
                a.message = "检查任务中断，请手动核对后恢复维护".into();
            }
        }
        if let Err(message) = self.save() {
            self.notice = Some(message.into());
        }
    }
    pub fn stop(&mut self) {
        self.automation_shutdown();
        self.cloud.finish();
        self.external.finish();
        self.check_queue.clear();
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Release);
        }
        if self.job.is_some() {
            self.finish_job();
        }
        self.desktop_stop();
        self.finish_reset();
        self.warmup_stop();
        self.chrome_sync.stop();
        self.claude_desktop_relay.stop();
        self.claude_desktop.stop();
        self.grok.stop();
        self.antigravity.stop();
        self.network.stop();
        self.quota.stop(now());
    }

    fn tick_chrome_sync(&mut self, desktop: Option<&DesktopIdentity>) {
        if !self.chrome_sync.is_active() {
            return;
        }
        self.chrome_sync.tick();
        let Some(desktop) = desktop else {
            return;
        };
        let now_acct = &desktop.account_uuid;
        match &self.chrome_last_desktop_account {
            None => {
                // First observation after service start: record without surprise-switching Chrome.
                self.chrome_last_desktop_account = Some(now_acct.clone());
            }
            Some(prev) if prev != now_acct => {
                self.chrome_last_desktop_account = Some(now_acct.clone());
                if self.claude_desktop.chrome_sync_enabled() {
                    self.chrome_sync
                        .auto_sync_on_desktop_switch(now_acct, desktop.org_uuid.as_deref());
                }
            }
            _ => {}
        }
    }

    fn poll_claude_desktop_relay(&mut self) -> bool {
        if !self.claude_desktop_relay.is_active_runtime() {
            return false;
        }
        if self.claude_desktop_relay.poll() {
            let _ = self.claude_desktop.set_code_relay_config(true);
            self.sync_claude_desktop_relay(true);
        }
        // The relay lends the access of the login a check has just renewed, not the one before it.
        let mut reread = self.relay_renewed.swap(false, Ordering::AcqRel);
        let events = self.claude_desktop_relay.drain_events();
        for event in events {
            match event {
                crate::claude_desktop_relay::RelayEvent::Switched { to_id } => {
                    if self.ensure_idle().is_ok() && self.index(&to_id).is_ok() {
                        self.relay_follow(&to_id);
                    } else {
                        self.relay_pending_switch = Some(to_id);
                    }
                }
                crate::claude_desktop_relay::RelayEvent::Observed {
                    account_id,
                    model,
                    used,
                    at,
                    limited,
                } => {
                    let time = now();
                    if self.signed_in("claude").is_some_and(|a| a.id == account_id) {
                        self.automation.code_activity = Some((account_id.clone(), time));
                    }
                    if model
                        .as_deref()
                        .is_some_and(|m| m.to_ascii_lowercase().contains("fable"))
                    {
                        self.fable_used(time);
                    }
                    // The API's own numbers for the account the request went out on: the strategy
                    // goes by them as by a query, and no query has to chase them.
                    if let (Some(used), Ok(index)) = (used, self.index(&account_id)) {
                        self.quota.observe_response(&account_id, used, at);
                        if self.quota_wakes_strategy(&self.db.accounts[index]) {
                            self.automation.next_check = 0;
                        }
                    }
                    // A limit may be another one, Fable's, which only a query reads.
                    if limited && time >= self.claude_mod.last_query + 30 {
                        self.claude_mod.last_query = time;
                        self.quota.request(&account_id, time);
                    }
                }
                crate::claude_desktop_relay::RelayEvent::Unauthorized { account_id } => {
                    // An external row's login is renewed at its source, and a cloud row's in the
                    // cloud, each asked to by naming the access that was refused.
                    if self.external_access_refused(&account_id) {
                    } else if self.cloud_lease_id(&account_id).is_some() {
                        self.cloud_access_refused(&account_id);
                    } else if self.ensure_check_admission().is_ok() {
                        let _ = self.request_check(&account_id, true);
                    }
                    // Whoever renewed the login may have left the newer access here already.
                    reread = true;
                }
            }
        }
        if let Some(to_id) = self.relay_pending_switch.clone()
            && self.ensure_idle().is_ok()
        {
            self.relay_pending_switch = None;
            if self.index(&to_id).is_ok() {
                self.relay_follow(&to_id);
            }
            self.sync_claude_desktop_relay(true);
        }
        // A lease that waits for a renewed token gets it as soon as it is stored here.
        if self.claude_desktop_relay.waiting()
            && self
                .relay_wait_sync
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_millis(250))
        {
            reread = true;
        }
        // A request that went without the selected account's login has it looked at again, so the
        // next one finds a login that is back. Nobody asking, nothing is read.
        if self
            .relay_wait_sync
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(3))
            && self.claude_desktop_relay.take_missed()
        {
            reread = true;
        }
        if reread {
            self.relay_wait_sync = Some(std::time::Instant::now());
        }
        reread
    }
    /// Terminal sessions refused with the default Claude login wait on the relay's `/v1/refused`
    /// until the access in the native store is the one in force (`native_resync`). One round
    /// answers every report that came in before it started. A report within moments of a round is
    /// answered at once: whoever is refused then holds what that round left, or another would
    /// bring nothing newer.
    fn tick_native_refused(&mut self) {
        const APART: std::time::Duration = std::time::Duration::from_secs(3);
        if let Some(ticket) = self.native_refusal {
            if !self.native_resync_running() {
                self.native_refusal = None;
                self.native_resynced = Some(std::time::Instant::now());
                self.claude_desktop_relay.settle_refused(ticket);
            }
            return;
        }
        let Some(ticket) = self.claude_desktop_relay.refused_pending() else {
            return;
        };
        if self.native_resynced.is_some_and(|at| at.elapsed() < APART) {
            self.claude_desktop_relay.settle_refused(ticket);
            return;
        }
        match self.native_resync() {
            cloud_accounts::Resync::Started => self.native_refusal = Some(ticket),
            cloud_accounts::Resync::Nothing => self.claude_desktop_relay.settle_refused(ticket),
            cloud_accounts::Resync::Busy => {}
        }
    }
    /// Terminal sessions answered out of the grace that follows a used-up quota wait on the
    /// relay's `/v1/grace` for whether the default login moves on; if so, the Mod keeps the word of
    /// the grace from them, and they go on. A change of the last moments answers at once: a running
    /// session keeps the login it has read for 30 seconds. So does a look of the last 30 seconds
    /// that found the login stays.
    fn tick_native_grace(&mut self) {
        const READ_AGAIN: u64 = 40;
        const APART: std::time::Duration = std::time::Duration::from_secs(30);
        let Some(ticket) = self.claude_desktop_relay.grace_pending() else {
            return;
        };
        let time = now();
        let change = self.claude_mod.change.as_ref();
        let moves = if change.is_some_and(|c| c.at + READ_AGAIN >= time) {
            true
        } else if self
            .native_grace_kept
            .is_some_and(|at| at.elapsed() < APART)
        {
            false
        } else if self.native_grace_looking(time) {
            return;
        } else {
            self.native_grace_kept = Some(std::time::Instant::now());
            false
        };
        self.native_grace = None;
        self.claude_desktop_relay.settle_grace(ticket, moves);
    }
    /// Whether the default login may still move, or its account be reset, on this look. The report
    /// names no account and may come from a session on another login, so it only asks for a query
    /// of the default one; the strategy goes by that as at any other time.
    fn native_grace_looking(&mut self, time: u64) -> bool {
        let Some(current) = self.signed_in("claude").cloned() else {
            return false;
        };
        let Some(line) = self.quota_line(&current) else {
            return false;
        };
        let read = self.quota.queried_observation(&current.id, time);
        let read_at = read.as_ref().map(|r| r.checked_at);
        let first = self.native_grace.is_none();
        let (since, before) = *self
            .native_grace
            .get_or_insert((std::time::Instant::now(), read_at));
        if since.elapsed() >= crate::claude_desktop_relay::WAIT_NATIVE {
            return false;
        }
        // Known to be at its line: another query would tell nothing, and bring the endpoint's
        // limit closer for as long as the grace lasts.
        if read.is_some_and(|r| r.remaining <= line) || self.fable_low(&current) {
            return self.reset_job.is_some() || self.next_target("claude").is_some();
        }
        if first {
            self.quota.request(&current.id, time);
        }
        first || (read_at <= before && !self.quota.limited(&current.id, time))
    }
    /// The default login follows the account the Code relay moved to. An external row goes in
    /// with access leased for this use: asked for first when missing, and the switch follows it.
    fn relay_follow(&mut self, id: &str) {
        // A switch event can wait behind a quota check or a lease. The user may have removed
        // the account, changed the default login or disabled the queue in the meantime.
        let Some(_writing) = self.claude_desktop_relay.begin_follow(id) else {
            return;
        };
        let desktop = self.claude_desktop.desktop_identity();
        let current = self.code_selected(desktop.as_ref());
        if !current.is_some_and(|(a, missing)| {
            missing.is_none()
                && self
                    .relay_fallback_order(a)
                    .iter()
                    .any(|candidate| candidate == id)
        }) {
            return;
        }
        if self.is_external(id) && self.external_use_gate(id).is_err() {
            self.relay_pending_switch = Some(id.into());
            return;
        }
        let current = self.signed_in("claude").cloned();
        let _ = match current {
            Some(a) if self.manual_code(&a) => self.return_to_code_queue(&a, id),
            Some(a) if a.id != id => match self.left_at_line(&a) {
                // It ran out in the middle of a request. That ends its episode as a switch at the
                // line does: no card is spent on the account just left.
                Some(remaining) => self.switch_claude(&a, id, remaining, None),
                None => self.activate_native(id),
            },
            _ => self.activate_native(id),
        };
    }
    /// An account the Code relay may use: one of this Mac's in good standing, or an external row
    /// in the relay that its source lends now.
    fn relay_ready(&self, account: &Account) -> bool {
        account.provider == "claude"
            && if self.is_external(&account.id) {
                self.external_joined(&account.id) && self.external_switchable(&account.id).is_ok()
            } else {
                switch_target_ready(account).is_ok()
            }
    }

    /// Only a user-selected login can be the primary. With no CLI login, match the actual
    /// Desktop identity; another account on the same Team is not a selection.
    fn code_primary(&self) -> Option<&Account> {
        self.code_primary_for(self.claude_desktop.desktop_identity().as_ref())
    }

    fn code_primary_for(&self, desktop: Option<&DesktopIdentity>) -> Option<&Account> {
        if let Some(a) = self.signed_in("claude") {
            return self.relay_ready(a).then_some(a);
        }
        let desktop = desktop?;
        self.db.accounts.iter().find(|a| {
            self.relay_ready(a)
                && a.metadata
                    .as_ref()
                    .and_then(|m| parse_claude_owner(&m.owner))
                    .is_some_and(|(id, org)| {
                        id == desktop.account_uuid
                            && desktop.org_uuid.as_deref().is_none_or(|o| o == org)
                    })
        })
    }

    /// The account the Code tab goes by, and why it has no login to lend although it is still the
    /// one selected. It is not passed over in silence: the Desktop's own login may be another
    /// account (12-22: the one whose quota had just run out).
    fn code_selected(
        &self,
        desktop: Option<&DesktopIdentity>,
    ) -> Option<(&Account, Option<Missing>)> {
        if let Some(a) = self.code_primary_for(desktop) {
            return Some((a, None));
        }
        let a = self.signed_in("claude")?;
        if self.is_external(&a.id) {
            if !self.external_joined(&a.id) {
                return None;
            }
            return Some((a, self.external_lendable(&a.id).err().map(Missing::Soon)));
        }
        let missing = match a.state.as_str() {
            "reauth" => Missing::SignIn,
            "unsaved" | "uncertain" => Missing::Soon("续期结果还在核对"),
            _ => Missing::Soon("重新登录还没完成"),
        };
        Some((a, Some(missing)))
    }

    fn sync_claude_desktop_relay(&mut self, force: bool) {
        if self.claude_desktop_relay.is_active_runtime() {
            self.sync_relay_for_desktop(force, self.claude_desktop.desktop_identity().as_ref());
        }
    }

    fn sync_relay_for_desktop(&mut self, force: bool, desktop_id: Option<&DesktopIdentity>) {
        if !self.claude_desktop_relay.is_active_runtime() {
            return;
        }
        let config_enabled = self.claude_desktop.code_relay_enabled();
        let desktop_acct = desktop_id.map(|d| d.account_uuid.clone());
        let desktop_label = desktop_id.map(|d| d.display.clone());
        let desktop_org = desktop_id.and_then(|d| d.org_uuid.clone()).or_else(|| {
            let acct = desktop_acct.as_deref()?;
            self.db.accounts.iter().find_map(|a| {
                if a.provider != "claude" {
                    return None;
                }
                let owner = a.metadata.as_ref()?.owner.as_str();
                let (a_uuid, o_uuid) = parse_claude_owner(owner)?;
                (a_uuid == acct).then(|| o_uuid.to_string())
            })
        });

        if !config_enabled {
            let fp = format!(
                "off:{}:{}",
                desktop_acct.as_deref().unwrap_or(""),
                desktop_org.as_deref().unwrap_or("")
            );
            if force || self.relay_last_fingerprint != fp {
                self.relay_last_fingerprint = fp;
                self.relay_last_sync = now();
                self.claude_desktop_relay
                    .sync(crate::claude_desktop_relay::RelaySyncInput {
                        enabled: false,
                        desktop_account_uuid: desktop_acct,
                        desktop_org_uuid: desktop_org,
                        desktop_label,
                        ..Default::default()
                    });
            }
            return;
        }
        self.sync_code_relay(force, desktop_id, desktop_acct, desktop_org, desktop_label);
    }

    /// What the relay lends while seamless switching is on.
    fn sync_code_relay(
        &mut self,
        force: bool,
        desktop_id: Option<&DesktopIdentity>,
        desktop_acct: Option<String>,
        desktop_org: Option<String>,
        desktop_label: Option<String>,
    ) {
        let (active_candidate, missing) = self
            .code_selected(desktop_id)
            .map(|(a, missing)| (a.clone(), missing))
            .unzip();
        let missing = missing.flatten();
        let manual = active_candidate
            .as_ref()
            .is_some_and(|a| self.manual_code(a));
        let candidates = active_candidate
            .as_ref()
            .map(|a| self.relay_fallback_order_for(a, desktop_id))
            .unwrap_or_default();
        // Gate even the first Fable request, before the service has observed any model use.
        let fable_low: Vec<String> = candidates
            .iter()
            .filter(|id| {
                self.rule(id).is_some_and(|r| {
                    self.quota
                        .order_fable(id, now())
                        .is_some_and(|left| left <= f64::from(r.below))
                })
            })
            .cloned()
            .collect();
        // An external row's login is renewed at its source and a cloud row's in the cloud: the
        // version leased tells it apart.
        let active_summary = active_candidate
            .as_ref()
            .map(|a| {
                format!(
                    "{}:{}:{:?}:{:?}:{:?}:{:?}",
                    a.id,
                    a.label,
                    a.last_local,
                    a.last_refresh,
                    self.external_key(&a.id)
                        .and_then(|key| self.external.lease(&key).map(|l| l.version)),
                    self.cloud_lease_id(&a.id)
                        .and_then(|id| self.cloud.lease(id))
                        .and_then(|l| l["version"].as_u64())
                )
            })
            .unwrap_or_default();
        // Claude's relay decides whether there are fallbacks: turning it off drops them at once.
        let fp = format!(
            "on:{}:{}:{}:{}:{}:{manual}:{missing:?}:{candidates:?}:{fable_low:?}",
            desktop_acct.as_deref().unwrap_or(""),
            desktop_org.as_deref().unwrap_or(""),
            active_summary,
            self.db.accounts.len(),
            self.db.automation.config.enabled.claude
        );
        let time = now();
        if !force && self.relay_last_fingerprint == fp && time < self.relay_last_sync + 15 {
            return;
        }
        self.relay_last_fingerprint = fp;
        self.relay_last_sync = time;

        let now_ms = time.saturating_mul(1000);
        let token = |account: &Account| -> Result<String> {
            let bundle = self.bundle(account)?;
            let token = bundle.credential["accessToken"].as_str().unwrap_or("");
            if token.is_empty() {
                return Err(SIGNED_OUT);
            }
            if let Some(exp_ms) = bundle.credential["expiresAt"].as_u64()
                && exp_ms <= now_ms.saturating_add(30_000)
            {
                return Err("登录已到期，还没续上");
            }
            Ok(token.to_string())
        };
        let lent = |account: &Account, access_token: String| {
            let owner = account.metadata.as_ref()?.owner.as_str();
            let (account_uuid, org_uuid) = parse_claude_owner(owner)?;
            Some(crate::claude_desktop_relay::RelayAccount {
                id: account.id.clone(),
                label: account.label.clone(),
                account_uuid: account_uuid.to_string(),
                org_uuid: org_uuid.to_string(),
                access_token,
            })
        };

        let mut missing = missing;
        let active = active_candidate.as_ref().and_then(|a| {
            let access = match missing {
                Some(_) => String::new(),
                None => token(a).unwrap_or_else(|why| {
                    missing = Some(Missing::Soon(why));
                    String::new()
                }),
            };
            lent(a, access)
        });

        let mut fallbacks = Vec::new();
        if active.is_some() {
            for id in candidates {
                if let Some(acct) = self.db.accounts.iter().find(|a| a.id == id)
                    && let Ok(access) = token(acct)
                    && let Some(candidate) = lent(acct, access)
                {
                    fallbacks.push(candidate);
                }
            }
        }
        let note = active_candidate
            .as_ref()
            .filter(|_| fallbacks.is_empty())
            .map(|a| self.no_fallback_note(a))
            .unwrap_or_default();

        self.claude_desktop_relay
            .sync(crate::claude_desktop_relay::RelaySyncInput {
                enabled: true,
                manual,
                missing,
                note,
                fable_low,
                desktop_account_uuid: desktop_acct,
                desktop_org_uuid: desktop_org,
                desktop_label,
                active,
                fallbacks,
            });
    }

    /// Safe network switching: watch, switch, cancel, forget.
    pub fn network(&mut self, command: crate::network_switch::Command<'_>) -> Result<()> {
        self.network.command(command)
    }
    /// One model request of a Claude Code session, relayed by the companion mod.
    pub fn network_mod(
        &self,
        event: &crate::network_switch::ModEvent,
    ) -> crate::network_switch::ModReply {
        self.network.mod_event(event)
    }

    /// Saved every ten minutes of use: a restart that forgot it had the queue go back to an account
    /// whose Fable week was spent, and the next Fable request leave it again.
    fn fable_used(&mut self, time: u64) {
        self.claude_mod.fable_at = Some(time);
        let saved = &mut self.db.automation.fable_at;
        if saved.is_none_or(|at| at + crate::claude_mod::FABLE_RECENT <= time) {
            *saved = Some(time);
            let _ = self.save();
        }
    }
    /// What Claude Code's session logs show, on the Macs where no companion mod says it: that the
    /// default login is used with Fable, and that a session has just met a usage limit.
    fn tick_claude_logs(&mut self, time: u64) {
        let wanted = self.db.automation.config.enabled.claude && self.signed_in("claude").is_some();
        let Some(seen) = self.claude_logs.tick(time, wanted) else {
            return;
        };
        let used_before = self.claude_mod.fable_in_use(time);
        if let Some(at) = seen.fable_at
            && self.claude_mod.fable_at.is_none_or(|known| known < at)
        {
            self.fable_used(at);
        }
        let fable_started = !used_before && self.claude_mod.fable_in_use(time);
        // A limit from before the login last changed was another account's, and a query sent since
        // the limit has asked already.
        let limited = seen.limited_at.is_some_and(|at| {
            let change = self.claude_mod.change.as_ref();
            change.is_none_or(|change| change.at < at)
                && self.signed_in("claude").is_some_and(|a| {
                    self.quota.attempted(&a.id).is_none_or(|sent| sent <= at)
                })
        });
        self.hurry_claude_quota(limited, 0.0, fable_started, time);
    }
    /// A terminal session's word brings the current account's quota GET forward, every 30 seconds
    /// at most: that it met a limit or nears the line, or that it has started on Fable.
    fn hurry_claude_quota(&mut self, limited: bool, used: f64, fable_started: bool, time: u64) {
        let Some(current) = self.signed_in("claude") else {
            return;
        };
        let wanted = if self.manual_code(current) {
            limited || used >= 100.0 || fable_started
        } else {
            self.rule(&current.id).is_some_and(|rule| {
                rule.participate
                    && (limited
                        || used >= 100.0 - f64::from(rule.below)
                        || (fable_started && rule.order.switches()))
            })
        };
        if wanted
            && self.db.automation.config.enabled.claude
            && time >= self.claude_mod.last_query + 30
        {
            let id = current.id.clone();
            self.claude_mod.last_query = time;
            self.quota.request(&id, time);
        }
    }
    /// A running Claude Code session's rate-limit reading, relayed by the companion mod. It only
    /// brings the current account's quota GET forward; the strategy still decides on that GET.
    pub fn mod_report(&mut self, report: crate::claude_mod::Report) -> Value {
        let time = now();
        self.claude_mod.last_report = Some(time);
        self.warmup_turn(time);
        // Fable use that starts after a quiet spell is looked at at once: the last reading may
        // already have the account's Fable quota at its line, which only counts while in use.
        let fable_started = report.fable() && !self.claude_mod.fable_in_use(time);
        if report.fable() {
            self.fable_used(time);
        }
        let current = self
            .signed_in("claude")
            .map(|a| (a.id.clone(), a.label.clone()));
        if let Some((id, _)) = &current {
            self.automation.code_activity = Some((id.clone(), time));
        }
        self.hurry_claude_quota(report.limited, report.primary_used(), fable_started, time);
        json!({"account": current.map(|(_, label)| label), "change": self.claude_mod.change, "now": time})
    }
    pub fn request_quota(&mut self, id: Option<&str>) -> Result<()> {
        self.maintenance_at.set(None);
        let Some(id) = id else {
            self.quota_tick();
            return Ok(());
        };
        let index = self.index(id)?;
        self.transfer_guard(id, false)?;
        if !matches!(
            self.db.accounts[index].provider.as_str(),
            "codex" | "claude"
        ) {
            return Err("此账号尚不支持独立额度查询");
        }
        if let Some(reason) = self.external_unreadable(id) {
            return Err(reason);
        }
        // The scheduler never picks these, so a request would stay queued forever.
        if !quota_eligible(&self.db.accounts[index]) {
            return Err("此账号的认证状态待处理，暂不能查询额度");
        }
        if self.quota_paused().is_some() {
            return Err(QUOTA_PAUSED);
        }
        if self.quota.limited(id, now()) {
            return Err("额度接口限流了，暂时查不了，稍后会自动重试");
        }
        self.quota.request(id, now());
        Ok(())
    }
    /// A person asked for every account of `provider` to be read again.
    pub fn refresh_quota(&mut self, provider: &str) -> Result<()> {
        self.maintenance_at.set(None);
        if !matches!(provider, "codex" | "claude") {
            return Err("此账号尚不支持独立额度查询");
        }
        if self.quota_paused().is_some() {
            return Err(QUOTA_PAUSED);
        }
        let ids: Vec<String> = self
            .db
            .accounts
            .iter()
            .filter(|a| {
                a.provider == provider
                    && quota_eligible(a)
                    && self.external_unreadable(&a.id).is_none()
                    && self.transfer_guard(&a.id, false).is_ok()
            })
            .map(|a| a.id.clone())
            .collect();
        for id in ids {
            self.quota.refresh(&id, now());
        }
        Ok(())
    }
    /// All participating rules use the same burn-based pacing. A manual
    /// Code login outside the queue returns only when fully exhausted.
    fn quota_line(&self, account: &Account) -> Option<f64> {
        if !self.db.automation.config.enabled.on(&account.provider) {
            return None;
        }
        if self.manual_code(account) {
            return Some(0.0);
        }
        self.rule(&account.id)
            .filter(|r| r.participate)
            .map(|r| f64::from(r.below))
    }
    /// Pauses that last until the user acts. Quota and warm-up work waits for them, so a request
    /// made meanwhile would not run.
    fn quota_paused(&self) -> Option<&'static str> {
        if self.storage_fault.get() {
            Some("账号数据库保存失败")
        } else if self.db.switch.is_some() {
            Some("有中断的换号待恢复")
        } else {
            None
        }
    }
    fn quota_tick(&mut self) {
        self.finish_quota();
        self.schedule_quota();
    }
    fn finish_quota(&mut self) {
        self.quota.poll(now());
        // The way to each provider, as its quota queries found it (11-29).
        for query in self.quota.take_finished() {
            self.maintenance_at.set(None);
            let Ok(index) = self.index(&query.id) else {
                continue;
            };
            let provider = &self.db.accounts[index].provider;
            // A limit is only seen in how often queries went out: each leaves a line.
            self.append_log(
                "quota-log",
                &json!({"at":now(),"account":query.id,"tool":provider,"state":query.state,
                    "asked":query.asked,"wait":query.wait,"retry_after":query.retry_after}),
            );
            let crate::quota::Finished { id, state, .. } = query;
            match state {
                "ready" => self.netwatch.reached(provider, now()),
                "retry" => self.netwatch.suspect(provider, now()),
                _ => {}
            }
            if state == "ready" {
                self.order_sample(&id);
                self.warmup_observe(&id);
                if self.quota_wakes_strategy(&self.db.accounts[index]) {
                    self.automation.next_check = 0;
                }
            }
            if state == "unauthorized" && !self.external_access_refused(&id) {
                self.cloud_access_refused(&id);
            }
        }
    }
    fn schedule_quota(&mut self) {
        self.warmup_finish();
        let warmup = self.warmup.check_due(now());
        if warmup {
            self.warmup_plan();
        }
        self.activity_flush();
        // Quota work does not reserve the authentication job or require official clients to exit.
        // Start after our credential commits finish; the network worker receives no store/writer.
        if self.storage_fault.get()
            || self.automation_busy()
            || self.reset_job.is_some()
            || self.db.switch.is_some()
            || self.pending_login.is_some()
            || self.job.is_some()
            || self.desktop.job.is_some()
            || self.desktop.refresh.is_some()
        {
            return;
        }
        if warmup {
            self.warmup_start();
        }
        // Without a way to its provider only what a person asked for goes; the probe brings back
        // the rest.
        if let Some(account) = self.db.accounts.iter().find(|a| {
            quota_eligible(a)
                && self.quota.due(&a.id, now())
                && self.quota_access_ready(a)
                && (!self.netwatch.down(&a.provider) || self.quota.requested(&a.id))
        }) {
            let bundle = self.bundle(account);
            let id = account.id.clone();
            let line = self.quota_line(account);
            if account.provider == "claude" {
                self.quota.start_claude(
                    &id,
                    bundle.and_then(|b| crate::quota::ClaudeAccess::from_bundle(&b)),
                    line,
                    now(),
                );
            } else {
                self.quota.start(
                    &id,
                    bundle.and_then(|b| crate::codex_api::Access::from_bundle(&b)),
                    line,
                    now(),
                );
            }
        }
    }
}
const QUOTA_PAUSED: &str = "AuthBaton 有待处理的问题（数据库故障或换号恢复），暂不能查询额度";
fn quota_eligible(a: &Account) -> bool {
    matches!(a.provider.as_str(), "codex" | "claude")
        && a.pending_profile.is_none()
        && (!matches!(a.state.as_str(), "unsaved" | "uncertain")
            || (a.provider == "claude" && a.native && a.metadata.is_some()))
}
#[path = "accounts_clients.rs"]
mod accounts_clients;
#[path = "automation_accounts.rs"]
mod automation_accounts;
#[path = "cloud_accounts.rs"]
mod cloud_accounts;
#[path = "desktop_accounts.rs"]
mod desktop_accounts;
#[path = "external_accounts.rs"]
mod external_accounts;
#[path = "order_accounts.rs"]
mod order_accounts;
#[path = "pi_accounts.rs"]
mod pi_accounts;
#[path = "relay_leave.rs"]
mod relay_leave;
#[path = "reset_accounts.rs"]
mod reset_accounts;
#[path = "usage_accounts.rs"]
mod usage_accounts;
#[path = "warmup_accounts.rs"]
mod warmup_accounts;
const IDENTITY_CHANGED: &str = "原生登录身份已变化，请重新纳管当前登录";
const CLIENT_RENEWS: &str = "认证检查可能续期，请先退出官方客户端；查额度请用「查询额度」";
const NO_CLAUDE_CLI_LOGIN: &str =
    "本机 Claude Code CLI 还没有登录。Claude 桌面的登录不能导入，请改选「登录新账号」。";
const IDENTITY_UNCONFIRMED: &str = "Claude 默认登录旁的身份记录写着另一个账号（Claude 桌面会改写它），本机无法确认登录属于谁；认证检查核对后再继续";
/// `lookup` is the profile request an authentication check may make; a local check reads only.
fn read_account_bundle(
    platform: &Platform,
    account: &Account,
    native: Option<&NativeStore>,
    lookup: Option<crate::maintenance::Transport>,
) -> Result<Bundle> {
    let bundle = if let Some(native) = native {
        native.login(platform)?.ok_or(SIGNED_OUT)?
    } else {
        Bundle::decode(platform.vault_read(&account.id)?)?
    };
    let metadata = bundle.metadata()?;
    let Some(expected) = account
        .metadata
        .as_ref()
        .filter(|m| m.owner != metadata.owner)
    else {
        return Ok(bundle);
    };
    match native {
        Some(native) if account.provider == "claude" => settle_claude_identity(
            platform,
            &account.id,
            &expected.owner,
            native,
            bundle,
            lookup,
        ),
        _ => Err(IDENTITY_CHANGED),
    }
}
/// The shared config names another account beside the current account's Claude credential. A
/// Claude desktop Code session writes its own account there once the cached profile is a day
/// old, so only the credential says whose login it is.
fn settle_claude_identity(
    platform: &Platform,
    id: &str,
    owner: &str,
    native: &NativeStore,
    login: Bundle,
    lookup: Option<crate::maintenance::Transport>,
) -> Result<Bundle> {
    let saved = Bundle::decode(platform.vault_read(id)?)?;
    let mut identity = saved.identity;
    match lookup.map(|transport| crate::maintenance::claude_owner(transport, &login)) {
        Some(Ok(found)) if found != owner => return Err(IDENTITY_CHANGED),
        // Stamped as the official client stamps its own profile request, so a desktop session
        // does not write its own account here again for a day.
        Some(Ok(_)) => identity["profileFetchedAt"] = json!(now() * 1000),
        _ if saved.credential != login.credential => return Err(IDENTITY_UNCONFIRMED),
        None => return Ok(Bundle { identity, ..login }),
        // The saved copy of this very credential already says whose it is.
        Some(Err(_)) => {}
    }
    let lock = crate::claude_locks::Lease::config(&native.config)?;
    let restored = native.restore_claude_identity(platform, &login.credential, &identity)?;
    lock.check()?;
    Ok(restored)
}
/// A target whose saved login is known to be stale or rejected would replace a working default
/// login and hide the problem.
fn switch_target_ready(account: &Account) -> Result<()> {
    if account.metadata.is_none() || account.pending_profile.is_some() {
        return Err("目标账号的登录尚未完成");
    }
    if matches!(account.state.as_str(), "reauth" | "unsaved" | "uncertain") {
        return Err("请先完成目标账号的登录或凭据保存");
    }
    Ok(())
}
fn remove_owned_profile(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("无法清理此账号的 AuthBaton 临时目录，请重试移除"),
    }
}
fn parse_claude_owner(owner: &str) -> Option<(&str, &str)> {
    let rest = owner.strip_prefix("claude:")?;
    let (account_uuid, org_uuid) = rest.split_once(':')?;
    if account_uuid.is_empty() || org_uuid.is_empty() {
        return None;
    }
    Some((account_uuid, org_uuid))
}

/// What a new login is called until its email is known.
fn placeholder_label(provider: &str) -> &'static str {
    if provider == "codex" {
        "Codex 账号"
    } else {
        "Claude Code 账号"
    }
}
/// A name nobody chose (what the add sheet or the service filled in, or the masked email earlier builds
/// stored) gives way to the full login email.
fn email_name(label: &str, email: &str) -> Option<String> {
    const FILLED_IN: [&str; 5] = [
        "Codex 账号",
        "Claude Code 账号",
        "Claude 账号",
        "原生账号",
        "恢复的原生账号",
    ];
    let chosen = !FILLED_IN.contains(&label) && label != crate::credentials::masked(email);
    (email.contains('@')
        && !email.contains("***@")
        && !chosen
        && label != email
        && valid_label(email).is_ok())
    .then(|| email.to_string())
}
fn name_after_email(account: &mut Account) -> bool {
    let name = account
        .metadata
        .as_ref()
        .and_then(|m| email_name(&account.label, &m.display));
    if let Some(name) = name {
        account.label = name;
        true
    } else {
        false
    }
}
fn valid_label(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 60 || value.chars().any(char::is_control) {
        Err("账号名称须为 1–60 个可见字符")
    } else {
        Ok(value.into())
    }
}
fn due(account: &Account, time: u64) -> bool {
    account.automatic
        && account.metadata.is_some()
        && account.pending_profile.is_none()
        && account.next_check <= time
        && !matches!(account.state.as_str(), "reauth" | "attention" | "checking")
        // Claude results of unknown outcome or not yet written back reconcile automatically.
        && !(account.provider == "codex" && account.state == "unsaved")
}
fn next_due(metadata: Option<&Metadata>, time: u64) -> u64 {
    metadata
        .and_then(|m| m.expires_at)
        .map(|t| (time + 1800).min(t.saturating_sub(600).max(time + 30)))
        .unwrap_or(time + 1800)
}
/// A check that got no answer, which a missing network explains.
fn unanswered(state: &str) -> bool {
    matches!(state, "retry" | "uncertain")
}
fn backoff(failures: u32) -> u64 {
    match failures {
        0 | 1 => 60,
        2 => 300,
        3 => 900,
        _ => 3600,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheduler_does_not_retry_uncertain_refresh_or_override_pause() {
        let mut a = Account {
            metadata: Some(Metadata {
                owner: "test".into(),
                display: "test".into(),
                plan: "pro".into(),
                expires_at: None,
                refresh_expires_at: None,
            }),
            native: false,
            automatic: true,
            state: "attention".into(),
            next_check: 1,
            warmup: None,
            ..Account::new("id".into(), "claude", "test".into())
        };
        assert!(!due(&a, 2));
        a.state = "healthy".into();
        assert!(due(&a, 2));
        a.automatic = false;
        assert!(!due(&a, 2));
        assert_eq!(backoff(99), 3600);
    }
}

#[cfg(test)]
#[path = "native_smoke_tests.rs"]
mod native_smoke_tests;

#[cfg(test)]
#[path = "claude_live_switch_tests.rs"]
mod claude_live_switch_tests;

#[cfg(test)]
#[path = "boundary_tests.rs"]
mod boundary_tests;
