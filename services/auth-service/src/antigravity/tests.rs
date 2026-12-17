//! The runtime against a fake Antigravity: an in-memory keychain and Vault, a desktop language
//! server and private ones that answer as whoever they were given. Synthetic values only.
use super::*;
use std::sync::atomic::AtomicU16;

const DESKTOP: u16 = 1;

#[derive(Default)]
struct Fake {
    keychain: Mutex<Option<Vec<u8>>>,
    /// The keychain cannot be read.
    keychain_down: AtomicBool,
    vault: Mutex<HashMap<String, Value>>,
    desktop: AtomicBool,
    agy: AtomicBool,
    /// Each private server's token file, by port.
    files: Mutex<HashMap<u16, Option<Value>>>,
    /// Who each server answers as, by port.
    active: Mutex<HashMap<u16, String>>,
    /// Each account's quota summary, by email.
    quotas: Mutex<HashMap<String, Value>>,
    expired: Mutex<HashSet<String>>,
    calls: Mutex<Vec<(u16, String, Value)>>,
    next_port: AtomicU16,
    login_as: Mutex<Option<Value>>,
    cancelled: AtomicBool,
    claim_failures: Mutex<u32>,
    /// Where the service keeps its files, to note what they say when a reset claim arrives.
    watch_disk: Mutex<Option<PathBuf>>,
    disk_at_claim: Mutex<Option<store::State>>,
    /// No private server starts.
    isolate_down: AtomicBool,
}

struct FakeSystem(Arc<Fake>);
struct FakeServer {
    fake: Arc<Fake>,
    port: u16,
}

fn credential(email: &str, refresh: &str) -> Value {
    json!({"token":{"access_token":"ya29.synthetic","token_type":"Bearer","refresh_token":refresh,
        "expiry":"2026-12-07T20:00:12+08:00","expires_in":3599},"auth_method":"consumer",
        "id_token_email":email,"writer_id":"w"})
}

fn quota(
    gemini_five: f64,
    gemini_five_resets: Option<&str>,
    gemini_week: f64,
    resets: Value,
) -> Value {
    let mut five = json!({"bucketId":"gemini-5h","window":"5h","remainingFraction":gemini_five});
    if let Some(at) = gemini_five_resets {
        five["resetTime"] = json!(at);
    }
    json!({"response":{"groups":[
        {"displayName":"Gemini Models","description":"Models within this group: Gemini 4 Neon",
         "buckets":[{"bucketId":"gemini-weekly","window":"weekly","remainingFraction":gemini_week,"resetTime":"2026-12-12T23:47:37Z"}, five]}],
        "bankedResets": resets}})
}

/// Gemini beside the Claude and GPT group: what is left of each one's five hours and week, and when the five hours
/// reset.
fn two_groups(gemini: (f64, f64), others: (f64, f64), five_resets: &str) -> Value {
    let group = |name: &str, models: &str, id: &str, (five, week): (f64, f64)| {
        json!({"displayName": name, "description": format!("Models within this group: {models}"),
            "buckets":[
                {"bucketId":format!("{id}-weekly"),"window":"weekly","remainingFraction":week,"resetTime":"2026-12-12T23:47:37Z"},
                {"bucketId":format!("{id}-5h"),"window":"5h","remainingFraction":five,"resetTime":five_resets}]})
    };
    json!({"response":{"groups":[
        group("Gemini Models", "Gemini 4 Neon", "gemini", gemini),
        group("Claude and GPT models", "Claude Opus 5.5", "3p", others)],
        "bankedResets": []}})
}

impl Fake {
    fn call(&self, port: u16, method: &str, body: &Value) -> Result<Value> {
        self.calls
            .lock()
            .unwrap()
            .push((port, method.into(), body.clone()));
        match method {
            "GetAllCascadeTrajectories" => Ok(json!({"trajectorySummaries":{}})),
            "HasAuthToken" => {
                let given = if port == DESKTOP {
                    self.keychain
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(|raw| login::decode(raw).ok())
                } else {
                    let mut files = self.files.lock().unwrap();
                    let file = files.get_mut(&port).and_then(|f| f.as_mut());
                    // A private server renews the access token it was given.
                    if let Some(file) = file {
                        file["token"]["access_token"] = json!("ya29.renewed");
                    }
                    files.get(&port).cloned().flatten()
                };
                if let Some(email) = given.as_ref().and_then(login::email) {
                    self.active.lock().unwrap().insert(port, email);
                }
                Ok(json!({}))
            }
            "GetUserStatus" => {
                let email = self.answers_as(port).ok_or(EXPIRED)?;
                if self.expired.lock().unwrap().contains(&email) {
                    return Err(EXPIRED);
                }
                Ok(
                    json!({"userStatus":{"email":email,"cascadeModelConfigData":{"clientModelConfigs":[
                    {"label":"Gemini 4 Neon (High)","modelOrAlias":{"model":"MODEL_PLACEHOLDER_M1"}},
                    {"label":"Gemini 4 Neon (Low)","modelOrAlias":{"model":"MODEL_PLACEHOLDER_M2"}},
                    {"label":"Claude Opus 5.5","modelOrAlias":{"model":"MODEL_PLACEHOLDER_M3"}}]}}}),
                )
            }
            "RetrieveUserQuotaSummary" => {
                let email = self.answers_as(port).ok_or(EXPIRED)?;
                if self.expired.lock().unwrap().contains(&email) {
                    return Err(EXPIRED);
                }
                self.quotas
                    .lock()
                    .unwrap()
                    .get(&email)
                    .cloned()
                    .ok_or("Antigravity 语言服务报错")
            }
            "ClaimBankedQuotaReset" => {
                if let Some(root) = &*self.watch_disk.lock().unwrap() {
                    *self.disk_at_claim.lock().unwrap() = store::load(root).ok();
                }
                let mut failures = self.claim_failures.lock().unwrap();
                if *failures > 0 {
                    *failures -= 1;
                    return Err("Antigravity 服务暂时不可用");
                }
                let email = self
                    .active
                    .lock()
                    .unwrap()
                    .get(&port)
                    .cloned()
                    .ok_or(EXPIRED)?;
                let summary = quota(1.0, None, 1.0, json!([]));
                self.quotas.lock().unwrap().insert(email, summary.clone());
                Ok(json!({"response":{"quotaSummary": summary["response"]}}))
            }
            "Login" => {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    if self.cancelled.load(Ordering::Acquire) {
                        return Err("Antigravity 语言服务报错");
                    }
                    if let Some(signed) = self.login_as.lock().unwrap().clone() {
                        self.files.lock().unwrap().insert(port, Some(signed));
                        return Ok(json!({}));
                    }
                    if Instant::now() >= deadline {
                        return Err("Antigravity 语言服务没有按时回应");
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            "GetLoginSession" => Ok(
                json!({"active":true,"authUrl":"https://accounts.google.com/o/oauth2/auth?state=s","mode":"LOGIN_SESSION_MODE_LOOPBACK"}),
            ),
            "CancelLogin" => {
                self.cancelled.store(true, Ordering::Release);
                Ok(json!({}))
            }
            _ => Err("Antigravity 接口名无效"),
        }
    }
    /// The desktop starts as whoever the keychain held.
    fn answers_as(&self, port: u16) -> Option<String> {
        let mut active = self.active.lock().unwrap();
        if port == DESKTOP && !active.contains_key(&port) {
            active.insert(port, self.signed_in()?);
        }
        active.get(&port).cloned()
    }
    fn methods(&self, port: Option<u16>, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, m, _)| m == method && port.is_none_or(|port| port == *p))
            .map(|(_, _, body)| body.clone())
            .collect()
    }
    fn signed_in(&self) -> Option<String> {
        login::email(&login::decode(self.keychain.lock().unwrap().as_ref()?).ok()?)
    }
}

impl System for FakeSystem {
    fn read_login(&self) -> Result<Option<Vec<u8>>> {
        if self.0.keychain_down.load(Ordering::Acquire) {
            return Err("keychain unavailable");
        }
        Ok(self.0.keychain.lock().unwrap().clone())
    }
    fn write_login(&self, raw: &[u8]) -> Result<()> {
        *self.0.keychain.lock().unwrap() = Some(raw.to_vec());
        Ok(())
    }
    fn clear_login(&self) -> Result<()> {
        *self.0.keychain.lock().unwrap() = None;
        Ok(())
    }
    fn vault_read(&self, key: &str) -> Result<Option<Value>> {
        Ok(self.0.vault.lock().unwrap().get(key).cloned())
    }
    fn vault_write(&self, key: &str, value: &Value) -> Result<()> {
        self.0
            .vault
            .lock()
            .unwrap()
            .insert(key.into(), value.clone());
        Ok(())
    }
    fn vault_delete(&self, key: &str) -> Result<()> {
        self.0.vault.lock().unwrap().remove(key);
        Ok(())
    }
    fn installed(&self) -> bool {
        true
    }
    fn agy_running(&self) -> bool {
        self.0.agy.load(Ordering::Acquire)
    }
    fn desktop(&self) -> Option<Endpoint> {
        self.0.desktop.load(Ordering::Acquire).then(|| Endpoint {
            port: DESKTOP,
            csrf: "c".into(),
        })
    }
    fn call(&self, at: &Endpoint, method: &str, body: &Value, _: Duration) -> Result<Value> {
        self.0.call(at.port, method, body)
    }
    fn isolate(&self, credential: Option<&Value>) -> Result<Box<dyn Isolated>> {
        if self.0.isolate_down.load(Ordering::Acquire) {
            return Err("无法启动 Antigravity 语言服务");
        }
        let port = 100 + self.0.next_port.fetch_add(1, Ordering::AcqRel);
        self.0
            .files
            .lock()
            .unwrap()
            .insert(port, credential.cloned());
        Ok(Box::new(FakeServer {
            fake: self.0.clone(),
            port,
        }))
    }
}

impl Isolated for FakeServer {
    fn endpoint(&self) -> Endpoint {
        Endpoint {
            port: self.port,
            csrf: "c".into(),
        }
    }
    fn put(&mut self, credential: &Value) -> Result<()> {
        self.fake
            .files
            .lock()
            .unwrap()
            .insert(self.port, Some(credential.clone()));
        Ok(())
    }
    fn saved(&self) -> Result<Option<Value>> {
        Ok(self
            .fake
            .files
            .lock()
            .unwrap()
            .get(&self.port)
            .cloned()
            .flatten())
    }
    fn converse(&self, model: &str, prompt: &str) -> Result<()> {
        self.fake.calls.lock().unwrap().push((
            self.port,
            "converse".into(),
            json!({"model": model, "prompt": prompt}),
        ));
        let email = self
            .fake
            .active
            .lock()
            .unwrap()
            .get(&self.port)
            .cloned()
            .ok_or(EXPIRED)?;
        // The window starts counting.
        if let Some(q) = self.fake.quotas.lock().unwrap().get_mut(&email) {
            q["response"]["groups"][0]["buckets"][1]["remainingFraction"] = json!(0.999);
            q["response"]["groups"][0]["buckets"][1]["resetTime"] = json!("2026-12-08T03:00:00Z");
        }
        Ok(())
    }
}

struct Lab {
    fake: Arc<Fake>,
    runtime: Runtime,
    root: PathBuf,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.runtime.stop();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 2026-12-07 22:00 at UTC+8.
const NOW: u64 = 1_796_652_000;

impl Lab {
    fn new() -> Lab {
        let root =
            std::env::temp_dir().join(format!("ag-runtime-{}", platform::random_id().unwrap()));
        platform::private_dir(&root).unwrap();
        let fake = Arc::new(Fake::default());
        fake.desktop.store(true, Ordering::Release);
        let runtime = Runtime::with(&root, Box::new(FakeSystem(fake.clone())));
        Lab {
            fake,
            runtime,
            root,
        }
    }
    /// Ticks at `now` until nothing runs and nothing more is planned.
    fn settle(&mut self, now: u64) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.runtime.tick(now, habits);
            std::thread::sleep(Duration::from_millis(5));
            let idle = self
                .runtime
                .look
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
                && self
                    .runtime
                    .work
                    .as_ref()
                    .is_none_or(JoinHandle::is_finished)
                && self
                    .runtime
                    .login
                    .as_ref()
                    .is_none_or(JoinHandle::is_finished);
            if idle {
                self.runtime.tick(now, habits);
                if self.runtime.work.is_none()
                    && self.runtime.look.is_none()
                    && self.runtime.pending.is_none()
                {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "the runtime never settled");
        }
    }
    fn command(&mut self, action: &str, account: Option<&str>, confirm: bool) -> Result<()> {
        self.runtime.command(
            Command {
                action,
                account,
                label: None,
                enabled: None,
                auto: None,
                hour: None,
                ids: None,
                rule: None,
                reset_id: None,
                drag: false,
                confirm,
            },
            NOW,
        )
    }
    fn snapshot(&self, now: u64) -> Value {
        self.runtime.snapshot(now)
    }
    /// The service starts again over the same files and the same Antigravity.
    fn restart(&mut self) {
        self.runtime.stop();
        self.runtime = Runtime::with(&self.root, Box::new(FakeSystem(self.fake.clone())));
    }
    fn id(&self, email: &str) -> String {
        self.snapshot(NOW)["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["email"] == email)
            .unwrap_or_else(|| panic!("no account {email}"))["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
    fn sign_in(&self, email: &str, refresh: &str) {
        *self.fake.keychain.lock().unwrap() = Some(
            login::encode(&credential(email, refresh))
                .unwrap()
                .into_bytes(),
        );
    }
    fn set_quota(&self, email: &str, value: Value) {
        self.fake.quotas.lock().unwrap().insert(email.into(), value);
    }
    /// Imports nova (signed in) and adds orbit through a sign-in.
    fn two_accounts(&mut self) -> (String, String) {
        self.sign_in("nova@example.com", "1//nova");
        self.set_quota(
            "nova@example.com",
            quota(0.8, Some("2026-12-07T16:00:00Z"), 0.6, json!([])),
        );
        self.set_quota(
            "orbit@example.com",
            quota(0.9, Some("2026-12-07T16:00:00Z"), 0.9, json!([])),
        );
        self.settle(NOW);
        self.command("import", None, false).unwrap();
        self.settle(NOW);
        *self.fake.login_as.lock().unwrap() = Some(credential("orbit@example.com", "1//orbit"));
        self.command("login", None, false).unwrap();
        self.settle(NOW);
        (self.id("nova@example.com"), self.id("orbit@example.com"))
    }
    fn rule(&mut self, id: &str, participate: bool, order: Order, below: u8) {
        self.runtime
            .command(
                Command {
                    action: "rule",
                    account: Some(id),
                    label: None,
                    enabled: None,
                    auto: None,
                    hour: None,
                    ids: None,
                    rule: Some(RuleInput {
                        participate,
                        order,
                        below,
                    }),
                    reset_id: None,
                    drag: false,
                    confirm: true,
                },
                NOW,
            )
            .unwrap();
    }
    fn relay(&mut self, on: bool) {
        self.runtime
            .command(
                Command {
                    action: "relay",
                    account: None,
                    label: None,
                    enabled: Some(on),
                    auto: None,
                    hour: None,
                    ids: None,
                    rule: None,
                    reset_id: None,
                    drag: false,
                    confirm: true,
                },
                NOW,
            )
            .unwrap();
    }
}

fn habits() -> Habits {
    habit::learn(&habit::Activity::default(), habit::day_of(NOW).0)
}

#[test]
fn importing_and_signing_in_add_accounts_with_their_sign_ins_in_the_vault() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    let snapshot = lab.snapshot(NOW);
    assert_eq!(snapshot["current"], nova);
    assert_eq!(snapshot["accounts"].as_array().unwrap().len(), 2);
    // The finished sign-in names the account it added, so the window can offer to rename it.
    assert_eq!(snapshot["operation"]["kind"], "login");
    assert_eq!(snapshot["operation"]["account"], orbit);
    let vault = lab.fake.vault.lock().unwrap().clone();
    assert_eq!(
        login::email(&vault[&store::vault_key(&nova)]).as_deref(),
        Some("nova@example.com")
    );
    assert_eq!(
        login::email(&vault[&store::vault_key(&orbit)]).as_deref(),
        Some("orbit@example.com")
    );
    // The login page went to the window, and the sign-in landed in a private server, not the keychain.
    assert!(!lab.fake.methods(None, "GetLoginSession").is_empty());
    assert_eq!(lab.fake.signed_in().as_deref(), Some("nova@example.com"));
    // Nothing in the snapshot is a credential.
    let text = snapshot.to_string();
    assert!(!text.contains("1//") && !text.contains("ya29"));
}

#[test]
fn a_switch_keeps_the_old_sign_in_writes_the_new_one_and_tells_the_desktop() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    assert!(
        lab.command("switch", Some(&orbit), false).is_err(),
        "a switch is confirmed"
    );
    // The desktop renewed nova's access token since: the switch keeps that copy.
    let mut renewed = credential("nova@example.com", "1//nova");
    renewed["token"]["access_token"] = json!("ya29.desktop");
    *lab.fake.keychain.lock().unwrap() = Some(login::encode(&renewed).unwrap().into_bytes());
    lab.command("switch", Some(&orbit), true).unwrap();
    lab.settle(NOW);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("orbit@example.com"));
    assert!(!lab.fake.methods(Some(DESKTOP), "HasAuthToken").is_empty());
    // The stale copy was replaced (by the desktop's, then a private server's renewal).
    let kept = lab.fake.vault.lock().unwrap()[&store::vault_key(&nova)].clone();
    assert_ne!(kept["token"]["access_token"], "ya29.synthetic");
    assert_eq!(kept["token"]["refresh_token"], "1//nova");
    let snapshot = lab.snapshot(NOW);
    assert_eq!(snapshot["current"], orbit);
    assert_eq!(snapshot["operation"]["ok"], true);
    assert_eq!(snapshot["records"][0]["kind"], "switch");
}

#[test]
fn no_switch_while_agy_runs() {
    let mut lab = Lab::new();
    let (_, orbit) = lab.two_accounts();
    lab.fake.agy.store(true, Ordering::Release);
    lab.command("switch", Some(&orbit), true).unwrap();
    lab.settle(NOW);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("nova@example.com"));
    assert_eq!(lab.snapshot(NOW)["operation"]["ok"], false);
    assert_eq!(lab.snapshot(NOW)["operation"]["message"], AGY);
}

#[test]
fn a_sign_in_nobody_saved_becomes_an_account_before_it_is_replaced() {
    let mut lab = Lab::new();
    let (_, orbit) = lab.two_accounts();
    lab.sign_in("vega@example.com", "1//vega");
    lab.settle(NOW + 20);
    assert_eq!(lab.snapshot(NOW + 20)["unknown_login"], "vega@example.com");
    lab.command("switch", Some(&orbit), true).unwrap();
    lab.settle(NOW + 20);
    let vega = lab.id("vega@example.com");
    assert_eq!(
        login::email(&lab.fake.vault.lock().unwrap()[&store::vault_key(&vega)]).as_deref(),
        Some("vega@example.com")
    );
    assert_eq!(lab.fake.signed_in().as_deref(), Some("orbit@example.com"));
}

#[test]
fn quota_comes_from_the_desktop_for_the_signed_in_account_and_a_private_server_for_others() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    let snapshot = lab.snapshot(NOW + 1);
    let accounts = snapshot["accounts"].as_array().unwrap();
    let week = |id: &str| {
        accounts.iter().find(|a| a["id"] == id).unwrap()["quota"]["groups"][0]["windows"][0]["remaining"].as_f64()
    };
    assert_eq!(week(&nova), Some(60.0));
    assert_eq!(week(&orbit), Some(90.0));
    assert!(
        !lab.fake
            .methods(Some(DESKTOP), "RetrieveUserQuotaSummary")
            .is_empty()
    );
    // orbit's renewed access token, from the private server, is kept.
    assert_eq!(
        lab.fake.vault.lock().unwrap()[&store::vault_key(&orbit)]["token"]["access_token"],
        "ya29.renewed"
    );
    assert_eq!(
        lab.fake.vault.lock().unwrap()[&store::vault_key(&orbit)]["token"]["refresh_token"],
        "1//orbit"
    );
}

#[test]
fn an_account_google_refuses_needs_signing_in_again_and_cannot_be_switched_to() {
    let mut lab = Lab::new();
    let (_, orbit) = lab.two_accounts();
    lab.fake
        .expired
        .lock()
        .unwrap()
        .insert("orbit@example.com".into());
    lab.command("refresh", Some(&orbit), false).unwrap();
    lab.settle(NOW + 1);
    let snapshot = lab.snapshot(NOW + 1);
    let row = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == orbit)
        .unwrap()
        .clone();
    assert_eq!(row["needs_login"], true);
    assert!(lab.command("switch", Some(&orbit), true).is_err());
    // Signing in again clears it.
    lab.fake.expired.lock().unwrap().clear();
    *lab.fake.login_as.lock().unwrap() = Some(credential("orbit@example.com", "1//orbit2"));
    lab.command("login", None, false).unwrap();
    lab.settle(NOW + 2);
    let snapshot = lab.snapshot(NOW + 2);
    let row = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == orbit)
        .unwrap()
        .clone();
    assert_eq!(row["needs_login"], false);
}

#[test]
fn signing_in_again_as_the_desktop_s_account_gives_the_desktop_the_new_sign_in() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    let in_keychain = |lab: &Lab| {
        let raw = lab.fake.keychain.lock().unwrap().clone()?;
        let held = login::decode(&raw).ok()?;
        login::refresh_token(&held).map(str::to_string)
    };
    // The desktop is signed in with nova ("1//nova"); the person signs nova in again. While agy
    // runs the desktop's copy cannot be replaced, so the new sign-in is not taken either.
    *lab.fake.login_as.lock().unwrap() = Some(credential("nova@example.com", "1//nova-2"));
    lab.fake.agy.store(true, Ordering::Release);
    lab.command("login", None, false).unwrap();
    lab.settle(NOW + 1);
    let snapshot = lab.snapshot(NOW + 1);
    assert_eq!(snapshot["operation"]["ok"], false);
    assert_eq!(snapshot["operation"]["message"], AGY_SIGN_IN);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova"));
    assert_eq!(in_keychain(&lab).as_deref(), Some("1//nova"));
    lab.fake.agy.store(false, Ordering::Release);
    let told = lab.fake.methods(Some(DESKTOP), "HasAuthToken").len();
    lab.command("login", None, false).unwrap();
    lab.settle(NOW + 2);
    assert_eq!(lab.snapshot(NOW + 2)["operation"]["ok"], true);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova-2"));
    assert_eq!(in_keychain(&lab).as_deref(), Some("1//nova-2"));
    assert_eq!(
        lab.fake.methods(Some(DESKTOP), "HasAuthToken").len(),
        told + 1,
        "the desktop is told"
    );
    // Nothing puts the old sign-in back: a start, 换上 the same account, a switch away.
    lab.restart();
    lab.settle(NOW + 3);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova-2"));
    lab.command("switch", Some(&nova), true).unwrap();
    lab.settle(NOW + 4);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova-2"));
    lab.command("switch", Some(&orbit), true).unwrap();
    lab.settle(NOW + 5);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova-2"));
    assert_eq!(in_keychain(&lab).as_deref(), Some("1//orbit"));
    // A sign-in for an account the desktop does not hold goes to the Vault alone, as does any
    // while the desktop is signed out.
    *lab.fake.login_as.lock().unwrap() = Some(credential("nova@example.com", "1//nova-3"));
    lab.command("login", None, false).unwrap();
    lab.settle(NOW + 6);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova-3"));
    assert_eq!(in_keychain(&lab).as_deref(), Some("1//orbit"));
    *lab.fake.keychain.lock().unwrap() = None;
    *lab.fake.login_as.lock().unwrap() = Some(credential("orbit@example.com", "1//orbit-2"));
    lab.command("login", None, false).unwrap();
    lab.settle(NOW + 7);
    assert_eq!(
        refresh_in_vault(&lab, &orbit).as_deref(),
        Some("1//orbit-2")
    );
    assert_eq!(in_keychain(&lab), None);
}

#[test]
fn a_sign_in_is_saved_while_the_keychain_cannot_be_read() {
    let mut lab = Lab::new();
    let (nova, _) = lab.two_accounts();
    lab.fake.keychain_down.store(true, Ordering::Release);
    *lab.fake.login_as.lock().unwrap() = Some(credential("nova@example.com", "1//nova-2"));
    lab.command("login", None, false).unwrap();
    lab.settle(NOW + 1);
    assert_eq!(lab.snapshot(NOW + 1)["operation"]["ok"], true);
    assert_eq!(refresh_in_vault(&lab, &nova).as_deref(), Some("1//nova-2"));
}

#[test]
fn relay_leave_hands_off_gemini_without_waiting_for_a_low_reading() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.rule(&nova, true, Order::SwitchFirst, 5);
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.relay(true);
    lab.rule(&nova, false, Order::SwitchFirst, 5);
    lab.settle(NOW + 1);
    let snapshot = lab.snapshot(NOW + 1);
    assert_eq!(snapshot["current"], orbit);
    assert_eq!(snapshot["operation"]["ok"], true);
    assert!(
        !lab.runtime
            .shared
            .as_ref()
            .unwrap()
            .state
            .lock()
            .unwrap()
            .account(&nova)
            .unwrap()
            .rule
            .participate
    );
    lab.rule(&orbit, false, Order::SwitchFirst, 5);
    lab.settle(NOW + 2);
    assert_eq!(lab.snapshot(NOW + 2)["current"], orbit);
    assert!(
        !lab.runtime
            .shared
            .as_ref()
            .unwrap()
            .state
            .lock()
            .unwrap()
            .account(&orbit)
            .unwrap()
            .rule
            .participate
    );
}

#[test]
fn relay_leave_counts_only_running_trajectories() {
    assert_eq!(
        running_turns(
            &json!({"trajectorySummaries":{"idle":{"status":"CASCADE_RUN_STATUS_IDLE"},"one":{"status":"CASCADE_RUN_STATUS_BUSY"},"two":{"status":"CASCADE_RUN_STATUS_RUNNING"}}})
        ),
        Ok(2)
    );
    assert!(running_turns(&json!({"trajectorySummaries":{"a":{}}})).is_err());
    assert!(running_turns(&json!({})).is_err());
}

#[test]
fn warmup_placement_rechecks_order_logins_fixed_spans_and_habits_within_one_second() {
    let mut state = State::default();
    for id in ["a", "b", "c"] {
        let mut a = Account {
            id: id.into(),
            ..Default::default()
        };
        a.warmup.mode = WarmMode::Auto;
        state.accounts.push(a);
    }
    let mut live = Live::default();
    let now = NOW;
    let queue = || vec!["b".into(), "a".into()];
    refresh_board(&state, &mut live, habits(), vec!["a".into()], now);
    let fixed = live.board["a"].spans[1].clone();
    assert!(fixed.queued && !live.board["b"].spans[1].queued);
    refresh_board(&state, &mut live, habits(), queue(), now);
    assert_eq!(live.board["b"].spans[1].rank, 0);
    assert_eq!(live.board["a"].spans[1].rank, 1);
    state.accounts[0].warmup.fixed = Some(fixed.clone());
    state.accounts[2].needs_login = true;
    refresh_board(&state, &mut live, habits(), queue(), now);
    assert_eq!(live.board["a"].spans[1], fixed);
    assert!(!live.board.contains_key("c"));
    assert_eq!(live.board["b"].spans[1].count, 2);
    let before = live.board["b"].spans[1].start;
    let mut later = habits();
    later.weekday.start += 60;
    later.weekend.start += 60;
    refresh_board(&state, &mut live, later, queue(), now);
    assert_eq!(live.board["b"].spans[1].start, before + 3600);
    assert_eq!(live.board["a"].spans[1], fixed);
    state.accounts[0].warmup.mode = WarmMode::Off;
    refresh_board(&state, &mut live, later, queue(), now);
    assert_eq!(live.board.len(), 1);
    assert_eq!(live.board["b"].spans[1].count, 1);
}

#[test]
fn a_cached_schedule_does_not_delay_a_new_quota_rejection() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.rule(&nova, true, Order::SwitchFirst, 5);
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.relay(true);
    lab.settle(NOW);
    let shared = lab.runtime.shared.as_ref().unwrap();
    for a in &mut shared.state.lock().unwrap().accounts {
        a.warmup.mode = WarmMode::Auto;
    }
    assert!(plan(shared, NOW, habits).is_none());
    assert!(plan(shared, NOW, habits).is_none());
    let low = quota(0.03, Some("2026-12-07T16:00:00Z"), 0.5, json!([]));
    shared
        .live
        .lock()
        .unwrap()
        .quota
        .get_mut(&nova)
        .unwrap()
        .summary = summary::parse(&low).unwrap();
    assert!(matches!(plan(shared, NOW, habits), Some(Job::Switch { to, .. }) if to == orbit));
}

#[test]
fn the_relay_switches_away_when_gemini_reaches_its_line() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.rule(&nova, true, Order::SwitchFirst, 5);
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.relay(true);
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    assert_eq!(
        lab.fake.signed_in().as_deref(),
        Some("nova@example.com"),
        "above its line: no switch"
    );
    // nova's Gemini goes down to the line.
    lab.set_quota(
        "nova@example.com",
        quota(0.03, Some("2026-12-07T16:00:00Z"), 0.5, json!([])),
    );
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 60);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("orbit@example.com"));
    let snapshot = lab.snapshot(NOW + 60);
    assert_eq!(snapshot["current"], orbit);
    assert_eq!(snapshot["records"][0]["kind"], "relay");
    let row = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == nova)
        .unwrap()
        .clone();
    assert_eq!(row["latch"], "switched");
}

/// The relay's `depleted`: the relay would switch from the signed-in account now and has nowhere to,
/// each other account being at its line. Not when one of them cannot be told, or needs signing in,
/// or no switch would happen anyway.
#[test]
fn depleted_says_every_other_account_in_the_queue_is_at_its_line() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.rule(&nova, true, Order::SwitchFirst, 5);
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.relay(true);
    let relay = |lab: &Lab, now: u64| lab.snapshot(now)["relay"].clone();
    let depleted = |lab: &Lab, now: u64| relay(lab, now)["depleted"].clone();
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    assert_eq!(relay(&lab, NOW + 1)["next"], orbit);
    assert_eq!(depleted(&lab, NOW + 1), false);
    // orbit's Gemini goes down to its line: nova has nowhere to go.
    let five = Some("2026-12-07T16:00:00Z");
    lab.set_quota("orbit@example.com", quota(0.9, five, 0.04, json!([])));
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 60);
    assert_eq!(relay(&lab, NOW + 60)["next"], Value::Null);
    assert_eq!(depleted(&lab, NOW + 60), true);
    // A reading too old to pick a target is too old to say so.
    assert_eq!(depleted(&lab, NOW + 60 + relay::FRESH + 1), false);
    // No switch would happen: agy runs, the relay is off, nova is only ever reset.
    lab.fake.agy.store(true, Ordering::Release);
    lab.settle(NOW + 80);
    assert_eq!(depleted(&lab, NOW + 80), false);
    lab.fake.agy.store(false, Ordering::Release);
    lab.settle(NOW + 100);
    assert_eq!(depleted(&lab, NOW + 100), true);
    lab.relay(false);
    assert_eq!(depleted(&lab, NOW + 100), false);
    lab.relay(true);
    lab.rule(&nova, true, Order::ResetOnly, 5);
    assert_eq!(depleted(&lab, NOW + 100), false);
    lab.rule(&nova, true, Order::SwitchFirst, 5);
    assert_eq!(depleted(&lab, NOW + 100), true);
    // An account that needs signing in is not one to switch to: nobody is left to ask.
    lab.fake
        .expired
        .lock()
        .unwrap()
        .insert("orbit@example.com".into());
    lab.command("refresh", Some(&orbit), false).unwrap();
    lab.settle(NOW + 101);
    assert_eq!(depleted(&lab, NOW + 101), false);
}

#[test]
fn the_other_groups_never_decide_a_switch() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.rule(&nova, true, Order::SwitchFirst, 5);
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.relay(true);
    // Claude and GPT used up on both, Gemini above its line: nothing to do, and orbit is still where nova would go.
    let five = "2026-12-07T16:00:00Z";
    lab.set_quota("nova@example.com", two_groups((0.8, 0.6), (0.0, 0.0), five));
    lab.set_quota(
        "orbit@example.com",
        two_groups((0.9, 0.9), (0.0, 0.0), five),
    );
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    assert_eq!(
        lab.fake.signed_in().as_deref(),
        Some("nova@example.com"),
        "Claude and GPT used up: no switch"
    );
    let snapshot = lab.snapshot(NOW + 1);
    assert_eq!(snapshot["main"], "gemini");
    assert_eq!(snapshot["relay"]["next"], orbit);
    assert!(
        snapshot["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["kind"] != "relay")
    );
    // Gemini at its line: the switch goes to orbit, whose Claude and GPT are still used up.
    lab.set_quota(
        "nova@example.com",
        two_groups((0.03, 0.5), (1.0, 1.0), five),
    );
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 60);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("orbit@example.com"));
    assert_eq!(lab.snapshot(NOW + 60)["records"][0]["kind"], "relay");
}

#[test]
fn the_relay_uses_a_card_first_once_and_with_one_request_id_across_retries() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.rule(&nova, true, Order::ResetFirst, 5);
    lab.rule(&orbit, true, Order::ResetFirst, 5);
    lab.relay(true);
    let card = json!([{"resetId":"r-1","displayLabel":"Weekly reset","remainingCount":1,"claimable":true}]);
    lab.set_quota(
        "nova@example.com",
        quota(0.8, Some("2026-12-07T16:00:00Z"), 0.6, card.clone()),
    );
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    lab.set_quota(
        "nova@example.com",
        quota(0.02, Some("2026-12-07T16:00:00Z"), 0.5, card),
    );
    *lab.fake.claim_failures.lock().unwrap() = 1;
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 60);
    // The first send's outcome is unknown: it is kept and sent again later with the same ID.
    assert_eq!(lab.fake.methods(None, "ClaimBankedQuotaReset").len(), 1);
    lab.settle(NOW + 60 + QUOTA_RETRY);
    let sends = lab.fake.methods(None, "ClaimBankedQuotaReset");
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[0]["requestId"], sends[1]["requestId"]);
    assert_eq!(sends[0]["resetId"], "r-1");
    let snapshot = lab.snapshot(NOW + 60 + QUOTA_RETRY);
    assert_eq!(snapshot["current"], nova, "the card helped: no switch");
    let row = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == nova)
        .unwrap()
        .clone();
    // Back to full: the episode is over, and the next low one may use a card again.
    assert_eq!(row["latch"], Value::Null);
    assert_eq!(row["quota"]["groups"][0]["windows"][0]["remaining"], 100.0);
    assert_eq!(snapshot["records"][0]["kind"], "reset");
}

/// nova, alone in the relay and only ever reset, at its line with one card.
fn low_with_a_card(lab: &mut Lab) -> String {
    let (nova, _) = lab.two_accounts();
    lab.rule(&nova, true, Order::ResetOnly, 5);
    lab.relay(true);
    let card = json!([{"resetId":"r-1","displayLabel":"Weekly reset","remainingCount":1,"claimable":true}]);
    lab.set_quota(
        "nova@example.com",
        quota(0.02, Some("2026-12-07T16:00:00Z"), 0.5, card),
    );
    nova
}

fn latch(lab: &Lab, id: &str, now: u64) -> Value {
    let snapshot = lab.snapshot(now);
    let accounts = snapshot["accounts"].as_array().unwrap();
    accounts.iter().find(|a| a["id"] == id).unwrap()["latch"].clone()
}

#[test]
fn a_reset_that_never_went_out_spends_nothing_and_is_asked_for_again() {
    let mut lab = Lab::new();
    let nova = low_with_a_card(&mut lab);
    // No private server starts: the request cannot go out.
    lab.fake.isolate_down.store(true, Ordering::Release);
    lab.command("refresh", Some(&nova), false).unwrap();
    let mut at = NOW + 60;
    lab.settle(at);
    assert!(lab.fake.methods(None, "ClaimBankedQuotaReset").is_empty());
    assert_eq!(latch(&lab, &nova, at), Value::Null, "the card is not spent");
    assert!(
        store::load(&lab.root).unwrap().claims.is_empty(),
        "no outcome to wait for"
    );
    // However often that happens, the card is used once the request can go out.
    for _ in 0..CLAIM_ATTEMPTS {
        at += QUOTA_RETRY;
        lab.settle(at);
    }
    assert!(lab.fake.methods(None, "ClaimBankedQuotaReset").is_empty());
    lab.fake.isolate_down.store(false, Ordering::Release);
    at += QUOTA_RETRY;
    lab.settle(at);
    assert_eq!(lab.fake.methods(None, "ClaimBankedQuotaReset").len(), 1);
    assert_eq!(latch(&lab, &nova, at), Value::Null, "back above the line");
}

#[test]
fn a_reset_whose_outcome_stays_unknown_is_the_episode_s_one() {
    let mut lab = Lab::new();
    let nova = low_with_a_card(&mut lab);
    *lab.fake.claim_failures.lock().unwrap() = u32::from(CLAIM_ATTEMPTS);
    lab.command("refresh", Some(&nova), false).unwrap();
    let mut at = NOW + 60;
    lab.settle(at);
    for _ in 0..CLAIM_ATTEMPTS + 1 {
        at += QUOTA_RETRY;
        lab.settle(at);
    }
    // Sent with one request ID until given up; it may have gone through, so no other card follows.
    let sends = lab.fake.methods(None, "ClaimBankedQuotaReset");
    assert_eq!(sends.len(), usize::from(CLAIM_ATTEMPTS));
    assert!(
        sends
            .iter()
            .all(|s| s["requestId"] == sends[0]["requestId"])
    );
    assert!(store::load(&lab.root).unwrap().claims.is_empty());
    assert_eq!(latch(&lab, &nova, at), "reset");
}

#[test]
fn a_retry_that_cannot_go_out_leaves_a_reset_that_did_as_the_episode_s_one() {
    let mut lab = Lab::new();
    let nova = low_with_a_card(&mut lab);
    *lab.fake.claim_failures.lock().unwrap() = 1;
    *lab.fake.watch_disk.lock().unwrap() = Some(lab.root.clone());
    lab.command("refresh", Some(&nova), false).unwrap();
    let mut at = NOW + 60;
    lab.settle(at);
    assert_eq!(lab.fake.methods(None, "ClaimBankedQuotaReset").len(), 1);
    // It went out and may have gone through, and the service was killed there: its files are as
    // they were when the request left. Asked again under the same ID only after the restart, and
    // given up on when no retry can go out.
    lab.fake.isolate_down.store(true, Ordering::Release);
    lab.runtime.stop();
    let sent = lab.fake.disk_at_claim.lock().unwrap().take().unwrap();
    store::save(&lab.root, &sent).unwrap();
    lab.restart();
    for _ in 0..CLAIM_ATTEMPTS {
        at += QUOTA_RETRY;
        lab.settle(at);
        assert_eq!(latch(&lab, &nova, at), "reset");
    }
    assert!(store::load(&lab.root).unwrap().claims.is_empty());
    lab.fake.isolate_down.store(false, Ordering::Release);
    at += QUOTA_RETRY;
    lab.settle(at);
    assert_eq!(lab.fake.methods(None, "ClaimBankedQuotaReset").len(), 1);
}

#[test]
fn a_card_is_used_by_hand_only_when_confirmed_and_listed() {
    let mut lab = Lab::new();
    let (nova, _) = lab.two_accounts();
    lab.set_quota(
        "nova@example.com",
        quota(
            0.5,
            Some("2026-12-07T16:00:00Z"),
            0.5,
            json!([{"resetId":"r-9","remainingCount":1,"claimable":true}]),
        ),
    );
    lab.command("refresh", Some(&nova), false).unwrap();
    lab.settle(NOW + 1);
    let claim = |lab: &mut Lab, reset: &str, confirm: bool| {
        lab.runtime.command(
            Command {
                action: "claim",
                account: Some(&nova),
                label: None,
                enabled: None,
                auto: None,
                hour: None,
                ids: None,
                rule: None,
                reset_id: Some(reset),
                drag: false,
                confirm,
            },
            NOW + 1,
        )
    };
    assert!(claim(&mut lab, "r-9", false).is_err());
    assert!(claim(&mut lab, "r-other", true).is_err());
    claim(&mut lab, "r-9", true).unwrap();
    lab.settle(NOW + 2);
    assert_eq!(lab.fake.methods(None, "ClaimBankedQuotaReset").len(), 1);
    assert_eq!(lab.snapshot(NOW + 2)["operation"]["ok"], true);
}

#[test]
fn a_warm_up_by_the_hour_starts_an_idle_window_once_with_the_cheapest_model() {
    let mut lab = Lab::new();
    let (nova, _) = lab.two_accounts();
    // An idle five-hour window: Google still sends a reset time, the reading's time plus five
    // hours (seen 12-08).
    lab.set_quota(
        "nova@example.com",
        quota(1.0, Some("2026-12-07T19:00:00Z"), 0.6, json!([])),
    );
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    let hour = (0..24u8)
        .find(|h| crate::warmup::slot(*h, NOW + 2).is_some_and(|s| NOW + 2 - s < 3600))
        .unwrap();
    lab.runtime
        .command(
            Command {
                action: "warmup",
                account: Some(&nova),
                label: None,
                enabled: Some(true),
                auto: Some(false),
                hour: Some(hour),
                ids: None,
                rule: None,
                reset_id: None,
                drag: false,
                confirm: false,
            },
            NOW + 2,
        )
        .unwrap();
    lab.settle(NOW + 2);
    let sent = lab.fake.methods(None, "converse");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["model"], "MODEL_PLACEHOLDER_M2");
    let snapshot = lab.snapshot(NOW + 2);
    let row = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == nova)
        .unwrap()
        .clone();
    assert_eq!(row["warmup"]["last"]["ok"], true);
    assert_eq!(snapshot["records"][0]["kind"], "warmup");
    // The window runs now: nothing more until it ends.
    lab.settle(NOW + 400);
    assert_eq!(lab.fake.methods(None, "converse").len(), 1);
}

#[test]
fn a_warm_up_starts_gemini_s_window_and_leaves_the_other_groups_alone() {
    let mut lab = Lab::new();
    let (nova, _) = lab.two_accounts();
    // Both groups' five hours are idle.
    lab.set_quota(
        "nova@example.com",
        two_groups((1.0, 0.6), (1.0, 0.6), "2026-12-07T19:00:00Z"),
    );
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    let hour = (0..24u8)
        .find(|h| crate::warmup::slot(*h, NOW + 2).is_some_and(|s| NOW + 2 - s < 3600))
        .unwrap();
    lab.runtime
        .command(
            Command {
                action: "warmup",
                account: Some(&nova),
                label: None,
                enabled: Some(true),
                auto: Some(false),
                hour: Some(hour),
                ids: None,
                rule: None,
                reset_id: None,
                drag: false,
                confirm: false,
            },
            NOW + 2,
        )
        .unwrap();
    lab.settle(NOW + 2);
    lab.settle(NOW + 400);
    let sent = lab.fake.methods(None, "converse");
    assert_eq!(sent.len(), 1, "one message, for Gemini");
    assert_eq!(sent[0]["model"], "MODEL_PLACEHOLDER_M2");
}

#[test]
fn warm_ups_skip_a_week_at_its_line() {
    let mut lab = Lab::new();
    let (nova, _) = lab.two_accounts();
    lab.rule(&nova, false, Order::ResetFirst, 10);
    lab.set_quota("nova@example.com", quota(1.0, None, 0.05, json!([])));
    lab.command("refresh", None, false).unwrap();
    lab.settle(NOW + 1);
    let hour = (0..24u8)
        .find(|h| crate::warmup::slot(*h, NOW + 2).is_some_and(|s| NOW + 2 - s < 3600))
        .unwrap();
    lab.runtime
        .command(
            Command {
                action: "warmup",
                account: Some(&nova),
                label: None,
                enabled: Some(true),
                auto: None,
                hour: Some(hour),
                ids: None,
                rule: None,
                reset_id: None,
                drag: false,
                confirm: false,
            },
            NOW + 2,
        )
        .unwrap();
    lab.settle(NOW + 2);
    assert!(lab.fake.methods(None, "converse").is_empty());
}

fn plain<'a>(
    action: &'a str,
    account: Option<&'a str>,
    label: Option<&'a str>,
    ids: Option<&'a [String]>,
    drag: bool,
    confirm: bool,
) -> Command<'a> {
    Command {
        action,
        account,
        label,
        enabled: None,
        auto: None,
        hour: None,
        ids,
        rule: None,
        reset_id: None,
        drag,
        confirm,
    }
}

#[test]
fn edits_rename_order_hold_and_remove() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    lab.runtime
        .command(
            plain("rename", Some(&orbit), Some(" 备用 "), None, false, false),
            NOW,
        )
        .unwrap();
    let order = vec![orbit.clone(), nova.clone()];
    lab.runtime
        .command(plain("order", None, None, Some(&order), true, false), NOW)
        .unwrap();
    let snapshot = lab.snapshot(NOW);
    assert_eq!(snapshot["accounts"][0]["label"], "备用");
    assert_eq!(snapshot["relay"]["hold_until"], NOW + HOLD);
    assert!(
        lab.runtime
            .command(
                plain(
                    "order",
                    None,
                    None,
                    Some(std::slice::from_ref(&nova)),
                    false,
                    false
                ),
                NOW
            )
            .is_err()
    );
    assert!(
        lab.runtime
            .command(plain("remove", Some(&orbit), None, None, false, false), NOW)
            .is_err(),
        "confirmed"
    );
    lab.runtime
        .command(plain("remove", Some(&orbit), None, None, false, true), NOW)
        .unwrap();
    lab.settle(NOW);
    assert!(
        !lab.fake
            .vault
            .lock()
            .unwrap()
            .contains_key(&store::vault_key(&orbit))
    );
    assert_eq!(lab.snapshot(NOW)["accounts"].as_array().unwrap().len(), 1);
    assert!(
        lab.fake.keychain.lock().unwrap().is_some(),
        "the desktop keeps nova"
    );
    // The state file reads back.
    let state = store::load(&lab.root).unwrap();
    assert_eq!(state.accounts.len(), 1);

    // The account the desktop is signed in with goes too: the desktop signs out (12-09), never
    // while agy runs.
    lab.fake.agy.store(true, Ordering::Release);
    lab.settle(NOW + 20);
    assert_eq!(
        lab.runtime
            .command(plain("remove", Some(&nova), None, None, false, true), NOW),
        Err(AGY_LEAVE)
    );
    lab.fake.agy.store(false, Ordering::Release);
    lab.settle(NOW + 40);
    lab.runtime
        .command(plain("remove", Some(&nova), None, None, false, true), NOW)
        .unwrap();
    lab.settle(NOW + 40);
    let snapshot = lab.snapshot(NOW + 40);
    assert_eq!(
        snapshot["operation"]["ok"], true,
        "{}",
        snapshot["operation"]
    );
    assert!(snapshot["accounts"].as_array().unwrap().is_empty());
    assert_eq!(snapshot["signed_out"], true);
    assert!(lab.fake.keychain.lock().unwrap().is_none());
    assert!(lab.fake.vault.lock().unwrap().is_empty());
    assert!(
        !lab.fake.methods(Some(DESKTOP), "HasAuthToken").is_empty(),
        "the desktop is told"
    );
}

#[test]
fn a_sign_in_can_be_cancelled() {
    let mut lab = Lab::new();
    lab.command("login", None, false).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    lab.command("login_cancel", None, false).unwrap();
    lab.settle(NOW);
    let snapshot = lab.snapshot(NOW);
    assert_eq!(snapshot["operation"]["ok"], false);
    assert!(snapshot["accounts"].as_array().unwrap().is_empty());
}

// MARK: The personal cloud: two Macs and a fake centre that keeps one sign-in per email.

#[derive(Default)]
struct FakeCloud {
    /// id, email, version, sign-in, label
    entries: Vec<(String, String, u64, Value, String)>,
    calls: Vec<String>,
    next: u64,
}

fn centre() -> Arc<Mutex<FakeCloud>> {
    Arc::new(Mutex::new(FakeCloud::default()))
}

fn api(centre: &Arc<Mutex<FakeCloud>>) -> cloud::Api {
    let centre = centre.clone();
    Arc::new(move |action: &str, body: Value| {
        let mut c = centre.lock().unwrap();
        c.calls.push(action.to_string());
        match action {
            "sync.put" => {
                let given = body["credential"].clone();
                let email = login::email(&given).ok_or("invalid")?;
                let digest = cloud::digest(&given).ok_or("invalid")?;
                if let Some(e) = c.entries.iter_mut().find(|e| e.1 == email) {
                    if cloud::digest(&e.3).as_deref() != Some(digest.as_str()) {
                        e.3 = given;
                        e.2 += 1;
                    }
                    return Ok(json!({"id": e.0, "version": e.2}));
                }
                c.next += 1;
                let id = format!("{:032x}", c.next);
                let label = body["label"].as_str().unwrap_or_default().to_string();
                c.entries.push((id.clone(), email, 1, given, label));
                Ok(json!({"id": id, "version": 1}))
            }
            "sync.get" => c
                .entries
                .iter()
                .find(|e| body["id"] == e.0)
                .map(|e| json!({"id": e.0, "version": e.2, "credential": e.3, "owner": format!("antigravity:{}", e.1), "label": e.4}))
                .ok_or(crate::cloud::ACCOUNT_MISSING),
            "remove" => {
                c.entries.retain(|e| body["id"] != e.0);
                Ok(json!({"removed": true}))
            }
            _ => Err("unknown"),
        }
    })
}

/// A directory read of the centre that started at `checked_at`.
fn read(lab: &Lab, centre: &Arc<Mutex<FakeCloud>>, checked_at: u64) {
    let accounts: Vec<Value> = centre
        .lock()
        .unwrap()
        .entries
        .iter()
        .map(|e| json!({"id": e.0, "provider": "antigravity", "version": e.2, "label": e.4}))
        .collect();
    lab.runtime.set_cloud(
        Some(cloud::Link {
            api: api(centre),
            rows: cloud::Link::rows(&accounts),
            checked_at,
        }),
        checked_at,
    );
}

fn calls(centre: &Arc<Mutex<FakeCloud>>) -> Vec<String> {
    std::mem::take(&mut centre.lock().unwrap().calls)
}

fn refresh_in_vault(lab: &Lab, id: &str) -> Option<String> {
    lab.fake
        .vault
        .lock()
        .unwrap()
        .get(&store::vault_key(id))
        .and_then(|c| login::refresh_token(c).map(str::to_string))
}

#[test]
fn an_account_sent_up_on_one_mac_arrives_on_another_outside_the_relay() {
    let shelf = centre();
    let mut a = Lab::new();
    let (_, orbit) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    assert!(calls(&shelf).is_empty(), "nothing is linked yet: no call");
    a.command("cloud_put", Some(&orbit), false)
        .expect_err("confirmed");
    a.command("cloud_put", Some(&orbit), true).unwrap();
    a.settle(NOW + 1);
    let snapshot = a.snapshot(NOW);
    assert_eq!(
        snapshot["operation"]["ok"], true,
        "{}",
        snapshot["operation"]
    );
    let card = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == orbit)
        .unwrap()
        .clone();
    assert_eq!(card["cloud"]["origin"], "this");
    assert_eq!(calls(&shelf), ["sync.put"]);

    let mut b = Lab::new();
    b.settle(NOW);
    read(&b, &shelf, NOW + 40);
    b.settle(NOW + 40);
    let on_b = b.id("orbit@example.com");
    assert_eq!(refresh_in_vault(&b, &on_b).as_deref(), Some("1//orbit"));
    let card = b.snapshot(NOW + 40)["accounts"][0].clone();
    assert_eq!(card["cloud"]["origin"], "other");
    assert_eq!(card["rule"]["participate"], false);
    assert_eq!(calls(&shelf), ["sync.get"]);
    // A later read with nothing new calls nothing.
    read(&b, &shelf, NOW + 80);
    b.settle(NOW + 80);
    assert!(calls(&shelf).is_empty());
    // It would only come back from the cloud: a plain removal is refused.
    assert!(b.command("remove", Some(&on_b), true).is_err());
}

#[test]
fn a_new_sign_in_goes_up_and_replaces_the_other_macs_copy_once_its_desktop_moves_on() {
    let shelf = centre();
    let mut a = Lab::new();
    let (_, orbit) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    a.command("cloud_put", Some(&orbit), true).unwrap();
    a.settle(NOW + 1);
    let mut b = Lab::new();
    b.settle(NOW);
    read(&b, &shelf, NOW + 40);
    b.settle(NOW + 40);
    let on_b = b.id("orbit@example.com");
    // B's desktop is signed in to it.
    b.sign_in("orbit@example.com", "1//orbit");
    b.settle(NOW + 60);
    assert_eq!(b.snapshot(NOW + 60)["current"], on_b);
    calls(&shelf);

    // A signs in to orbit again: a new refresh token, sent up as version 2.
    *a.fake.login_as.lock().unwrap() = Some(credential("orbit@example.com", "1//orbit-2"));
    a.command("login", None, false).unwrap();
    a.settle(NOW + 100);
    read(&a, &shelf, NOW + 101);
    a.settle(NOW + 140);
    assert_eq!(calls(&shelf), ["sync.put"]);
    assert_eq!(shelf.lock().unwrap().entries[0].2, 2);

    // B's desktop holds orbit: its copy stays until the desktop moves on.
    read(&b, &shelf, NOW + 150);
    b.settle(NOW + 150);
    assert!(calls(&shelf).is_empty());
    assert_eq!(refresh_in_vault(&b, &on_b).as_deref(), Some("1//orbit"));
    *b.fake.keychain.lock().unwrap() = None;
    b.settle(NOW + 200);
    read(&b, &shelf, NOW + 201);
    b.settle(NOW + 240);
    assert_eq!(calls(&shelf), ["sync.get"]);
    assert_eq!(refresh_in_vault(&b, &on_b).as_deref(), Some("1//orbit-2"));
    // Taking it back does not send it up again.
    read(&b, &shelf, NOW + 280);
    b.settle(NOW + 280);
    assert!(calls(&shelf).is_empty());
    assert_eq!(shelf.lock().unwrap().entries[0].2, 2);
}

#[test]
fn a_renewal_here_changes_only_the_access_and_sends_nothing() {
    let shelf = centre();
    let mut a = Lab::new();
    let (nova, _) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    a.command("cloud_put", Some(&nova), true).unwrap();
    a.settle(NOW + 1);
    calls(&shelf);
    // The desktop renews: the keychain's access token changes, its refresh token does not.
    let mut renewed = credential("nova@example.com", "1//nova");
    renewed["token"]["access_token"] = json!("ya29.next");
    *a.fake.keychain.lock().unwrap() = Some(login::encode(&renewed).unwrap().into_bytes());
    a.settle(NOW + 40);
    a.settle(NOW + 80);
    assert_eq!(
        a.fake.vault.lock().unwrap()[&store::vault_key(&nova)]["token"]["access_token"],
        "ya29.next"
    );
    assert!(calls(&shelf).is_empty());
}

#[test]
fn removing_from_the_centre_removes_it_on_every_mac_and_signs_the_desktop_out() {
    let shelf = centre();
    let mut a = Lab::new();
    let (nova, orbit) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    a.command("cloud_put", Some(&orbit), true).unwrap();
    a.settle(NOW + 1);
    let mut b = Lab::new();
    b.settle(NOW);
    read(&b, &shelf, NOW + 40);
    b.settle(NOW + 40);
    let on_b = b.id("orbit@example.com");

    a.command("cloud_put", Some(&nova), true).unwrap();
    a.settle(NOW + 50);
    a.command("cloud_remove", Some(&orbit), true).unwrap();
    a.settle(NOW + 52);
    let snapshot = a.snapshot(NOW + 52);
    assert_eq!(
        snapshot["operation"]["ok"], true,
        "{}",
        snapshot["operation"]
    );
    assert_eq!(snapshot["accounts"].as_array().unwrap().len(), 1);
    assert!(
        !a.fake
            .vault
            .lock()
            .unwrap()
            .contains_key(&store::vault_key(&orbit))
    );
    // A read from before the removal does not bring it back.
    a.settle(NOW + 90);
    assert_eq!(
        a.snapshot(NOW + 90)["accounts"].as_array().unwrap().len(),
        1
    );

    // B's desktop is on orbit: B deletes its copy too and signs the desktop out.
    b.command("switch", Some(&on_b), true).unwrap();
    b.settle(NOW + 60);
    assert_eq!(b.fake.signed_in().as_deref(), Some("orbit@example.com"));
    read(&b, &shelf, NOW + 100);
    b.settle(NOW + 100);
    let snapshot = b.snapshot(NOW + 100);
    let emails: Vec<&Value> = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["email"])
        .collect();
    assert_eq!(emails, vec!["nova@example.com"], "nova arrived, orbit went");
    assert_eq!(snapshot["signed_out"], true);
    assert!(refresh_in_vault(&b, &on_b).is_none());
    assert!(b.fake.keychain.lock().unwrap().is_none());

    // The account the desktop is signed in with: removed here as well, the desktop signed out.
    a.command("cloud_remove", Some(&nova), true).unwrap();
    a.settle(NOW + 120);
    let snapshot = a.snapshot(NOW + 120);
    assert_eq!(
        snapshot["operation"]["ok"], true,
        "{}",
        snapshot["operation"]
    );
    assert!(snapshot["accounts"].as_array().unwrap().is_empty());
    assert!(a.fake.keychain.lock().unwrap().is_none());
    assert!(shelf.lock().unwrap().entries.is_empty());
}

#[test]
fn a_read_begun_before_the_cloud_had_an_account_does_not_remove_it() {
    let shelf = centre();
    let mut a = Lab::new();
    let (_, orbit) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    // The job that sends orbit up began five seconds ago; the centre answers now.
    let begun = crate::status::now() - 5;
    a.command("cloud_put", Some(&orbit), true).unwrap();
    a.settle(begun);
    assert_eq!(calls(&shelf), ["sync.put"]);
    // A directory read that began after the job and reached the centre before it: no orbit there yet.
    a.runtime.set_cloud(
        Some(cloud::Link {
            api: api(&shelf),
            rows: vec![],
            checked_at: begun + 1,
        }),
        begun + 1,
    );
    a.settle(begun + 40);
    let snapshot = a.snapshot(begun + 40);
    let card = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == orbit)
        .expect("orbit is still here");
    assert_eq!(card["cloud"]["origin"], "this");
    // A read that began once the centre had it and does not list it: removed on another Mac.
    shelf.lock().unwrap().entries.clear();
    read(&a, &shelf, crate::status::now() + 1);
    a.settle(begun + 80);
    assert!(refresh_in_vault(&a, &orbit).is_none());
}

#[test]
fn a_mac_that_has_the_account_already_is_linked_and_unpairing_keeps_every_sign_in() {
    let shelf = centre();
    let mut a = Lab::new();
    let (_, orbit) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    a.command("cloud_put", Some(&orbit), true).unwrap();
    a.settle(NOW + 1);
    // B signed in to orbit itself, with another refresh token, and is on nova now.
    let mut b = Lab::new();
    *b.fake.login_as.lock().unwrap() = Some(credential("orbit@example.com", "1//orbit-b"));
    b.command("login", None, false).unwrap();
    b.settle(NOW);
    let on_b = b.id("orbit@example.com");
    read(&b, &shelf, NOW + 40);
    b.settle(NOW + 40);
    let accounts = b.snapshot(NOW + 40)["accounts"].clone();
    assert_eq!(accounts.as_array().unwrap().len(), 1, "one row per email");
    assert_eq!(accounts[0]["cloud"]["origin"], "this");
    assert_eq!(
        refresh_in_vault(&b, &on_b).as_deref(),
        Some("1//orbit"),
        "the cloud's copy, newer by version"
    );
    b.runtime.set_cloud(None, NOW + 50);
    assert!(b.snapshot(NOW + 50)["accounts"][0]["cloud"].is_null());
    assert_eq!(refresh_in_vault(&b, &on_b).as_deref(), Some("1//orbit"));
}

// MARK: An external source's accounts (12-09): 只看 takes nothing, the other modes the whole sign-in.

/// A source that hands out sign-ins by account ref; each one asked for is counted.
#[derive(Default)]
struct FakeSource {
    /// account_ref → (email, version, refresh token)
    logins: HashMap<String, (String, u64, String)>,
    asked: Vec<String>,
    refuse: Option<String>,
}

fn source() -> Arc<Mutex<FakeSource>> {
    Arc::new(Mutex::new(FakeSource::default()))
}

fn fetch(source: &Arc<Mutex<FakeSource>>) -> external::Fetch {
    let source = source.clone();
    Arc::new(move |_: &str, account_ref: &str| {
        let mut s = source.lock().unwrap();
        s.asked.push(account_ref.to_string());
        if let Some(message) = &s.refuse {
            return Err(message.clone());
        }
        let (email, version, refresh) = s
            .logins
            .get(account_ref)
            .cloned()
            .ok_or("来源出错（account_not_found）")?;
        Ok(json!({"version": version, "email": email, "credential": credential(&email, &refresh)}))
    })
}

fn entry(account_ref: &str, email: &str, mode: &str, version: u64) -> external::Entry {
    external::Entry {
        source: "src".into(),
        source_label: "平台".into(),
        account_ref: account_ref.into(),
        email: Some(email.into()),
        label: email.into(),
        mode: mode.into(),
        status: "ready".into(),
        version: Some(version),
        quota: json!({"observed_at": NOW - 60, "windows": [{"name": "gemini-5h", "remaining_percent": 70.0, "resets_at": NOW + 3600, "duration_minutes": 300}]}),
        manage_url: "https://center.example/accounts".into(),
        trouble: false,
        lent: mode != "view",
    }
}

fn lend(lab: &Lab, source: &Arc<Mutex<FakeSource>>, entries: Vec<external::Entry>) {
    lab.runtime.set_external(entries, fetch(source));
}

#[test]
fn view_takes_no_sign_in_and_reset_takes_the_whole_one_for_cards_only() {
    let mut lab = Lab::new();
    let (nova, _) = lab.two_accounts();
    let shelf = source();
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 1, "1//vega".into()),
    );
    lab.set_quota(
        "vega@example.com",
        quota(0.5, Some("2026-12-07T16:00:00Z"), 0.5, json!([])),
    );
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "view", 1)],
    );
    lab.settle(NOW);
    assert!(
        shelf.lock().unwrap().asked.is_empty(),
        "只看 asks for nothing"
    );
    let snapshot = lab.snapshot(NOW);
    assert_eq!(snapshot["accounts"].as_array().unwrap().len(), 2);
    let row = &snapshot["external"][0];
    assert_eq!(
        (
            row["key"].as_str(),
            row["mode"].as_str(),
            row["merged"].as_bool()
        ),
        (Some("src:r1"), Some("view"), Some(false))
    );
    assert_eq!(
        row["quota"]["windows"][0]["remaining_percent"], 70.0,
        "the source's own reading"
    );

    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "reset", 1)],
    );
    lab.settle(NOW + 20);
    assert_eq!(shelf.lock().unwrap().asked, vec!["r1"]);
    let vega = lab.id("vega@example.com");
    assert_eq!(refresh_in_vault(&lab, &vega).as_deref(), Some("1//vega"));
    let snapshot = lab.snapshot(NOW + 20);
    assert!(snapshot["external"].as_array().unwrap().is_empty());
    let card = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == vega.as_str())
        .unwrap()
        .clone();
    assert_eq!(card["external"]["mode"], "reset");
    assert_eq!(card["external"]["source_label"], "平台");
    assert!(card["quota"].is_object(), "read like any account");
    // Cards only: no switch, no relay, no warm-up, no cloud, and 移除 is 只看.
    assert_eq!(
        lab.command("switch", Some(&vega), true),
        Err(EXTERNAL_ONLY_RESET)
    );
    let mut rule = plain("rule", Some(&vega), None, None, false, true);
    rule.rule = Some(RuleInput {
        participate: true,
        order: Order::SwitchFirst,
        below: 5,
    });
    assert_eq!(lab.runtime.command(rule, NOW), Err(EXTERNAL_ONLY_RESET));
    assert!(lab.command("cloud_put", Some(&vega), true).is_err());
    assert!(lab.command("remove", Some(&vega), true).is_err());
    // Nothing more is asked for while the version holds.
    lab.settle(NOW + 60);
    assert_eq!(shelf.lock().unwrap().asked.len(), 1);
    // A new sign-in at the source: its new login replaces the copy.
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 2, "1//vega-2".into()),
    );
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "reset", 2)],
    );
    lab.settle(NOW + 80);
    assert_eq!(lab.id("vega@example.com"), vega);
    assert_eq!(refresh_in_vault(&lab, &vega).as_deref(), Some("1//vega-2"));
    assert!(
        lab.fake.signed_in().as_deref() == Some("nova@example.com"),
        "the desktop untouched"
    );
    assert_eq!(lab.id("nova@example.com"), nova);
}

#[test]
fn lowering_to_view_deletes_the_copy_and_the_desktop_moves_to_the_next_or_signs_out() {
    let mut lab = Lab::new();
    let (nova, orbit) = lab.two_accounts();
    let shelf = source();
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 1, "1//vega".into()),
    );
    lab.set_quota(
        "vega@example.com",
        quota(0.5, Some("2026-12-07T16:00:00Z"), 0.5, json!([])),
    );
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "switch", 1)],
    );
    lab.settle(NOW);
    let vega = lab.id("vega@example.com");
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.command("switch", Some(&vega), true).unwrap();
    lab.settle(NOW + 20);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("vega@example.com"));
    assert!(lab.runtime.external_in_use("src:r1"));

    // agy runs: the desktop is not moved, so the copy stays.
    lab.fake.agy.store(true, Ordering::Release);
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "view", 1)],
    );
    lab.settle(NOW + 40);
    assert_eq!(lab.id("vega@example.com"), vega);
    lab.fake.agy.store(false, Ordering::Release);
    lab.settle(NOW + 60);
    let snapshot = lab.snapshot(NOW + 60);
    assert!(
        snapshot["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["id"] != vega.as_str())
    );
    assert!(refresh_in_vault(&lab, &vega).is_none());
    assert_eq!(
        lab.fake.signed_in().as_deref(),
        Some("orbit@example.com"),
        "the relay's next"
    );
    assert_eq!(snapshot["external"][0]["mode"], "view");

    // With nothing else to use, the desktop signs out.
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "switch", 1)],
    );
    lab.settle(NOW + 80);
    let vega = lab.id("vega@example.com");
    lab.command("switch", Some(&vega), true).unwrap();
    lab.settle(NOW + 100);
    for id in [&nova, &orbit] {
        lab.command("remove", Some(id), true).unwrap();
        lab.settle(NOW + 100);
    }
    assert_eq!(lab.fake.signed_in().as_deref(), Some("vega@example.com"));
    lend(&lab, &shelf, vec![]);
    lab.settle(NOW + 120);
    let snapshot = lab.snapshot(NOW + 120);
    assert!(snapshot["accounts"].as_array().unwrap().is_empty());
    assert_eq!(snapshot["signed_out"], true);
    assert!(lab.fake.vault.lock().unwrap().is_empty());
    let last = &snapshot["records"][0];
    assert!(
        last["message"].as_str().unwrap().contains("桌面已退出登录"),
        "{last}"
    );
}

#[test]
fn switching_down_to_cards_takes_the_desktop_off_and_out_of_the_relay() {
    let mut lab = Lab::new();
    let (_, orbit) = lab.two_accounts();
    let shelf = source();
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 1, "1//vega".into()),
    );
    lab.set_quota(
        "vega@example.com",
        quota(0.5, Some("2026-12-07T16:00:00Z"), 0.5, json!([])),
    );
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "switch", 1)],
    );
    lab.settle(NOW);
    let vega = lab.id("vega@example.com");
    lab.rule(&vega, true, Order::SwitchFirst, 5);
    lab.rule(&orbit, true, Order::SwitchFirst, 5);
    lab.command("switch", Some(&vega), true).unwrap();
    lab.settle(NOW + 20);
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "reset", 1)],
    );
    lab.settle(NOW + 40);
    let card = lab.snapshot(NOW + 40)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == vega.as_str())
        .unwrap()
        .clone();
    assert_eq!(card["external"]["mode"], "reset");
    assert_eq!(card["rule"]["participate"], false);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("orbit@example.com"));
    assert_eq!(
        refresh_in_vault(&lab, &vega).as_deref(),
        Some("1//vega"),
        "kept for its cards"
    );
}

#[test]
fn a_newer_sign_in_at_the_source_waits_while_the_desktop_holds_the_account() {
    let mut lab = Lab::new();
    let (_, orbit) = lab.two_accounts();
    let shelf = source();
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 1, "1//vega".into()),
    );
    lab.set_quota(
        "vega@example.com",
        quota(0.5, Some("2026-12-07T16:00:00Z"), 0.5, json!([])),
    );
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "switch", 1)],
    );
    lab.settle(NOW);
    let vega = lab.id("vega@example.com");
    lab.command("switch", Some(&vega), true).unwrap();
    lab.settle(NOW + 20);
    assert_eq!(lab.fake.signed_in().as_deref(), Some("vega@example.com"));
    // The source signs vega in again. The desktop holds the copy from before: taken now, the new
    // one would be replaced by that copy at the next switch.
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 2, "1//vega-2".into()),
    );
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "switch", 2)],
    );
    lab.settle(NOW + 40);
    assert_eq!(shelf.lock().unwrap().asked.len(), 1, "not asked for yet");
    assert_eq!(refresh_in_vault(&lab, &vega).as_deref(), Some("1//vega"));
    // Once the desktop moved on it is taken, and stays.
    lab.command("switch", Some(&orbit), true).unwrap();
    lab.settle(NOW + 60);
    lab.settle(NOW + 80);
    assert_eq!(shelf.lock().unwrap().asked.len(), 2);
    assert_eq!(refresh_in_vault(&lab, &vega).as_deref(), Some("1//vega-2"));
}

#[test]
fn an_account_this_mac_has_is_merged_and_a_refused_sign_in_is_asked_again_later() {
    let mut lab = Lab::new();
    lab.two_accounts();
    let shelf = source();
    lend(
        &lab,
        &shelf,
        vec![entry("r0", "nova@example.com", "switch", 1)],
    );
    lab.settle(NOW);
    assert!(shelf.lock().unwrap().asked.is_empty());
    assert_eq!(lab.snapshot(NOW)["external"][0]["merged"], true);

    shelf.lock().unwrap().refuse = Some("来源出错（reauthorization_required）".into());
    lend(
        &lab,
        &shelf,
        vec![entry("r1", "vega@example.com", "switch", 1)],
    );
    lab.settle(NOW + 20);
    lab.settle(NOW + 40);
    assert_eq!(shelf.lock().unwrap().asked.len(), 1, "once until the retry");
    let snapshot = lab.snapshot(NOW + 40);
    assert_eq!(
        snapshot["external"][0]["error"],
        "来源出错（reauthorization_required）"
    );
    let failures = snapshot["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["ok"] == false)
        .count();
    assert_eq!(failures, 1);
    shelf.lock().unwrap().refuse = None;
    shelf.lock().unwrap().logins.insert(
        "r1".into(),
        ("vega@example.com".into(), 1, "1//vega".into()),
    );
    lab.settle(NOW + 700);
    assert!(
        lab.snapshot(NOW + 700)["external"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    lab.id("vega@example.com");
}

#[test]
fn a_cloud_account_with_an_external_account_s_email_is_not_linked() {
    let shelf = centre();
    let mut a = Lab::new();
    let (_, _) = a.two_accounts();
    read(&a, &shelf, NOW);
    a.settle(NOW);
    let orbit = a.id("orbit@example.com");
    a.command("cloud_put", Some(&orbit), true).unwrap();
    a.settle(NOW + 1);
    let mut b = Lab::new();
    let lender = source();
    lender.lock().unwrap().logins.insert(
        "r1".into(),
        ("orbit@example.com".into(), 1, "1//orbit-x".into()),
    );
    lend(
        &b,
        &lender,
        vec![entry("r1", "orbit@example.com", "reset", 1)],
    );
    b.settle(NOW);
    read(&b, &shelf, NOW + 40);
    b.settle(NOW + 40);
    let accounts = b.snapshot(NOW + 40)["accounts"].clone();
    assert_eq!(accounts.as_array().unwrap().len(), 1);
    assert!(accounts[0]["cloud"].is_null());
    assert_eq!(accounts[0]["external"]["mode"], "reset");
    assert_eq!(
        refresh_in_vault(&b, &b.id("orbit@example.com")).as_deref(),
        Some("1//orbit-x")
    );
}
