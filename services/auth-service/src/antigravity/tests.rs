//! The runtime against a fake Antigravity: an in-memory keychain and Vault, a desktop language
//! server and private ones that answer as whoever they were given. Synthetic values only.
use super::*;
use std::sync::atomic::AtomicU16;

const DESKTOP: u16 = 1;

#[derive(Default)]
struct Fake {
    keychain: Mutex<Option<Vec<u8>>>,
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
        Ok(self.0.keychain.lock().unwrap().clone())
    }
    fn write_login(&self, raw: &[u8]) -> Result<()> {
        *self.0.keychain.lock().unwrap() = Some(raw.to_vec());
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
            .command(plain("remove", Some(&nova), None, None, false, true), NOW)
            .is_err(),
        "signed in"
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
    assert!(
        !lab.fake
            .vault
            .lock()
            .unwrap()
            .contains_key(&store::vault_key(&orbit))
    );
    assert_eq!(lab.snapshot(NOW)["accounts"].as_array().unwrap().len(), 1);
    // The state file reads back.
    let state = store::load(&lab.root).unwrap();
    assert_eq!(state.accounts.len(), 1);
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
fn removing_from_the_centre_removes_it_here_and_leaves_other_macs_their_copy() {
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
    a.command("cloud_remove", Some(&nova), true).unwrap();
    a.settle(NOW + 51);
    assert_eq!(
        a.snapshot(NOW)["operation"]["ok"],
        false,
        "the desktop holds nova"
    );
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

    read(&b, &shelf, NOW + 100);
    b.settle(NOW + 100);
    let card = b.snapshot(NOW + 100)["accounts"][0].clone();
    assert_eq!(card["id"], on_b);
    assert!(card["cloud"].is_null(), "unlinked, kept");
    assert_eq!(refresh_in_vault(&b, &on_b).as_deref(), Some("1//orbit"));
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
