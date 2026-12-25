//! External account sources (contract 2026-11-27 §2.8). A synthetic center answers every request;
//! no test reaches a real network, Keychain or center.
use super::cloud_boundary_tests::{finish_desktop, row};
use super::*;
use crate::external::Fail;
use std::cell::RefCell;
use std::rc::Rc;

const SITE: &str = "https://lab.example";
const ENTRY_SECRET: &str = "SYNTHETIC-entry-secret";
const DEVICE_KEY: &str = "SYNTHETIC-device-key";

fn enrollment() -> String {
    URL_SAFE_NO_PAD.encode(
        json!({"site_url":SITE,"code":"pair-1","access_client_id":"synthetic.access","access_client_secret":ENTRY_SECRET})
            .to_string(),
    )
}
fn token(user: &str, generation: u64) -> String {
    let claims = json!({"exp":now()+3600,"generation":generation,"email":format!("{user}@lab.example"),
        "https://api.openai.com/auth":{"chatgpt_user_id":user,"chatgpt_account_id":format!("workspace-{user}"),"chatgpt_plan_type":"team"}});
    format!("x.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()))
}
fn codex_entry(user: &str) -> Value {
    json!({"account_ref":format!("ref-{user}"),"provider":"openai","label":format!("{user} label"),
        "identity":{"email":format!("{user}@lab.example"),"user_id":user,"workspace_id":format!("workspace-{user}")},
        "plan":"team","status":"ready","login_expires_at":now()+20*86400,"quota_readable":true,"credential_version":1,
        "unknown_field":"SYNTHETIC-dropped"})
}
fn claude_entry(user: &str) -> Value {
    json!({"account_ref":format!("ref-{user}"),"provider":"claude","label":format!("{user} label"),
        "identity":{"email":format!("{user}@example.invalid"),"account_uuid":user,"organization_uuid":"synthetic-org"},
        "plan":"max","status":"ready","login_expires_at":now()+20*86400,"quota_readable":true,"credential_version":1})
}
fn antigravity_entry(user: &str) -> Value {
    json!({"account_ref":format!("ref-{user}"),"provider":"antigravity","label":format!("{user} label"),
        "identity":{"email":format!("{}@Example.invalid", user)},"status":"ready","quota_readable":false,"credential_version":2,
        "quota":{"observed_at":now()-60,"windows":[
            {"name":"gemini-5h","remaining_percent":70.5,"resets_at":now()+3600,"duration_minutes":300},
            {"name":"broken","remaining_percent":150}]}})
}
fn codex_lease(user: &str, version: u64) -> Value {
    let t = token(user, version);
    json!({"account_ref":format!("ref-{user}"),"provider":"openai","credential_version":version,"expires_at":now()+3600,
        "credential":{"id_token":t,"access_token":t,"account_id":format!("workspace-{user}")},
        "identity":{"email":format!("{user}@lab.example"),"user_id":user,"workspace_id":format!("workspace-{user}"),"plan":"team"}})
}
fn claude_lease(user: &str, version: u64) -> Value {
    json!({"account_ref":format!("ref-{user}"),"provider":"claude","credential_version":version,"expires_at":now()+3600,
        "credential":{"access_token":format!("SYNTHETIC-access-{user}-{version}"),"expires_at_ms":(now()+3600)*1000,
            "scopes":["user:inference","user:profile"],"subscription_type":"max"},
        "identity":{"email":format!("{user}@example.invalid"),"account_uuid":user,"organization_uuid":"synthetic-org"}})
}
/// A synthetic center: its directory, the lease each account gets, and every request it was sent.
struct Center {
    accounts: Rc<RefCell<Vec<Value>>>,
    leases: Rc<RefCell<HashMap<String, Value>>>,
    calls: Rc<RefCell<Vec<(String, Value)>>>,
    down: Rc<RefCell<Option<Fail>>>,
}
impl Center {
    fn new(accounts: Vec<Value>) -> Self {
        let center = Center {
            accounts: Rc::new(RefCell::new(accounts)),
            leases: Rc::new(RefCell::new(HashMap::new())),
            calls: Rc::new(RefCell::new(vec![])),
            down: Rc::new(RefCell::new(None)),
        };
        for a in center.accounts.borrow().iter() {
            let user = a["account_ref"]
                .as_str()
                .unwrap()
                .trim_start_matches("ref-");
            let lease = if a["provider"] == "openai" {
                codex_lease(user, 1)
            } else {
                claude_lease(user, 1)
            };
            center
                .leases
                .borrow_mut()
                .insert(a["account_ref"].as_str().unwrap().into(), lease);
        }
        let (accounts, leases, calls, down) = (
            center.accounts.clone(),
            center.leases.clone(),
            center.calls.clone(),
            center.down.clone(),
        );
        crate::external::test_transport(Box::new(move |op, body, key| {
            calls.borrow_mut().push((op.into(), body.clone()));
            if let Some(fail) = down.borrow().clone() {
                return Err(fail);
            }
            if op != "enroll" {
                assert_eq!(
                    key,
                    Some(DEVICE_KEY),
                    "every account request carries the device key"
                );
            }
            match op {
                "enroll" => {
                    assert_eq!(body, &json!({"code":"pair-1"}));
                    Ok(
                        json!({"host_id":"authbaton-abc123","label":"Synthetic Mac","device_key":DEVICE_KEY,"role":"account_viewer"}),
                    )
                }
                "accounts" => Ok(
                    json!({"source":{"label":"lab-center","site_url":SITE,"manage_url":format!("{SITE}/accounts")},
                    "accounts":*accounts.borrow(),"read_at":now()}),
                ),
                "lease" => {
                    // Optional, 0–7200: the center renews first when less is left (default 600).
                    if let Some(seconds) = body.get("min_validity_s") {
                        assert!(seconds.as_u64().is_some_and(|s| s <= 7200));
                    }
                    leases
                        .borrow()
                        .get(body["account_ref"].as_str().unwrap())
                        .cloned()
                        .ok_or(Fail::Code("account_not_found".into()))
                }
                "observations" => Ok(json!({"accepted":true})),
                // Antigravity's whole login, for an account the directory lists as ready.
                "login" => {
                    let accounts = accounts.borrow();
                    let a = accounts
                        .iter()
                        .find(|a| {
                            a["account_ref"] == body["account_ref"]
                                && a["provider"] == "antigravity"
                        })
                        .ok_or(Fail::Code("account_not_found".into()))?;
                    if a["status"] == "disabled" {
                        return Err(Fail::Code("account_disabled".into()));
                    }
                    Ok(
                        json!({"account_ref":a["account_ref"],"provider":"antigravity","credential_version":a["credential_version"],
                        "credential":{"access_token":"ya29.SYNTHETIC","refresh_token":"1//SYNTHETIC-refresh","id_token":"x.y.z","expires_at":now()+3000},
                        "identity":{"email":a["identity"]["email"],"subject":"synthetic-sub"}}),
                    )
                }
                _ => panic!("unexpected synthetic center request {op}"),
            }
        }));
        center
    }
    fn ops(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .map(|(op, _)| op.clone())
            .collect()
    }
    fn leased(&self, purpose: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|(op, body)| op == "lease" && body["purpose"] == purpose)
            .count()
    }
}
/// A full Codex login of this Mac.
fn local_codex(user: &str) -> Bundle {
    let t = token(user, 1);
    Bundle {
        provider: "codex".into(),
        identity: Value::Null,
        credential: json!({"auth_mode":"chatgpt","tokens":{"id_token":t,"access_token":t,
            "refresh_token":format!("SYNTHETIC-{user}-refresh"),"account_id":format!("workspace-{user}")}}),
    }
}
/// Pairs, then lets the first access lease land as the next tick would.
fn connect(m: &mut Accounts) {
    m.external_command("connect", Some(&enrollment()), None, None, false, false)
        .unwrap();
    m.external_tick();
    m.external_tick();
}
fn leased_token(center: &Center, account_ref: &str) -> String {
    center.leases.borrow()[account_ref]["credential"]["access_token"]
        .as_str()
        .unwrap()
        .into()
}
/// The row a source made for an account.
fn ext(m: &Accounts, account_ref: &str) -> String {
    m.external
        .config
        .rows
        .iter()
        .find(|(_, r)| r.account_ref == account_ref)
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| panic!("no row for {account_ref}"))
}
fn card(m: &Accounts, id: &str) -> Value {
    m.snapshot()["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == id)
        .unwrap()
        .clone()
}
fn mode(m: &mut Accounts, id: &str, mode: &str) {
    m.external_command("set_mode", None, Some(id), Some(mode), true, false)
        .unwrap();
}
fn sync(m: &mut Accounts) {
    m.external_command("sync", None, None, None, false, false)
        .unwrap();
    m.external_tick();
}
fn relay_rule(id: &str) -> crate::automation::Rule {
    rule(id, crate::automation::Order::SwitchFirst, 5)
}

#[test]
fn pairing_makes_one_row_per_account_merges_this_macs_own_and_keeps_secrets_in_the_vault() {
    let f = Fixture::new();
    let mut m = f.manager();
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, false));
    m.save().unwrap();
    let center = Center::new(vec![
        codex_entry("nova"),
        claude_entry("orbit"),
        claude_entry("lab"),
        json!({"account_ref":"ref-grok","provider":"xai","status":"ready"}),
    ]);
    for bad in ["", "not a pairing string", "e30"] {
        assert!(
            m.external_command("connect", Some(bad), None, None, false, false)
                .is_err()
        );
    }
    assert!(
        center.ops().is_empty(),
        "a bad string never reaches the center"
    );
    m.external_command("connect", Some(&enrollment()), None, None, false, false)
        .unwrap();
    let pairing = m.snapshot()["external"]["sources"][0].clone();
    assert_eq!(
        (pairing["state"].as_str(), pairing["job"].as_str()),
        (Some("connecting"), Some("connecting")),
        "a source being paired reads as connecting, not as one that cannot be reached"
    );
    assert_eq!(
        m.external.config.sources[0].state, "error",
        "nothing from it is usable until the center accepts the pairing"
    );
    m.external_tick();
    m.external_tick();
    assert_eq!(&center.ops()[..2], ["enroll", "accounts"]);
    let source = m.snapshot()["external"]["sources"][0].clone();
    assert_eq!(source["label"], "lab-center");
    assert_eq!(source["site_url"], SITE);
    assert_eq!(source["manage_url"], "https://lab.example/accounts");
    assert_eq!(source["device_label"], "Synthetic Mac");
    assert_eq!(source["state"], "connected");
    assert!(source["error"].is_null());
    assert!(source["read_at"].is_u64());
    assert_eq!(
        source["counts"],
        json!({"codex":1,"claude":2,"antigravity":0})
    );
    assert_eq!(source["default_mode"], "view");
    assert_eq!(
        source["merged"],
        json!([{"provider":"claude","email":"lab@example.invalid"}])
    );
    assert!(source["job"].is_null());
    let source_id = source["id"].as_str().unwrap().to_string();
    // Two external rows; the account this Mac has its own login of shows once, as its own.
    assert_eq!(m.db.accounts.len(), 3);
    let nova = ext(&m, "ref-nova");
    let orbit = ext(&m, "ref-orbit");
    let row = m.db.accounts.iter().find(|a| a.id == nova).unwrap();
    assert_eq!(
        (
            row.state.as_str(),
            row.native,
            row.automatic,
            row.provider.as_str()
        ),
        ("external", false, false, "codex")
    );
    assert_eq!(row.label, "nova@lab.example");
    assert_eq!(row.message, "由外部来源续期；这台 Mac 只用领来的 Access");
    let view = card(&m, &orbit);
    assert_eq!(
        view["external"],
        json!({"source":source_id,"source_label":"lab-center","account_ref":"ref-orbit","mode":"view",
            "joined":false,"quota_readable":true,"status":"ready","source_state":"connected",
            "manage_url":"https://lab.example/accounts","reason":null})
    );
    assert!(view["cloud"].is_null());
    assert!(
        view["refresh_expires_at"]
            .as_u64()
            .is_some_and(|t| t > now() + 19 * 86400)
    );
    assert!(card(&m, "lab")["external"].is_null());
    // The device key and entry token are only in the Vault.
    let vault = f
        .platform
        .vault_read(&crate::external::vault_key(&source_id))
        .unwrap()
        .to_string();
    assert!(vault.contains(DEVICE_KEY) && vault.contains(ENTRY_SECRET));
    let file = fs::read_to_string(f.root.join("external-config.json")).unwrap();
    let snapshot = m.snapshot().to_string();
    for secret in [
        DEVICE_KEY,
        ENTRY_SECRET,
        "SYNTHETIC-access",
        "SYNTHETIC-dropped",
    ] {
        assert!(!file.contains(secret), "{secret}");
        assert!(!snapshot.contains(secret), "{secret}");
    }
    assert!(
        !fs::read_to_string(f.root.join("accounts.sqlite3"))
            .unwrap_or_default()
            .contains(DEVICE_KEY)
    );
    // A second source is refused while one is connected.
    assert_eq!(
        m.external_command("connect", Some(&enrollment()), None, None, false, false),
        Err("已经连着一个外部来源，先断开")
    );
    // Reopened, the rows and their source are still there.
    let reopened = f.manager();
    assert_eq!(reopened.external.config.rows.len(), 2);
    assert_eq!(reopened.external.config.sources[0].state, "connected");
}

#[test]
fn a_pairing_the_center_refuses_leaves_an_error_source_that_a_new_string_repairs() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    *center.down.borrow_mut() = Some(Fail::Code("pairing_expired".into()));
    connect(&mut m);
    let source = m.snapshot()["external"]["sources"][0].clone();
    assert_eq!(source["state"], "error");
    assert_eq!(source["error"], "来源出错（pairing_expired）");
    assert!(m.db.accounts.is_empty());
    *center.down.borrow_mut() = None;
    connect(&mut m);
    assert_eq!(m.snapshot()["external"]["sources"][0]["state"], "connected");
    assert_eq!(m.external.config.sources.len(), 1);
    assert_eq!(m.db.accounts.len(), 1);
    // The pairing stops working: the source says so with the fixed text, the rows stay.
    *center.down.borrow_mut() = Some(Fail::Unpaired);
    sync(&mut m);
    let source = m.snapshot()["external"]["sources"][0].clone();
    assert_eq!(source["state"], "error");
    assert_eq!(
        source["error"],
        "lab-center 的配对已失效，暂时拉不到最新额度，也不能给外部账号用重置卡。"
    );
    assert_eq!(m.db.accounts.len(), 1);
    *center.down.borrow_mut() = Some(Fail::Unreachable("网络不通或超时"));
    sync(&mut m);
    assert_eq!(
        m.snapshot()["external"]["sources"][0]["error"],
        "连不上 lab-center：网络不通或超时"
    );
}

#[test]
fn idle_external_directory_sleeps_but_changes_wake_the_next_tick() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    for _ in 0..4 {
        m.external_tick();
    }
    let id = ext(&m, "ref-nova");
    assert!(!m.external.needs_poll());
    assert!(!m.external.take_rows_due(now()));
    let before = center.ops();
    for _ in 0..100 {
        m.maintenance_at.set(Some(now()));
        m.tick();
    }
    assert_eq!(center.ops(), before);

    // A source read can complete just after a maintenance pass.
    center.accounts.borrow_mut().push(claude_entry("orbit"));
    m.external_command("sync", None, None, None, false, false)
        .unwrap();
    assert!(m.external.needs_poll());
    m.maintenance_at.set(Some(now()));
    m.tick();
    assert!(m.index(&ext(&m, "ref-orbit")).is_ok());
    assert_eq!(ext(&m, "ref-nova"), id);

    // An unchanged directory advances the poll timestamp without rebuilding rows.
    for _ in 0..4 {
        m.external_tick();
    }
    m.external_command("sync", None, None, None, false, false)
        .unwrap();
    assert!(m.external.poll());
    assert!(!m.external.take_rows_due(now()));
    assert!(!m.external.take_sources_changed());
    mode(&mut m, &id, "reset");
    assert!(m.external.needs_poll());
    m.external_tick();
    assert_eq!(m.external.config.rows[&id].mode, "reset");
}

#[test]
fn accounts_that_leave_park_their_mode_and_get_it_back_and_a_local_twin_takes_their_place() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova"), claude_entry("orbit")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    mode(&mut m, &nova, "reset");
    // Gone from the center: not in use, so the row goes and its mode waits.
    center
        .accounts
        .borrow_mut()
        .retain(|a| a["account_ref"] != "ref-nova");
    sync(&mut m);
    assert!(!m.db.accounts.iter().any(|a| a.id == nova));
    let key = format!("{}:ref-nova", m.external.config.sources[0].id);
    assert_eq!(m.external.config.parked[&key].mode, "reset");
    assert!(m.external.config.parked[&key].until > now() + 29 * 86400);
    // Back again: a new row with the mode it had; a new account gets the default mode.
    m.external_command("set_default", None, None, Some("switch"), false, false)
        .unwrap();
    center.accounts.borrow_mut().push(codex_entry("nova"));
    center.accounts.borrow_mut().push(codex_entry("late"));
    m.external_command("sync", None, None, None, false, false)
        .unwrap();
    assert_eq!(m.snapshot()["external"]["sources"][0]["job"], "syncing");
    m.external_tick();
    let late = ext(&m, "ref-late");
    assert_eq!(m.external.config.rows[&late].mode, "switch");
    assert_eq!(
        m.snapshot()["external"]["sources"][0]["default_mode"],
        "switch"
    );
    let back = ext(&m, "ref-nova");
    assert_eq!(m.external.config.rows[&back].mode, "reset");
    assert!(m.external.config.parked.is_empty());
    // This Mac logs in to orbit itself: its own row is shown, the external one is merged.
    let orbit = ext(&m, "ref-orbit");
    let own = claude("orbit", "SYNTHETIC-orbit-local");
    f.platform.vault_write("own", &own.encoded()).unwrap();
    m.db.accounts.push(account("own", &own, false));
    m.external_tick();
    assert!(!m.db.accounts.iter().any(|a| a.id == orbit));
    assert_eq!(
        m.snapshot()["external"]["sources"][0]["merged"],
        json!([{"provider":"claude","email":"orbit@example.invalid"}])
    );
    // Its own row removed, the external row comes back on the next read.
    m.remove("own", true).unwrap();
    sync(&mut m);
    assert!(
        m.external
            .config
            .rows
            .values()
            .any(|r| r.account_ref == "ref-orbit")
    );
    assert_eq!(m.snapshot()["external"]["sources"][0]["merged"], json!([]));
    // A mode parked longer than 30 days is forgotten.
    m.external.config.parked.insert(
        "old:ref".into(),
        crate::external::Parked {
            mode: "switch".into(),
            until: now() - 1,
        },
    );
    m.external_tick();
    assert!(m.external.config.parked.is_empty());
}

fn codex_reading(request: &crate::codex_api::Request) -> crate::codex_api::Response {
    use crate::codex_api::{Request, Response};
    Response {
        status: 200,
        retry_after: None,
        body: match request {
            Request::Usage => {
                json!({"rate_limit":{"primary_window":{"used_percent":40,"reset_at":now()+3600},"secondary_window":{"used_percent":70}},"rate_limit_reset_credits":{"available_count":1}})
            }
            Request::ResetCredits => {
                json!({"available_count":1,"credits":[{"id":"credit-1","reset_type":"codex_rate_limits","status":"available","expires_at":"2026-12-31T00:00:00Z"}]})
            }
            Request::Consume { .. } => json!({"code":"reset"}),
        },
    }
}
fn read_quota(m: &mut Accounts) {
    m.external_tick();
    m.quota.transport = Some(|_, request| Ok(codex_reading(request)));
    m.quota_tick();
    m.quota.stop(now());
}

#[test]
fn modes_allow_quota_to_all_cards_from_reset_and_switching_and_the_relay_only_at_switch() {
    use crate::automation::Config;
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    assert_eq!(
        center.leased("quota"),
        1,
        "a due reading asks for quota access"
    );
    m.reset_transport = Some(|_, request| Ok(codex_reading(request)));
    read_quota(&mut m);
    assert_eq!(card(&m, &nova)["usage"]["state"], "ready");
    m.request_quota(Some(&nova)).unwrap();
    let rules = |id: &str| Config {
        enabled: crate::automation::Enabled::both(false),
        accounts: vec![relay_rule(id)],
    };
    // view: quota only.
    assert_eq!(
        m.reset_quota(&nova, "credit-1", "op-view", true),
        Err("这个外部账号只能看额度：先把它设为可用重置卡")
    );
    assert_eq!(
        m.activate(&nova, true),
        Err("这个外部账号还不能换上本机：先把它设为可换上本机")
    );
    assert_eq!(
        m.configure_strategy(rules(&nova), false),
        Err("这个外部账号还不能加入接力：先把它设为可换上本机")
    );
    assert!(m.db.reset_attempts.is_empty());
    // reset: a card by hand, with access leased for that use; never by a rule, no switching.
    mode(&mut m, &nova, "reset");
    assert!(m.activate(&nova, true).is_err());
    assert!(m.configure_strategy(rules(&nova), false).is_err());
    let trigger = crate::resets::Trigger {
        remaining_percent: 1.0,
        threshold_percent: 5,
        expiring: false,
        early: false,
    };
    assert_eq!(
        m.reset_quota_with_trigger(&nova, "credit-1", "op-auto", true, Some(trigger)),
        Err("只有可换上本机、在接力队列里的外部账号才会自动用卡")
    );
    let uses = center.leased("use");
    m.reset_quota(&nova, "credit-1", "op-hand", true).unwrap();
    m.finish_reset();
    assert_eq!(
        center.leased("use"),
        uses + 1,
        "the card goes with access leased for it"
    );
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::Reset
    );
    // Without access for the use nothing is sent.
    read_quota(&mut m);
    *center.down.borrow_mut() = Some(Fail::Unreachable("网络不通或超时"));
    m.reset_quota(&nova, "credit-1", "op-down", true).unwrap();
    m.finish_reset();
    assert_eq!(
        m.db.reset_attempts[1].outcome,
        crate::resets::Outcome::NotSent
    );
    *center.down.borrow_mut() = None;
    // switch: rules too.
    mode(&mut m, &nova, "switch");
    m.configure_strategy(rules(&nova), false).unwrap();
    assert_eq!(m.db.automation.config.accounts.len(), 1);
    // A source that cannot lend refuses cards by hand as well.
    m.external.config.sources[0].state = "error".into();
    read_quota(&mut m);
    assert_eq!(
        m.reset_quota(&nova, "credit-1", "op-error", true),
        Err("外部来源连不上或配对已失效，暂不能用这个账号")
    );
}

#[test]
fn downgrading_is_refused_in_use_and_takes_the_row_out_of_the_relay_only_when_confirmed() {
    use crate::automation::Config;
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(false),
            accounts: vec![relay_rule("lab"), relay_rule(&orbit)],
        },
        false,
    )
    .unwrap();
    assert_eq!(
        m.external_command("set_mode", None, Some(&orbit), Some("reset"), false, false),
        Err("这个号在自动接力队列里：确认降档后会移出队列，见底线与规则不保留")
    );
    assert_eq!(m.external.config.rows[&orbit].mode, "switch");
    m.external_command("set_mode", None, Some(&orbit), Some("reset"), true, false)
        .unwrap();
    assert_eq!(m.external.config.rows[&orbit].mode, "reset");
    let ids: Vec<_> =
        m.db.automation
            .config
            .accounts
            .iter()
            .map(|r| r.id.clone())
            .collect();
    assert_eq!(ids, ["lab"], "no rule is kept for it");
    // In use for Code: it cannot be lowered until Code moves on.
    mode(&mut m, &orbit, "switch");
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    assert!(row(&m, &orbit).native);
    for lower in ["reset", "view"] {
        assert_eq!(
            m.external_command("set_mode", None, Some(&orbit), Some(lower), true, false),
            Err("Code 正在用这个号，先换到其他账号再降档")
        );
    }
    assert!(
        m.external_command("set_mode", None, Some(&orbit), Some("bogus"), true, false)
            .is_err()
    );
}

#[test]
fn the_relay_skips_an_external_row_whose_source_is_down_and_keeps_its_rule() {
    use crate::automation::Config;
    let f = Fixture::new();
    let mut m = f.manager();
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    let mut current = account("lab", &lab, true);
    current.metadata.as_mut().unwrap().expires_at = Some(now() + 3600);
    m.db.accounts.push(current);
    m.save().unwrap();
    Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![relay_rule("lab"), relay_rule(&orbit)],
        },
        true,
    )
    .unwrap();
    m.quota.record_claude(&orbit, None, 10.0, now());
    assert!(m.strategy_account_ready(row(&m, &orbit)));
    assert_eq!(m.snapshot()["strategy"]["next_claude"], orbit.as_str());
    m.external.config.sources[0].state = "error".into();
    assert!(!m.strategy_account_ready(row(&m, &orbit)));
    assert!(m.snapshot()["strategy"]["next_claude"].is_null());
    assert_eq!(m.db.automation.config.accounts.len(), 2, "the rule stays");
    // The same when the center says the account needs a new login there.
    m.external.config.sources[0].state = "connected".into();
    m.external.config.sources[0].directory[0]["status"] = json!("needs_reauthorization");
    assert!(m.snapshot()["strategy"]["next_claude"].is_null());
    assert_eq!(
        card(&m, &orbit)["external"]["reason"],
        "lab-center 那边需要重新登录这个号"
    );
    // Only a setup-token there: no quota to read or wait for, and the card says why.
    m.external.config.sources[0].directory[0]["status"] = json!("ready");
    m.external.config.sources[0].directory[0]["quota_readable"] = json!(false);
    let view = card(&m, &orbit);
    assert_eq!(
        view["external"]["reason"],
        "只有 setup-token，读不了额度和重置卡"
    );
    assert_eq!(view["external"]["quota_readable"], false);
    assert_eq!(view["usage"]["state"], "unavailable");
    assert_eq!(
        view["usage"]["message"],
        "只有 setup-token，读不了额度和重置卡"
    );
    assert_eq!(
        m.request_quota(Some(&orbit)),
        Err("只有 setup-token，读不了额度和重置卡")
    );
    assert!(!m.quota_access_ready(row(&m, &orbit)));
    assert!(!m.strategy_account_ready(row(&m, &orbit)));
}

#[test]
fn leases_become_access_only_bundles_and_anything_carrying_a_refresh_token_is_refused() {
    use crate::external::lease_of;
    let codex = lease_of(&codex_lease("nova", 3), &codex_entry("nova")).unwrap();
    assert_eq!(codex.version, 3);
    assert_eq!(codex.bundle.credential["auth_mode"], "chatgptAuthTokens");
    assert!(
        codex
            .bundle
            .credential
            .pointer("/tokens/refresh_token")
            .is_none()
    );
    assert!(
        codex.bundle.metadata().is_err(),
        "never a login this Mac could renew"
    );
    assert_eq!(
        codex.bundle.cloud_metadata().unwrap().owner,
        "codex:nova:workspace-nova"
    );
    let claude = lease_of(&claude_lease("orbit", 1), &claude_entry("orbit")).unwrap();
    assert_eq!(
        claude.bundle.identity,
        json!({"accountUuid":"orbit","organizationUuid":"synthetic-org","emailAddress":"orbit@example.invalid"})
    );
    assert_eq!(claude.bundle.credential["subscriptionType"], "max");
    assert!(claude.bundle.credential.get("rateLimitTier").is_none());
    assert_eq!(
        claude.bundle.cloud_metadata().unwrap().owner,
        "claude:orbit:synthetic-org"
    );
    for (mut lease, entry) in [
        (codex_lease("nova", 1), codex_entry("nova")),
        (claude_lease("orbit", 1), claude_entry("orbit")),
    ] {
        lease["credential"]["refresh_token"] = json!("SYNTHETIC-refresh");
        assert_eq!(
            lease_of(&lease, &entry).err(),
            Some(crate::external::CARRIES_REFRESH)
        );
        lease["credential"]
            .as_object_mut()
            .unwrap()
            .remove("refresh_token");
        lease["credential"]["refreshToken"] = json!("SYNTHETIC-refresh");
        assert_eq!(
            lease_of(&lease, &entry).err(),
            Some(crate::external::CARRIES_REFRESH)
        );
    }
    // Someone else's access under this account's ref.
    let mut other = claude_lease("orbit", 1);
    other["identity"]["account_uuid"] = json!("mallory");
    assert_eq!(
        lease_of(&other, &claude_entry("orbit")).err(),
        Some(crate::external::IDENTITY_CHANGED)
    );
    let mut other = codex_lease("nova", 1);
    other["credential"]["access_token"] = json!(token("orbit", 1));
    assert_eq!(
        lease_of(&other, &codex_entry("nova")).err(),
        Some(crate::external::IDENTITY_CHANGED)
    );
    assert!(lease_of(&codex_lease("nova", 1), &claude_entry("nova")).is_err());
    // Through the service: a refused lease is never kept, so the account is not read with it.
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![claude_entry("orbit")]);
    center.leases.borrow_mut().get_mut("ref-orbit").unwrap()["credential"]["refreshToken"] =
        json!("SYNTHETIC-refresh");
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    assert_eq!(center.leased("quota"), 1);
    assert!(!m.quota_access_ready(row(&m, &orbit)));
    assert!(m.bundle(row(&m, &orbit)).is_err());
    assert!(
        !fs::read_to_string(f.root.join("external-config.json"))
            .unwrap()
            .contains("SYNTHETIC-refresh")
    );
}

#[test]
fn external_rows_never_enter_renewal_or_the_cloud_and_outside_the_relay_no_warmup_pi_or_claude_desktop()
 {
    let f = Fixture::new();
    let mut m = f.manager();
    Center::new(vec![codex_entry("nova"), claude_entry("orbit")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    let orbit = ext(&m, "ref-orbit");
    for id in [&nova, &orbit] {
        assert!(m.local_check(id).is_err());
        assert!(m.request_check(id, false).is_err());
        assert!(m.request_check(id, true).is_err());
        assert!(m.check(id, true).is_err());
        assert!(m.retry_save(id).is_err());
        assert_eq!(
            m.configure(id, Some("renamed"), None),
            Err("外部账号只能在来源网页上登录、改名或移除")
        );
        assert!(m.configure(id, None, Some(true)).is_err());
        assert!(m.remove(id, true).is_err());
        let provider = row(&m, id).provider.clone();
        assert!(
            m.begin_login(
                &provider,
                "x",
                Some(id),
                &mut crate::login::LoginManager::new()
            )
            .is_err()
        );
        assert!(
            m.cloud_command("import", None, None, Some(id), true)
                .is_err()
        );
    }
    assert_eq!(
        m.configure_warmup(&orbit, true, None, Some(6)),
        Err("这个外部账号加入接力后才能预热")
    );
    assert_eq!(m.warmup_now(&orbit), Err("这个外部账号加入接力后才能预热"));
    assert!(row(&m, &orbit).warmup.is_none() && row(&m, &orbit).warmup_off.is_none());
    // DB v11 turns Claude warm-up on for every account but external ones.
    let mut old = serde_json::to_value(&m.db).unwrap();
    old["version"] = json!(10);
    f.platform
        .save_db(&f.root.join("accounts.sqlite3"), &old)
        .unwrap();
    let reopened = f.manager();
    assert!(reopened.is_external(&orbit));
    assert!(row(&reopened, &orbit).warmup.is_none() && row(&reopened, &orbit).warmup_off.is_none());
    assert!(m.pi_accounts()["accounts"].as_array().unwrap().is_empty());
    assert_eq!(
        m.pi_access(Some(&nova)),
        Err("这个外部账号加入接力后才能给 pi 用")
    );
    assert!(!m.relay_ready(row(&m, &orbit)));
    // The routine scan never picks them, however due they look.
    for a in &mut m.db.accounts {
        a.next_check = 0;
        a.automatic = true;
    }
    m.last_scan = 0;
    m.tick();
    assert!(m.job.is_none());
    assert!(
        !row(&m, &nova).automatic,
        "the next pass turns it off again"
    );
    // Claude 桌面's quota and Code relay do not count it as an AuthBaton login.
    let snapshot = m.snapshot().to_string();
    assert!(!snapshot.contains("SYNTHETIC-access"));
    assert!(f.platform.vault_read_optional(&orbit).unwrap().is_none());
}

#[test]
fn readings_go_back_to_the_center_once_and_only_after_they_were_read() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    for _ in 0..3 {
        m.external_tick();
    }
    assert!(
        !center.ops().contains(&"observations".to_string()),
        "nothing read, nothing sent"
    );
    m.quota
        .record_claude(&orbit, Some(now() + 3600), 30.0, now());
    m.external_tick();
    m.external_tick();
    let sent: Vec<Value> = center
        .calls
        .borrow()
        .iter()
        .filter(|(op, _)| op == "observations")
        .map(|(_, body)| body.clone())
        .collect();
    assert_eq!(sent.len(), 1, "one reading, one report");
    let body = &sent[0];
    assert_eq!(body["account_ref"], "ref-orbit");
    assert_eq!(body["credential_version"], 1);
    assert!(body["observed_at"].is_u64());
    let windows = body["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0]["kind"], "five_hour");
    assert_eq!(windows[0]["remaining_percent"], 100.0);
    assert_eq!(windows[1]["kind"], "seven_day");
    assert_eq!(windows[1]["remaining_percent"], 70.0);
    assert!(body["reset_credits"].is_null());
    // A failed report is not sent again: the next reading is.
    *center.down.borrow_mut() = Some(Fail::Unreachable("网络不通或超时"));
    m.quota
        .record_claude(&orbit, Some(now() + 3600), 31.0, now() + 1);
    m.external_tick();
    m.external_tick();
    *center.down.borrow_mut() = None;
    m.external_tick();
    let count = center
        .ops()
        .iter()
        .filter(|op| *op == "observations")
        .count();
    assert_eq!(count, 2);
}

#[test]
fn disconnecting_asks_to_switch_away_first_then_drops_rows_rules_and_the_pairing() {
    use crate::automation::Config;
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let center = Center::new(vec![claude_entry("orbit"), codex_entry("nova")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    let source = m.external.config.sources[0].id.clone();
    mode(&mut m, &orbit, "switch");
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(false),
            accounts: vec![relay_rule("lab"), relay_rule(&orbit)],
        },
        false,
    )
    .unwrap();
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    assert!(row(&m, &orbit).native);
    assert!(
        m.external_command("disconnect", None, None, None, false, false)
            .is_err()
    );
    assert_eq!(
        m.external_command("disconnect", None, None, None, true, false),
        Ok(Some(json!({"needs_switch": orbit})))
    );
    assert_eq!(m.db.accounts.len(), 3, "nothing changed yet");
    let before = center.calls.borrow().len();
    m.external_command("disconnect", None, None, None, true, true)
        .unwrap();
    assert_eq!(
        center.calls.borrow().len(),
        before,
        "the center is not called"
    );
    // Back on the row of this Mac it replaced, with its full login.
    assert!(row(&m, "lab").native);
    assert!(native.read(&f.platform).unwrap() == lab);
    assert_eq!(m.db.accounts.len(), 1);
    assert!(m.external.config.rows.is_empty());
    assert!(m.external.config.selected.is_empty());
    let ids: Vec<_> =
        m.db.automation
            .config
            .accounts
            .iter()
            .map(|r| r.id.clone())
            .collect();
    assert_eq!(ids, ["lab"]);
    assert_eq!(
        m.external.config.parked[&format!("{source}:ref-orbit")].mode,
        "switch"
    );
    assert_eq!(
        m.external.config.parked[&format!("{source}:ref-nova")].mode,
        "view"
    );
    assert!(
        f.platform
            .vault_read_optional(&crate::external::vault_key(&source))
            .unwrap()
            .is_none()
    );
    assert!(
        f.platform
            .vault_read_optional("cloud-native-claude")
            .unwrap()
            .is_none()
    );
    assert_eq!(m.snapshot()["external"], json!({"sources":[]}));
    // Nothing reads the source any more.
    m.external.next_directory = 0;
    m.external_tick();
    assert_eq!(center.calls.borrow().len(), before);
    // Paired with the same center again within 30 days: the modes come back.
    connect(&mut m);
    assert_eq!(m.external.config.rows[&ext(&m, "ref-orbit")].mode, "switch");
    assert!(m.external.config.parked.is_empty());
}

#[test]
fn manual_code_external_selection_returns_only_after_the_lease_lands_and_runs_out() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    let mut lab = claude("lab", "SYNTHETIC-lab-refresh");
    lab.credential["expiresAt"] = json!((now() + 3600) * 1000);
    native.initialize(&f.platform, &lab).unwrap();
    m.native_override = Some(native);
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.configure_strategy(
        crate::automation::Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![relay_rule("lab")],
        },
        true,
    )
    .unwrap();
    m.activate_by_person(&orbit, true).unwrap();
    assert!(m.db.automation.manual_code.is_none());
    m.external_tick();
    assert!(m.manual_code(row(&m, &orbit)));
    assert!(!m.external_joined(&orbit));
    assert!(!m.relay_ready(row(&m, &orbit)));
    m.quota.record_claude("lab", None, 15.0, now());
    m.quota.record_claude(&orbit, None, 100.0, now());
    m.automation_tick();
    assert!(row(&m, "lab").native);
    assert!(m.db.automation.manual_code.is_none());
    assert!(!m.external_joined(&orbit));
    assert!(!m.relay_ready(row(&m, &orbit)));
}

#[test]
fn switching_claude_to_an_external_row_leases_for_the_use_and_writes_access_only() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    let renewed = claude("lab", "SYNTHETIC-lab-renewed");
    native.initialize(&f.platform, &renewed).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    // Asked for by a person: access is leased for this use first, in the background.
    m.activate(&orbit, true).unwrap();
    assert_eq!(center.leased("use"), 1);
    assert!(row(&m, "lab").native, "the switch waits for that access");
    m.external_tick();
    let held = native.cloud_read(&f.platform).unwrap();
    assert!(held.credential.get("refreshToken").is_none());
    assert_eq!(held.credential["accessToken"], "SYNTHETIC-access-orbit-1");
    assert_eq!(held.identity["accountUuid"], "orbit");
    assert!(row(&m, &orbit).native && !row(&m, "lab").native);
    assert_eq!(m.external.config.selected["claude"], orbit);
    assert_eq!(m.external.config.previous["claude"], "lab");
    // The login switched away from is kept with the generation its client renewed.
    assert_eq!(f.platform.vault_read("lab").unwrap(), renewed.encoded());
    assert!(
        f.platform
            .vault_read_optional("cloud-native-claude")
            .unwrap()
            .is_some()
    );
    // Before the access in use runs out, it is leased again and rewritten.
    let mut next = claude_lease("orbit", 2);
    next["credential"]["expires_at_ms"] = json!((now() + 7200) * 1000);
    center.leases.borrow_mut().insert("ref-orbit".into(), next);
    m.external.written.insert("claude".into(), (now() + 100, 1));
    m.external_tick();
    m.external_tick();
    assert_eq!(
        native.cloud_read(&f.platform).unwrap().credential["accessToken"],
        "SYNTHETIC-access-orbit-2"
    );
    assert_eq!(m.external.written["claude"].1, 2);
    // Only that renewal asks the center to leave 40 minutes on the access; other leases do not.
    let asked: Vec<Value> = center
        .calls
        .borrow()
        .iter()
        .filter(|(op, _)| op == "lease")
        .map(|(_, body)| body["min_validity_s"].clone())
        .collect();
    assert_eq!(asked.iter().filter(|v| **v == 2400).count(), 1);
    assert!(asked.iter().filter(|v| **v != 2400).all(Value::is_null));
    assert!(asked.len() >= 3);
    // Gone from the center while in use: it stays until switched away, then goes.
    center.accounts.borrow_mut().clear();
    sync(&mut m);
    assert_eq!(row(&m, &orbit).state, "reauth");
    assert_eq!(card(&m, &orbit)["external"]["status"], "gone");
    m.activate("lab", true).unwrap();
    assert!(native.read(&f.platform).unwrap() == renewed);
    assert!(
        f.platform
            .vault_read_optional("cloud-native-claude")
            .unwrap()
            .is_none()
    );
    assert!(m.external.config.selected.is_empty());
    m.external_tick();
    assert!(!m.db.accounts.iter().any(|a| a.id == orbit));
}

#[test]
fn a_switch_whose_lease_fails_says_so_and_changes_nothing() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    *center.down.borrow_mut() = Some(Fail::Code("needs_reauthorization".into()));
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    assert!(row(&m, "lab").native);
    assert!(native.read(&f.platform).unwrap() == lab);
    assert!(
        m.notice
            .as_deref()
            .is_some_and(|n| n.starts_with("没有换上外部账号"))
    );
    assert!(m.external.follow.is_none());
    // The center's answer holds until the next read: the row is not a switch target meanwhile.
    assert_eq!(
        card(&m, &orbit)["external"]["status"],
        "needs_reauthorization"
    );
    // A rule's switch never waits: it asks for the access and tries again later.
    *center.down.borrow_mut() = None;
    m.external.config.sources[0].directory[0]["status"] = json!("ready");
    assert_eq!(
        m.activate_native(&orbit),
        Err("正在向外部来源领取这次要用的 Access，稍后自动重试")
    );
    m.external_tick();
    m.activate_native(&orbit).unwrap();
    assert!(row(&m, &orbit).native);
}

#[test]
fn switching_codex_to_an_external_row_writes_a_login_codex_loads() {
    let f = Fixture::new();
    let mut m = f.manager();
    private_dir(&m.sources.codex_home).unwrap();
    let file = m.sources.codex_home.join("auth.json");
    let local = local_codex("a");
    write_json(&file, &local.credential).unwrap();
    f.platform.vault_write("a", &local.encoded()).unwrap();
    m.db.accounts.push(account("a", &local, true));
    m.save().unwrap();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    mode(&mut m, &nova, "switch");
    m.activate(&nova, true).unwrap();
    m.external_tick();
    let written = read_json(&file).unwrap().unwrap();
    assert_eq!(written["auth_mode"], "chatgpt");
    assert_eq!(written["tokens"]["refresh_token"], "");
    assert_eq!(
        written["tokens"]["access_token"],
        leased_token(&center, "ref-nova")
    );
    assert!(row(&m, &nova).native);
    m.activate("a", true).unwrap();
    assert_eq!(read_json(&file).unwrap().unwrap(), local.credential);
    assert!(row(&m, "a").native);
}

#[test]
fn a_refused_desktop_gets_access_leased_again_naming_the_version_it_was_refused_with() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    let (mut m, _, _) = super::desktop_boundary_tests::setup(&f);
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    mode(&mut m, &nova, "switch");
    m.activate(&nova, true).unwrap();
    m.external_tick();
    finish_desktop(&mut m);
    assert_eq!(m.db.desktop.selected.as_deref(), Some(nova.as_str()));
    assert!(row(&m, &nova).native);
    assert_eq!(
        read_json(&m.sources.codex_home.join("auth.json"))
            .unwrap()
            .unwrap()["tokens"]["refresh_token"],
        ""
    );
    let digest = |token: &str| format!("{:x}", Sha256::digest(token.as_bytes()));
    let held = digest(&leased_token(&center, "ref-nova"));
    center
        .leases
        .borrow_mut()
        .insert("ref-nova".into(), codex_lease("nova", 2));
    let reply = super::desktop_boundary_tests::ask_refresh(&mut m, "workspace-nova", held);
    finish_desktop(&mut m);
    let asked: Vec<Value> = center
        .calls
        .borrow()
        .iter()
        .filter(|(op, body)| op == "lease" && body["rejected_version"] == 1)
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(
        asked.len(),
        1,
        "names the version the desktop was refused with"
    );
    assert_eq!(asked[0]["purpose"], "use");
    m.external_tick();
    m.desktop_tick();
    finish_desktop(&mut m);
    assert!(m.desktop.refresh.is_none());
    assert_eq!(
        digest(
            reply.try_recv().unwrap().unwrap()["accessToken"]
                .as_str()
                .unwrap()
        ),
        digest(&leased_token(&center, "ref-nova"))
    );
}

#[test]
fn a_rule_may_spend_cards_of_a_switch_row_only_with_access_leased_for_it() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    mode(&mut m, &nova, "switch");
    m.reset_transport = Some(|_, request| Ok(codex_reading(request)));
    read_quota(&mut m);
    let trigger = crate::resets::Trigger {
        remaining_percent: 1.0,
        threshold_percent: 5,
        expiring: false,
        early: false,
    };
    let uses = center.leased("use");
    m.reset_quota_with_trigger(&nova, "credit-1", "op-auto", true, Some(trigger))
        .unwrap();
    m.finish_reset();
    assert_eq!(center.leased("use"), uses + 1);
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::Reset
    );
    // The lease set aside for the card is never kept as the row's access.
    let key = format!("{}:ref-nova", m.external.config.sources[0].id);
    assert!(!m.external.use_ready(&key));
}

#[test]
fn an_external_login_running_out_is_named_in_the_sources_words() {
    let f = Fixture::new();
    let mut m = f.manager();
    // The center writes seconds with a fraction (Python's time.time()).
    let mut soon = claude_entry("orbit");
    soon["login_expires_at"] = json!(now() as f64 + 2. * 86400. + 0.25);
    let mut lapsed = claude_entry("vega");
    lapsed["login_expires_at"] = json!(now() as f64 - 60.5);
    let mut unknown = claude_entry("lyra");
    unknown["login_expires_at"] = Value::Null;
    let _center = Center::new(vec![
        soon,
        lapsed,
        unknown,
        claude_entry("rigel"),
        codex_entry("nova"),
    ]);
    connect(&mut m);
    let notice = |r: &str| card(&m, &ext(&m, r))["login_notice"].clone();
    let orbit = notice("ref-orbit");
    assert_eq!(orbit["state"], "soon");
    assert_eq!(
        orbit["message"],
        "lab-center 里的登录还剩约 2 天，到期后这里用不了这个号"
    );
    assert!(
        orbit["expires_at"]
            .as_u64()
            .is_some_and(|t| t > now() + 86400)
    );
    let vega = notice("ref-vega");
    assert_eq!(
        (vega["state"].as_str(), vega["message"].as_str()),
        (Some("expired"), Some("lab-center 里的登录已到期"))
    );
    // 20 days left, no date from the center, or a Codex account: nothing to say.
    for r in ["ref-rigel", "ref-lyra", "ref-nova"] {
        assert!(notice(r).is_null(), "{r}");
    }
    assert!(
        card(&m, &ext(&m, "ref-rigel"))["refresh_expires_at"]
            .as_u64()
            .is_some_and(|t| t > now() + 19 * 86400)
    );
}

/// 12-05: an external row that may be switched to and takes part in the relay is used as this Mac's
/// own accounts are. Its login alone stays at its source.
#[test]
fn a_row_in_the_relay_is_warmed_relayed_and_given_to_pi_as_this_macs_own_are() {
    use crate::automation::{Config, Enabled};
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova"), claude_entry("orbit")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &nova, "switch");
    mode(&mut m, &orbit, "switch");
    m.external_tick();
    // May be switched to, but not in the relay: still apart.
    assert_eq!(card(&m, &orbit)["external"]["joined"], false);
    assert!(card(&m, &orbit)["warmup"].is_null());
    assert!(row(&m, &orbit).warmup.is_none());
    assert!(!m.relay_ready(row(&m, &orbit)));
    assert!(m.pi_accounts()["accounts"].as_array().unwrap().is_empty());
    let relay = |accounts| Config {
        enabled: Enabled::both(true),
        accounts,
    };
    m.configure_strategy(relay(vec![relay_rule(&nova), relay_rule(&orbit)]), true)
        .unwrap();
    for _ in 0..6 {
        m.external_tick();
    }
    // In the relay: the plan a new Claude account starts with, on and automatic.
    let view = card(&m, &orbit);
    assert_eq!(view["external"]["joined"], true);
    assert_eq!(view["warmup"]["enabled"], true);
    assert_eq!(view["warmup"]["auto"], true);
    assert!(
        row(&m, &nova).warmup.is_none(),
        "a Codex account has no window to warm"
    );
    assert!(m.warmup_board(now()).contains_key(&orbit));
    // Switched off by the person, it stays off.
    m.configure_warmup(&orbit, false, None, None).unwrap();
    m.external_tick();
    assert!(row(&m, &orbit).warmup.is_none() && row(&m, &orbit).warmup_off.is_some());
    m.configure_warmup(&orbit, true, Some(true), None).unwrap();
    // The Code relay may use it, and pi gets the access leased for it: never a refresh token.
    assert!(m.relay_ready(row(&m, &orbit)));
    let listed = m.pi_accounts();
    assert_eq!(listed["accounts"][0]["id"], nova.as_str());
    assert_eq!(listed["accounts"][0]["state"], "healthy");
    let access = m.pi_access(Some(&nova)).unwrap();
    assert_eq!(access["state"], "ready");
    assert_eq!(access["account_id"], nova.as_str());
    assert_eq!(access["access_token"], leased_token(&center, "ref-nova"));
    assert!(!access.to_string().contains("refresh"));
    // Without access at hand pi waits while it is leased for this use.
    let uses = center.leased("use");
    m.external.forget(&m.external_key(&nova).unwrap());
    assert_eq!(m.pi_access(Some(&nova)).unwrap()["state"], "waiting");
    assert_eq!(center.leased("use"), uses + 1);
    m.external_tick();
    assert_eq!(m.pi_access(Some(&nova)).unwrap()["state"], "ready");
    // A source that does not answer: nothing uses the row, and its rule stays.
    m.external.config.sources[0].state = "error".into();
    assert!(!m.relay_ready(row(&m, &orbit)));
    assert_eq!(m.pi_accounts()["accounts"][0]["state"], "reauth");
    assert!(m.pi_access(Some(&nova)).is_err());
    m.external.config.sources[0].state = "connected".into();
    // Out of the relay again: apart, with the plan it had left alone.
    m.configure_strategy(relay(vec![]), true).unwrap();
    assert_eq!(card(&m, &orbit)["external"]["joined"], false);
    assert!(card(&m, &orbit)["warmup"].is_null());
    assert!(row(&m, &orbit).warmup.is_some());
    assert!(!m.warmup_board(now()).contains_key(&orbit));
    assert_eq!(m.warmup_now(&orbit), Err("这个外部账号加入接力后才能预热"));
    assert!(!m.relay_ready(row(&m, &orbit)));
    assert!(m.pi_accounts()["accounts"].as_array().unwrap().is_empty());
    assert_eq!(
        m.pi_access(Some(&nova)),
        Err("这个外部账号加入接力后才能给 pi 用")
    );
}

/// Measured 12-05 on a Claude login: the moment the center renews it, the access leased before is
/// revoked. The directory names the login's version, so this Mac sees a renewal within a minute.
#[test]
fn a_login_the_center_renewed_drops_its_lease_and_is_rewritten_where_it_is_in_use() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    assert_eq!(
        native.cloud_read(&f.platform).unwrap().credential["accessToken"],
        "SYNTHETIC-access-orbit-1"
    );
    assert_eq!(m.external.written["claude"].1, 1);
    // Someone else had the center renew the login: far from its expiry here.
    center
        .leases
        .borrow_mut()
        .insert("ref-orbit".into(), claude_lease("orbit", 2));
    center.accounts.borrow_mut()[0]["credential_version"] = json!(2);
    sync(&mut m);
    assert!(
        matches!(m.external_bundle(&orbit), Some(Err(_))),
        "the revoked access is handed to nothing"
    );
    m.external_tick();
    assert_eq!(
        native.cloud_read(&f.platform).unwrap().credential["accessToken"],
        "SYNTHETIC-access-orbit-2"
    );
    assert_eq!(m.external.written["claude"].1, 2);
    assert!(matches!(m.external_bundle(&orbit), Some(Ok(_))));
    // It asked for the login as it is now, naming nothing refused: no second renewal.
    assert!(
        center
            .calls
            .borrow()
            .iter()
            .all(|(op, body)| op != "lease" || body["rejected_version"].is_null())
    );
    // A directory that names the version held changes nothing.
    let leases = center.ops().iter().filter(|op| *op == "lease").count();
    sync(&mut m);
    m.external_tick();
    assert_eq!(
        center.ops().iter().filter(|op| *op == "lease").count(),
        leases
    );
}

/// A 401 with leased access: the center renews the login when the lease asked for names that
/// version. Never for access that only just came in, and once a minute at most.
#[test]
fn a_refused_quota_read_names_the_version_held_once_a_minute_and_never_a_lease_just_in() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    let key = m.external_key(&nova).unwrap();
    let named = |center: &Center| {
        center
            .calls
            .borrow()
            .iter()
            .filter(|(op, body)| op == "lease" && body["rejected_version"] == 1)
            .count()
    };
    assert!(m.external.lease(&key).is_some());
    // Leased a moment ago: what was refused is the access before it.
    assert!(m.external_access_refused(&nova));
    assert_eq!(named(&center), 0);
    m.external.leased_at.insert(key.clone(), now() - 60);
    m.quota.transport = Some(|_, _| {
        Ok(crate::codex_api::Response {
            status: 401,
            retry_after: None,
            body: json!({}),
        })
    });
    m.quota_tick();
    m.quota.stop(now());
    m.quota_tick();
    assert_eq!(card(&m, &nova)["usage"]["state"], "unauthorized");
    assert_eq!(named(&center), 1, "the quota read's 401 names version 1");
    // Refused again within the minute, by whoever still holds the access from before.
    assert!(m.external_access_refused(&nova));
    assert_eq!(named(&center), 1);
    assert!(!m.external_access_refused("not-an-external-row"));
}

/// Access already on its way was asked for naming no version: a 401 that meets it is passed on
/// once that access is in, not counted as passed on already.
#[test]
fn a_refusal_that_meets_a_lease_on_its_way_names_the_version_afterwards() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    let key = m.external_key(&nova).unwrap();
    m.external.leased_at.insert(key, now() - 60);
    let named = || {
        let calls = center.calls.borrow();
        let naming = |(op, body): &&(String, Value)| op == "lease" && body["rejected_version"] == 1;
        calls.iter().filter(naming).count()
    };
    mode(&mut m, &nova, "switch");
    assert!(
        m.external_use_gate(&nova).is_err(),
        "asks, and waits for it"
    );
    assert!(m.external_refreshing(&nova));
    assert!(m.external_access_refused(&nova));
    assert_eq!(named(), 0);
    m.external_tick();
    assert!(m.external_access_refused(&nova));
    assert_eq!(named(), 1);
}

/// Access for a quota read and access for a use are asked for side by side. The reply from before
/// a renewal may come in after the one from after it: its access is revoked already.
#[test]
fn a_lease_that_comes_in_after_a_newer_one_does_not_replace_it() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova")]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    let key = m.external_key(&nova).unwrap();
    let source = m.external.config.sources[0].clone();
    let entry = source.entry("ref-nova").unwrap().clone();
    for (tag, purpose, version) in [("lease", "quota", 2), ("use", "use", 1)] {
        let lease = codex_lease("nova", version);
        center.leases.borrow_mut().insert("ref-nova".into(), lease);
        let (platform, source, entry) = (f.platform.clone(), source.clone(), entry.clone());
        m.external
            .start(&format!("{tag}:{key}"), &source.id.clone(), move || {
                crate::external::lease(&platform, &source, &entry, purpose, None)
            });
    }
    m.external_tick();
    assert_eq!(m.external.lease(&key).unwrap().version, 2);
    assert!(m.external.use_ready(&key), "the use was asked for");
}

#[test]
fn antigravity_accounts_get_no_rows_keep_a_mode_each_and_their_whole_login_is_handed_over() {
    let f = Fixture::new();
    let mut m = f.manager();
    let center = Center::new(vec![codex_entry("nova"), antigravity_entry("vega")]);
    connect(&mut m);
    assert_eq!(
        m.db.accounts.len(),
        1,
        "only Codex and Claude accounts get rows"
    );
    assert!(
        m.external
            .config
            .rows
            .values()
            .all(|r| r.account_ref != "ref-vega")
    );
    assert_eq!(
        m.external_snapshot()["sources"][0]["counts"]["antigravity"],
        1
    );
    let source = m.external.config.sources[0].clone();
    let entry = source.entry("ref-vega").unwrap().clone();
    assert_eq!(
        entry["quota"]["windows"],
        json!([{"name":"gemini-5h","remaining_percent":70.5,"resets_at":entry["quota"]["windows"][0]["resets_at"],"duration_minutes":300}]),
        "a window past 100% is no reading"
    );
    assert_eq!(source.entry("ref-nova").unwrap()["quota"], Value::Null);

    // The mode of each account, by its key; 只看 is the default and is not kept.
    let key = format!("{}:ref-vega", source.id);
    mode(&mut m, &key, "reset");
    assert_eq!(m.external.config.antigravity[&key], "reset");
    mode(&mut m, &key, "view");
    assert!(m.external.config.antigravity.is_empty());
    assert!(
        m.external_command(
            "set_mode",
            None,
            Some("someone:else"),
            Some("reset"),
            true,
            false
        )
        .is_err()
    );
    mode(&mut m, &key, "switch");

    // The whole login, in Antigravity's own shape, checked against the account asked for.
    let got = crate::external::login(&f.platform, &source, "ref-vega").unwrap();
    assert_eq!(
        (got["version"].as_u64(), got["email"].as_str()),
        (Some(2), Some("vega@example.invalid"))
    );
    let record = &got["credential"];
    assert_eq!(
        crate::antigravity::login::refresh_token(record),
        Some("1//SYNTHETIC-refresh")
    );
    assert_eq!(
        crate::antigravity::login::email(record).as_deref(),
        Some("vega@example.invalid")
    );
    assert!(center.ops().contains(&"login".to_string()));
    assert!(
        crate::external::login(&f.platform, &source, "ref-nova")
            .unwrap_err()
            .contains("account_not_found")
    );
    center.accounts.borrow_mut()[1]["status"] = json!("disabled");
    assert!(
        crate::external::login(&f.platform, &source, "ref-vega")
            .unwrap_err()
            .contains("account_disabled")
    );

    // A pairing the center revokes lends nothing any more, until a read goes through again.
    *center.down.borrow_mut() = Some(Fail::Unpaired);
    sync(&mut m);
    assert!(m.external.config.sources[0].unpaired);
    *center.down.borrow_mut() = None;
    sync(&mut m);
    assert!(!m.external.config.sources[0].unpaired);

    // An account that leaves comes back as 只看; disconnecting forgets every mode.
    center
        .accounts
        .borrow_mut()
        .retain(|a| a["provider"] != "antigravity");
    sync(&mut m);
    assert!(m.external.config.antigravity.is_empty());
    center.accounts.borrow_mut().push(antigravity_entry("vega"));
    sync(&mut m);
    mode(&mut m, &key, "reset");
    m.external_command("disconnect", None, None, None, true, false)
        .unwrap();
    assert!(m.external.config.antigravity.is_empty());
}

#[test]
fn a_row_the_directory_gives_no_ids_for_waits_for_its_lease_before_a_rule_acts_on_it() {
    use crate::automation::{Config, Order};
    fn low(request: &crate::codex_api::Request) -> crate::codex_api::Response {
        let mut response = codex_reading(request);
        if let crate::codex_api::Request::Usage = request {
            response.body["rate_limit"]["primary_window"]["used_percent"] = json!(99);
        }
        response
    }
    let f = Fixture::new();
    let mut m = f.manager();
    let mut entry = codex_entry("nova");
    entry.as_object_mut().unwrap().remove("identity");
    let center = Center::new(vec![entry]);
    connect(&mut m);
    let nova = ext(&m, "ref-nova");
    // Whose it is comes from the access leased for it.
    assert_eq!(
        row(&m, &nova).metadata.as_ref().unwrap().owner,
        "codex:nova:workspace-nova"
    );
    mode(&mut m, &nova, "switch");
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![rule(&nova, Order::ResetFirst, 5)],
        },
        true,
    )
    .unwrap();
    m.reset_transport = Some(|_, request| Ok(low(request)));
    let read_low = |m: &mut Accounts| {
        m.quota.transport = Some(|_, request| Ok(low(request)));
        m.quota_tick();
        m.quota.stop(now());
    };
    read_low(&mut m);
    assert!(m.quota.automation_observation(&nova, now()).is_some());
    // The center renews the login: the lease held is dropped, and the owner with it, while the
    // reading at the line is still fresh.
    center.accounts.borrow_mut()[0]["credential_version"] = json!(2);
    center
        .leases
        .borrow_mut()
        .insert("ref-nova".into(), codex_lease("nova", 2));
    m.external_command("sync", None, None, None, false, false)
        .unwrap();
    m.external_tick();
    assert!(row(&m, &nova).metadata.is_none());
    m.automation_tick();
    assert!(m.reset_job.is_none() && m.db.reset_attempts.is_empty());
    assert_eq!(
        m.automation.account_messages[&nova],
        "等待有效认证，尚未发起额度操作"
    );
    // The next lease brings the owner back, and the rule spends the card.
    m.external.tried.clear(); // the wait between asks has passed
    m.external_tick();
    m.external_tick();
    assert!(row(&m, &nova).metadata.is_some());
    read_low(&mut m);
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_some());
    m.finish_reset();
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::Reset
    );
}

/// A terminal session refused with an external row's access: the center renewed the login for
/// someone else, and the directory that would say so is read once a minute.
#[test]
fn a_terminal_session_refused_with_an_external_rows_access_has_it_leased_again_at_once() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    assert_eq!(m.external.written["claude"].1, 1);
    center
        .leases
        .borrow_mut()
        .insert("ref-orbit".into(), claude_lease("orbit", 2));
    assert!(matches!(m.native_resync(), cloud_accounts::Resync::Started));
    assert!(m.native_resync_running());
    m.external_tick();
    assert!(!m.native_resync_running());
    assert_eq!(
        native.cloud_read(&f.platform).unwrap().credential["accessToken"],
        "SYNTHETIC-access-orbit-2"
    );
    assert_eq!(m.external.written["claude"].1, 2);
    // It asked for the login as it is now, naming nothing refused.
    assert!(
        center
            .calls
            .borrow()
            .iter()
            .all(|(op, body)| op != "lease" || body["rejected_version"].is_null())
    );
}

/// 12-22: a login renewed at its source takes the access leased before it out of use at once, a
/// moment before the next lease is in. The Code tab waits that moment out.
#[test]
fn the_code_tab_waits_for_the_lease_of_a_login_just_renewed_and_outlives_a_source_out_of_reach() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let lab = claude("lab", "SYNTHETIC-lab-refresh");
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.db.automation.config.enabled.claude = true;
    m.db.automation.config.accounts.retain(|r| r.id != orbit);
    m.db.automation.config.accounts.push(relay_rule(&orbit));
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    m.claude_desktop_relay = crate::claude_desktop_relay::Runtime::detached();
    let look = |m: &mut Accounts| {
        m.sync_code_relay(
            false,
            None,
            Some("desk".into()),
            Some("synthetic-org".into()),
            None,
        );
    };
    let token = |m: &Accounts, body: Value| {
        m.claude_desktop_relay.exchange("/v1/lease", &body)["access_token"].clone()
    };
    look(&mut m);
    assert_eq!(token(&m, json!({})), "SYNTHETIC-access-orbit-1");
    center
        .leases
        .borrow_mut()
        .insert("ref-orbit".into(), claude_lease("orbit", 2));
    center.accounts.borrow_mut()[0]["credential_version"] = json!(2);
    sync(&mut m);
    look(&mut m);
    std::thread::scope(|scope| {
        let relay = &m.claude_desktop_relay;
        let asked = scope.spawn(|| relay.exchange("/v1/lease", &json!({"remaining_ms": 120})));
        let reply = asked.join().unwrap();
        assert_eq!(reply["active"], false);
        assert!(
            reply["message"].as_str().unwrap().contains(LEASE_WAITS),
            "{reply}"
        );
    });
    m.external_tick();
    look(&mut m);
    assert_eq!(token(&m, json!({})), "SYNTHETIC-access-orbit-2");
    // The source cannot be reached: the access held goes on. An ended pairing takes it back.
    m.external.config.sources[0].state = "error".into();
    look(&mut m);
    assert_eq!(token(&m, json!({})), "SYNTHETIC-access-orbit-2");
    // What the source last said of the account itself still holds.
    m.external.config.sources[0].directory[0]["quota_readable"] = json!(false);
    look(&mut m);
    assert_eq!(token(&m, json!({"remaining_ms": 0})), Value::Null);
    m.external.config.sources[0].directory[0]["quota_readable"] = json!(true);
    look(&mut m);
    assert_eq!(token(&m, json!({})), "SYNTHETIC-access-orbit-2");
    m.external.config.sources[0].unpaired = true;
    look(&mut m);
    assert_eq!(token(&m, json!({"remaining_ms": 0})), Value::Null);
}
/// 12-22: its access went on being lent, and its running out still moves the default login.
#[test]
fn the_default_login_follows_from_an_external_row_whose_source_is_out_of_reach() {
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    m.native_override = Some(native.clone());
    let mut lab = claude("lab", "SYNTHETIC-lab-refresh");
    lab.credential["expiresAt"] = json!((now() + 3600) * 1000);
    native.initialize(&f.platform, &lab).unwrap();
    f.platform.vault_write("lab", &lab.encoded()).unwrap();
    m.db.accounts.push(account("lab", &lab, true));
    m.save().unwrap();
    let _center = Center::new(vec![claude_entry("orbit")]);
    connect(&mut m);
    let orbit = ext(&m, "ref-orbit");
    mode(&mut m, &orbit, "switch");
    m.db.automation.config.enabled.claude = true;
    m.db.automation.config.accounts = vec![relay_rule(&orbit), relay_rule("lab")];
    m.activate(&orbit, true).unwrap();
    m.external_tick();
    let reset = Some(now() + 3600);
    m.quota
        .record_reading("lab", (10.0, reset), (10.0, reset), None, None, now());
    m.claude_desktop_relay = crate::claude_desktop_relay::Runtime::detached();
    m.external.config.sources[0].state = "error".into();
    m.sync_code_relay(
        true,
        None,
        Some("desk".into()),
        Some("synthetic-org".into()),
        None,
    );
    let relay = &m.claude_desktop_relay;
    let first = relay.exchange("/v1/lease", &json!({}));
    assert_eq!(first["access_token"], "SYNTHETIC-access-orbit-1");
    relay.exchange("/v1/outcome", &json!({"id": orbit, "status": 429}));
    let next = relay.exchange("/v1/lease", &json!({"exclude": [orbit]}));
    assert_eq!(next["id"], "lab");
    relay.exchange(
        "/v1/outcome",
        &json!({"id": "lab", "status": 200, "switched": true}),
    );
    m.relay_follow("lab");
    assert_eq!(m.signed_in("claude").unwrap().id, "lab");
}
const LEASE_WAITS: &str = "外部账号的 Access 还在领取";
