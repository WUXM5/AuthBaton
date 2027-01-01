use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    cell::RefCell,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    rc::Rc,
};
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(platform::random_id().unwrap());
        platform::private_dir(&path).unwrap();
        Self(path)
    }
    fn runtime(&self) -> Runtime {
        let helper = self.0.join("helper");
        fs::write(&helper, platform::FAKE_STORE).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let platform = Platform {
            helper,
            fixture_keychain: true,
            recovery_wait: None,
        };
        Runtime::start(&self.0, &self.0, platform)
    }
    fn engine(&self) -> Engine {
        self.runtime().engine.unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn token(who: &str, until: u64) -> String {
    let claims =
        json!({"iss":local::ISSUER,"sub":who,"scope":"grok-cli:access api:access","exp":until});
    format!(
        "private-{who}.{}.fixture",
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}
fn login(who: &str, team: &str) -> Login {
    let until = now() + 7200;
    let at = chrono::DateTime::from_timestamp(until as i64, 0).unwrap();
    local::parse(&json!({"https://auth.x.ai::demo":{"auth_mode":"oidc","key":token(who, until),"user_id":who,"team_id":team,
        "email":format!("{who}@example.invalid"),"expires_at":at.to_rfc3339(),"refresh_token":"synthetic-only"}}))
    .unwrap()
    .unwrap()
}
fn add(e: &mut Engine, login: &Login) -> String {
    e.remember(login, login.identity().unwrap()).unwrap()
}
fn sign_in(e: &mut Engine, login: &Login) -> String {
    let id = add(e, login);
    platform::private_dir(&e.dir()).unwrap();
    platform::write_json(&e.dir().join("auth.json"), &login.map()).unwrap();
    e.state.active = Some(id.clone());
    e.save().unwrap();
    id
}
fn act(e: &mut Engine, request: Request) -> Result<&'static str> {
    e.run(request, &AtomicBool::new(false), &Mutex::new(None))
}
fn ask(action: &str, id: &str) -> Request {
    Request {
        action: action.into(),
        account: Some(id.into()),
        confirm: Some(true),
        ..Default::default()
    }
}
fn poll(e: &mut Engine) {
    let request = Request {
        action: "poll".into(),
        ..Default::default()
    };
    act(e, request).unwrap();
}
fn billing(used: f64) -> Value {
    let at = |t: u64| {
        chrono::DateTime::from_timestamp(t as i64, 0)
            .unwrap()
            .to_rfc3339()
    };
    let start = now() - 86_400;
    json!({"config":{"creditUsagePercent":used,"prepaidBalance":{"val":-1250},"onDemandUsed":{"val":0},
        "currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":at(start),"end":at(start + 604_800)}}})
}
/// What xAI answers for an access: its profile and its quota.
fn upstream(access: &str, profile: Value, quota: Value) {
    local::RESPONSES.with(|map| {
        map.borrow_mut().insert((access.into(), false), profile);
        map.borrow_mut().insert((access.into(), true), quota);
    });
}
fn identity(who: &str) -> Identity {
    login(who, "studio").identity().unwrap()
}

/// The personal cloud's side of a Grok account, as far as a Mac sees it.
#[derive(Default)]
struct Center {
    accounts: Vec<Value>,
    calls: Vec<String>,
    /// The action whose reply is lost once, after it took effect.
    lose: Option<&'static str>,
}
impl Center {
    fn answer(&mut self, action: &str, body: &Value) -> Result<Value> {
        self.calls.push(action.into());
        let index = self.accounts.iter().position(|a| {
            let key = if body["id"].is_string() {
                "id"
            } else {
                "operation"
            };
            a[key] == body[key]
        });
        let reply = match action {
            "accounts" => {
                let rows: Vec<Value> = self
                    .accounts
                    .iter()
                    .cloned()
                    .map(|mut a| {
                        a.as_object_mut().unwrap().remove("bundle");
                        a
                    })
                    .collect();
                json!({"accounts":rows,"devices":[]})
            }
            "import" => {
                assert_eq!(body["bundle"]["provider"], "xai");
                assert!(body["bundle"]["identity"].get("entry").is_none());
                let id = body["replace_id"].as_str().unwrap_or("moved").to_string();
                self.accounts.retain(|a| a["id"] != id.as_str());
                self.accounts.push(json!({"id":id,"provider":"xai","label":body["label"],"plan":"Studio","owner":body["bundle"]["identity"]["owner"],
                    "state":"awaiting_handoff","version":1,"expires_at":now() + 7200,"operation":body["operation"],"bundle":body["bundle"]}));
                json!({"id":id})
            }
            "import.commit" | "export.begin" => {
                let a = &mut self.accounts[index.unwrap()];
                a["state"] = json!(if action == "import.commit" {
                    "ready"
                } else {
                    "exporting"
                });
                a["operation"] = body["operation"].clone();
                a.clone()
            }
            "import.abort" | "export.commit" | "remove" => {
                if let Some(i) = index {
                    self.accounts.remove(i);
                }
                json!({})
            }
            "export.abort" => {
                self.accounts[index.unwrap()]["state"] = json!("ready");
                json!({})
            }
            "lease" => {
                let a = &self.accounts[index.unwrap()];
                json!({"id":a["id"],"provider":"xai","owner":a["owner"],"version":a["version"],"expires_at":a["expires_at"],"access_token":a["access"]})
            }
            _ => panic!("unexpected {action}"),
        };
        if self.lose == Some(action) {
            self.lose = None;
            return Err("测试答复丢失");
        }
        Ok(reply)
    }
}
struct Cloud {
    center: Rc<RefCell<Center>>,
    runtime: cloud::Runtime,
    platform: Platform,
}
impl Cloud {
    fn new(t: &Fixture, platform: &Platform) -> Self {
        let mut runtime = cloud::Runtime::open(&t.0).unwrap();
        runtime.config.paired = true;
        runtime.config.device_id = Some("d".into());
        runtime.config.endpoint = "https://owned.example.invalid".into();
        let device = json!({"token":"synthetic-device","endpoint":runtime.config.endpoint});
        platform.vault_write("cloud-device-v1", &device).unwrap();
        let center = Rc::new(RefCell::new(Center::default()));
        let side = center.clone();
        cloud::test_transport(Box::new(move |_, action, token, body| {
            assert_eq!(token, Some("synthetic-device"));
            side.borrow_mut().answer(action, &body)
        }));
        Self {
            center,
            runtime,
            platform: platform.clone(),
        }
    }
    fn hold(&mut self, who: &str, used: f64) -> String {
        let id = format!("cloud-{who}");
        let until = now() + 7200;
        let access = token(who, until);
        upstream(
            &access,
            json!({"userId":who,"teamId":"studio","email":format!("{who}@example.invalid"),"teamName":"Studio"}),
            billing(used),
        );
        self.center.borrow_mut().accounts.push(
            json!({"id":id,"provider":"xai","label":"X***","plan":"Studio","owner":identity(who).owner(),"state":"ready",
                "version":1,"expires_at":until,"access":access,"used_by":[{"device_id":"d","label":"Mac","at":5}]}),
        );
        id
    }
    fn settle(&mut self) {
        while !self.runtime.light.is_empty() {
            self.runtime.poll();
        }
    }
    /// A directory read and a lease of each account in it, as the service's own rounds do.
    fn read(&mut self) {
        let p = self.platform.clone();
        self.runtime
            .start_light("directory", p.clone(), cloud::sync_directory)
            .unwrap();
        self.settle();
        let ready: Vec<String> = grok_accounts(&self.runtime.config)
            .filter(|a| a["state"] == "ready")
            .map(|a| a["id"].as_str().unwrap().to_string())
            .collect();
        for id in ready {
            if self
                .center
                .borrow()
                .accounts
                .iter()
                .any(|a| a["id"] == id.as_str() && a["access"].is_string())
            {
                self.runtime
                    .start_light("lease", p.clone(), move |c, p| cloud::lease(c, p, id, None))
                    .unwrap();
                self.settle();
            }
        }
    }
    fn give(&self, e: &mut Engine) {
        e.shared = Shared::of(&self.runtime);
    }
}

#[test]
fn leader_changes_only_its_key_and_refuses_drift() {
    let t = Fixture::new();
    let p = t.0.join("config.toml");
    for raw in [
        "# first\n[cli]\nuse_leader = false # keep\nfoo = 1\n",
        "cli.use_leader = false\n[other]\nx = 2\n",
        "[other]\nvalue = 'unchanged'\n",
    ] {
        fs::write(&p, raw).unwrap();
        let edit = local::set_leader(&t.0, None, Some(true)).unwrap();
        assert_eq!(local::leader(&local::config(&t.0).unwrap().1), Some(true));
        local::set_leader(&t.0, edit.as_ref(), None).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap().trim(), raw.trim());
    }
    let edit = local::set_leader(&t.0, None, Some(true)).unwrap();
    fs::write(&p, "[cli]\nuse_leader=false\n").unwrap();
    assert!(local::set_leader(&t.0, edit.as_ref(), None).is_err());
    assert!(local::set_leader(&t.0, None, None).unwrap().is_none());
}
#[test]
fn no_existing_file_restore_and_bad_paths() {
    let t = Fixture::new();
    let p = t.0.join("config.toml");
    let e = local::set_leader(&t.0, None, Some(true)).unwrap();
    local::set_leader(&t.0, e.as_ref(), None).unwrap();
    assert!(!p.exists());
    fs::write(&p, "[cli]\nuse_leader=true\nuse_leader=false\n").unwrap();
    assert!(local::set_leader(&t.0, None, Some(true)).is_err());
    fs::remove_file(&p).unwrap();
    symlink(t.0.join("elsewhere"), &p).unwrap();
    assert!(local::file(&p).is_err());
}
#[test]
fn reads_week_with_cents_and_never_guesses_when_omitted() {
    let mut v = json!({"config":{"creditUsagePercent":32,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-11-01T00:00:00Z","end":"2026-11-08T00:00:00Z"},"prepaidBalance":{"val":"1250"},"onDemandUsed":{"val":0}}});
    let t = date(&v["config"]["currentPeriod"]["start"]).unwrap();
    let q = Quota::from(&v, t).unwrap();
    assert_eq!(q.remaining, 68.);
    assert_eq!(q.used, Some(0));
    assert_eq!(q.prepaid, Some(1250));
    assert!(q.cap.is_none());
    for (signed, expected) in [
        (json!("-1250"), Some(1250)),
        (json!(0), Some(0)),
        (json!(i64::MIN), None),
        (Value::Null, None),
    ] {
        v["config"]["prepaidBalance"]["val"] = signed;
        assert_eq!(Quota::from(&v, t).unwrap().prepaid, expected);
    }
    assert!(Quota::from(&v, t + 604800).is_err());
    v["config"]["creditUsagePercent"] = Value::Null;
    assert!(Quota::from(&v, t).is_err());
}
#[test]
fn switching_writes_only_the_login_and_shows_no_credential() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let first = add(e, &login("one", "studio"));
    let second = add(e, &login("two", "another"));
    e.apply(&first, false).unwrap();
    let path = e.dir().join("auth.json");
    let before = fs::read(&path).unwrap();
    for _ in 0..3 {
        assert!(e.check(&second).is_err());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let lock = local::lock(&e.dir(), "auth.json.commit.lock").unwrap();
    assert!(e.apply(&second, false).is_err());
    drop(lock);
    // No window is open: another team's account only starts new sessions.
    let mut switch = ask("switch", &second);
    assert!(act(e, ask("switch", &second)).is_err());
    switch.expected = Some(first.clone());
    act(e, switch).unwrap();
    assert_eq!(e.state.active.as_ref(), Some(&second));
    assert!(act(e, ask("remove", &second)).is_err());
    e.apply(&first, false).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    act(e, ask("remove", &second)).unwrap();
    let state = fs::read_to_string(e.root.join("state.json")).unwrap();
    let snapshot = r.snapshot(&cloud::Runtime::open(&t.0).unwrap()).to_string();
    for s in [&state, &snapshot] {
        assert!(!s.contains("private-") && !s.contains("synthetic-only"));
    }
}
#[test]
fn an_expired_login_can_still_be_switched_to_and_asks_for_no_new_one() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let mut l = login("one", "studio");
    l.entry["expires_at"] = json!("2026-01-02T00:00:00Z");
    // What xAI says to an access that ran out.
    upstream(
        l.entry["key"].as_str().unwrap(),
        json!("refused"),
        json!("refused"),
    );
    let id = add(e, &l);
    assert_eq!(e.check(&id), Err(local::EXPIRED));
    e.apply(&id, false).unwrap();
    assert_eq!(e.state.active.as_ref(), Some(&id));
    let row = e.state.row_mut(&id).unwrap();
    row.expires = Some(now() + 600);
    assert_eq!(e.check(&id), Err(local::REFUSED));
    let none = cloud::Runtime::open(&t.0).unwrap();
    assert_eq!(r.snapshot(&none)["accounts"][0]["reauth"], true);
}
#[test]
fn a_leader_that_cannot_be_read_stops_a_switch() {
    let t = Fixture::new();
    let mut e = t.engine();
    let id = add(&mut e, &login("one", "same"));
    platform::private_dir(&e.dir()).unwrap();
    fs::write(e.dir().join("leader.sock"), "not a leader").unwrap();
    assert!(e.apply(&id, true).is_err());
    assert!(!e.dir().join("auth.json").exists());
}
#[test]
fn enterprise_configuration_and_multiple_login_slots_are_preserved() {
    let t = Fixture::new();
    fs::write(
        t.0.join("config.toml"),
        "[auth]\nauth_provider_command='company'\n",
    )
    .unwrap();
    assert!(local::set_leader(&t.0, None, Some(true)).is_err());
    let mut m = login("person", "a").map();
    m["xai::api_key"] = json!({"auth_mode":"api_key","key":"synthetic"});
    assert!(local::parse(&m).is_err());
    let other = json!({"https://other.invalid::demo":{"auth_mode":"oidc","key":"synthetic"}});
    assert!(local::parse(&other).is_err());
}
#[test]
fn uncertain_switch_is_reconciled_only_from_actual_storage() {
    let t = Fixture::new();
    let mut e = t.engine();
    let a = login("a", "t");
    let id = add(&mut e, &a);
    e.state.journal = Some(Journal {
        target: id.clone(),
        expected: None,
        fingerprint: a.fingerprint(),
    });
    platform::private_dir(&e.dir()).unwrap();
    let file = e.dir().join("auth.json");
    platform::write_json(&file, &login("other", "t").map()).unwrap();
    assert!(e.observe(true).is_err());
    assert!(e.state.journal.is_some());
    platform::write_json(&file, &a.map()).unwrap();
    e.observe(true).unwrap();
    assert!(e.state.journal.is_none());
    assert_eq!(e.state.active.as_ref(), Some(&id));
}
#[test]
fn a_new_login_is_confirmed_before_it_enters_the_vault() {
    let t = Fixture::new();
    let mut r = t.runtime();
    r.engine.as_mut().unwrap().review = Some(("n".into(), now() + 300, login("pending", "team")));
    let preview = r.snapshot(&cloud::Runtime::open(&t.0).unwrap()).to_string();
    assert!(!preview.contains("synthetic-only") && !preview.contains("private-"));
    let e = r.engine.as_mut().unwrap();
    assert!(act(e, ask("accept", "old")).is_err());
    assert!(act(e, ask("accept", "n")).is_ok());
    assert!(act(e, ask("accept", "n")).is_err());
    assert_eq!(e.state.rows.len(), 1);
    assert!(!e.dir().join("auth.json").exists());
}
#[test]
fn device_prompt_is_short_lived_and_never_forwards_the_private_query() {
    assert_eq!(
        local::device_hint(b"open https://accounts.x.ai/device?token=private code ABCD-9876")
            .as_deref(),
        Some("ABCD-9876  https://accounts.x.ai/device")
    );
    assert_eq!(
        local::device_hint(b"open https://other.invalid/device ABCD-9876").as_deref(),
        Some("ABCD-9876")
    );
    assert!(local::device_hint(b"not-a-user-code").is_none());
}
#[test]
fn a_failed_reading_is_asked_again_soon_a_refused_one_later() {
    let t = Fixture::new();
    let mut e = t.engine();
    let id = add(&mut e, &login("one", "studio"));
    let row = e.state.row_mut(&id).unwrap();
    let quota = Quota::from(&billing(40.), now()).unwrap();
    row.record(Ok(quota)).unwrap();
    for (wait, error) in [
        (30, "断网"),
        (60, "断网"),
        (120, "断网"),
        (240, "断网"),
        (300, "断网"),
        (300, "断网"),
    ] {
        let _ = row.record(Err(error));
        assert!(!row.due(row.checked + wait - 1) && row.due(row.checked + wait));
    }
    // What was read before stays on the card.
    assert_eq!(row.quota.as_ref().unwrap().remaining, 60.);
    let _ = row.record(Err(local::REFUSED));
    assert!(!row.due(row.checked + 599) && row.due(row.checked + 600));
}

#[test]
fn accounts_of_the_cloud_are_read_in_the_background_with_this_macs_own() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let mut c = Cloud::new(&t, &e.platform);
    let native = login("native", "studio");
    let profile = json!({"userId":"native","teamId":"studio"});
    upstream(native.entry["key"].as_str().unwrap(), profile, billing(10.));
    let own = sign_in(e, &native);
    let (a, b) = (c.hold("a", 97.), c.hold("b", 25.));
    c.read();
    c.give(e);
    for _ in 0..3 {
        poll(e);
    }
    let left = |e: &Engine, id: &str| e.state.row(id).unwrap().quota.as_ref().map(|q| q.remaining);
    assert_eq!(
        [left(e, &own), left(e, &a), left(e, &b)],
        [Some(90.), Some(3.), Some(75.)]
    );
    assert_eq!(e.state.row(&a).unwrap().label, "a@example.invalid");
    assert_eq!(e.state.active.as_ref(), Some(&own));
    // Reading quota takes no lease of its own.
    assert_eq!(c.center.borrow().calls, ["accounts", "lease", "lease"]);
    let view = r.snapshot(&c.runtime);
    let row = view["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == a.as_str())
        .unwrap();
    assert_eq!(row["cloud"]["state"], "ready");
    assert_eq!(
        row["cloud"]["used_by"],
        json!([{"label":"Mac","at":5,"this":true}])
    );
    let saved = fs::read_to_string(t.0.join("grok/state.json")).unwrap();
    let config = serde_json::to_string(&c.runtime.config).unwrap();
    for text in [&saved, &view.to_string(), &config] {
        assert!(!text.contains("private-"));
    }
}
#[test]
fn an_account_the_cloud_cannot_renew_stays_and_says_so() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let mut c = Cloud::new(&t, &e.platform);
    let id = c.hold("a", 40.);
    c.read();
    c.give(e);
    poll(e);
    act(e, ask("switch", &id)).unwrap();
    for (state, error, words) in [
        ("uncertain", "refresh_outcome_unknown", "自动"),
        ("reauthorization_required", "refresh_rejected", "重新登录"),
    ] {
        c.center.borrow_mut().accounts[0]["state"] = json!(state);
        c.center.borrow_mut().accounts[0]["error"] = json!(error);
        c.read();
        let e = r.engine.as_mut().unwrap();
        c.give(e);
        poll(e);
        assert!(e.state.bound(&id));
        let row = r.snapshot(&c.runtime)["accounts"][0].clone();
        assert_eq!(row["cloud"]["state"], state);
        assert!(row["cloud"]["error"].as_str().unwrap().contains(words));
        assert_eq!(row["quota"]["remaining"], 60.);
        assert_eq!(r.pi_directory(&c.runtime)["accounts"][0]["state"], "reauth");
    }
}
#[test]
fn rows_follow_the_directory_and_the_separate_directory_lets_go() {
    let t = Fixture::new();
    let mut e = t.engine();
    let mut c = Cloud::new(&t, &e.platform);
    let id = c.hold("a", 40.);
    c.read();
    c.give(&mut e);
    poll(&mut e);
    act(&mut e, ask("switch", &id)).unwrap();
    let config = e.separate_dir().join("config.toml");
    assert!(
        fs::read_to_string(&config)
            .unwrap()
            .contains("auth_provider_command")
    );
    assert!(e.root.join("grok-provider").exists());
    // A directory read from before the row came says nothing about it.
    c.center.borrow_mut().accounts.clear();
    c.read();
    c.runtime.config.checked_at = Some(now() - 60);
    c.give(&mut e);
    poll(&mut e);
    assert!(e.state.bound(&id));
    c.runtime.config.checked_at = Some(now() + 60);
    c.give(&mut e);
    poll(&mut e);
    assert!(e.state.rows.is_empty() && e.state.binding.is_none());
    assert!(
        !fs::read_to_string(&config)
            .unwrap()
            .contains("auth_provider_command")
    );
}
#[test]
fn a_refused_access_is_reported_and_the_renewed_one_asked_with_at_once() {
    let t = Fixture::new();
    let mut e = t.engine();
    let mut c = Cloud::new(&t, &e.platform);
    let id = c.hold("a", 40.);
    let access = c.center.borrow().accounts[0]["access"]
        .as_str()
        .unwrap()
        .to_string();
    upstream(&access, json!("refused"), json!("refused"));
    c.read();
    c.give(&mut e);
    poll(&mut e);
    assert_eq!(
        std::mem::take(&mut e.found.refused),
        std::slice::from_ref(&id)
    );
    poll(&mut e);
    assert!(e.found.refused.is_empty());
    let renewed = token("a", now() + 9000);
    upstream(
        &renewed,
        json!({"userId":"a","teamId":"studio"}),
        billing(50.),
    );
    {
        let mut center = c.center.borrow_mut();
        center.accounts[0]["version"] = json!(2);
        center.accounts[0]["access"] = json!(renewed);
    }
    c.read();
    c.give(&mut e);
    poll(&mut e);
    let row = e.state.row(&id).unwrap();
    assert_eq!((row.error.as_deref(), row.version), (None, 2));
    assert_eq!(row.quota.as_ref().unwrap().remaining, 50.);
}
#[test]
fn an_access_of_someone_else_is_never_read_or_lent() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let mut c = Cloud::new(&t, &e.platform);
    let id = c.hold("a", 40.);
    let access = c.center.borrow().accounts[0]["access"]
        .as_str()
        .unwrap()
        .to_string();
    upstream(
        &access,
        json!({"userId":"b","teamId":"studio"}),
        billing(40.),
    );
    c.read();
    c.give(e);
    poll(e);
    assert!(e.state.row(&id).unwrap().quota.is_none());
    // The directory and a lease must name the same owner.
    let mut config = c.runtime.config.clone();
    config.accounts[0]["owner"] = json!("f".repeat(64));
    assert!(cloud::fetch_lease(&mut config, &c.platform, &id, None).is_err());
}

#[test]
fn a_move_up_survives_a_lost_reply_and_the_account_comes_back_whole() {
    let t = Fixture::new();
    let mut e = t.engine();
    let mut c = Cloud::new(&t, &e.platform);
    let l = login("a", "studio");
    let id = sign_in(&mut e, &l);
    let (dir, file) = (e.dir(), e.dir().join("auth.json"));
    c.read();
    c.give(&mut e);
    fs::write(dir.join("leader.sock"), b"active").unwrap();
    assert!(act(&mut e, ask("to-cloud", &id)).is_err());
    assert!(e.state.transfer.is_none());
    fs::remove_file(dir.join("leader.sock")).unwrap();
    c.center.borrow_mut().lose = Some("import.commit");
    assert!(act(&mut e, ask("to-cloud", &id)).is_err());
    // The cloud renews it from here on: this Mac's CLI no longer can.
    assert_eq!(fs::read(&file).unwrap(), b"{}\n");
    let mut e = t.engine();
    c.give(&mut e);
    assert!(e.state.transfer.is_some());
    assert!(act(&mut e, ask("switch", &id)).is_err());
    act(&mut e, ask("resume-transfer", "")).unwrap();
    assert_eq!(
        c.center
            .borrow()
            .calls
            .iter()
            .filter(|a| *a == "import")
            .count(),
        1
    );
    assert!(e.state.active.is_none() && e.state.rows.len() == 1);
    let moved = e.state.rows[0].clone();
    assert_eq!(
        (moved.id.as_str(), moved.owner()),
        ("moved", identity("a").owner())
    );
    // The directory read next lists it: still one row, and the same one.
    c.read();
    c.give(&mut e);
    poll(&mut e);
    assert_eq!(e.state.rows.len(), 1);
    c.center.borrow_mut().lose = Some("export.commit");
    assert!(act(&mut e, ask("from-cloud", "moved")).is_err());
    // The cloud no longer lists it, and its login is only in the copy kept for this move.
    let mut e = t.engine();
    c.runtime.config.checked_at = Some(now() + 60);
    c.runtime.config.accounts.clear();
    c.give(&mut e);
    poll(&mut e);
    assert_eq!(e.state.rows.len(), 1);
    assert!(t.runtime().settled().is_err());
    assert!(act(&mut e, ask("abort-transfer", "")).is_err());
    act(&mut e, ask("resume-transfer", "")).unwrap();
    assert!(e.state.transfer.is_none() && e.state.rows.len() == 1);
    let back = e.state.rows[0].clone();
    assert_eq!(e.state.active.as_ref(), Some(&back.id));
    assert_eq!(local::read(&dir).unwrap().unwrap().map(), l.map());
    assert_eq!(e.vault(&back).unwrap().map(), l.map());
}
#[test]
fn a_move_given_up_leaves_the_login_where_it_was() {
    let t = Fixture::new();
    let mut e = t.engine();
    let c = Cloud::new(&t, &e.platform);
    let l = login("a", "studio");
    let id = sign_in(&mut e, &l);
    c.give(&mut e);
    c.center.borrow_mut().lose = Some("import");
    assert!(act(&mut e, ask("to-cloud", &id)).is_err());
    assert_eq!(
        e.state.transfer.as_ref().unwrap().view(false)["error"],
        "测试答复丢失"
    );
    act(&mut e, ask("abort-transfer", "")).unwrap();
    assert!(c.center.borrow().accounts.is_empty());
    assert_eq!(e.state.active.as_ref(), Some(&id));
    assert_eq!(local::read(&e.dir()).unwrap().unwrap().map(), l.map());
}
#[test]
fn signing_in_again_replaces_the_login_the_cloud_lost() {
    let t = Fixture::new();
    let mut e = t.engine();
    let mut c = Cloud::new(&t, &e.platform);
    let id = c.hold("a", 40.);
    c.center.borrow_mut().accounts[0]["state"] = json!("reauthorization_required");
    c.read();
    c.give(&mut e);
    poll(&mut e);
    act(&mut e, ask("switch", &id)).unwrap_err();
    e.renew_cloud(&id, &login("a", "studio"), identity("a"))
        .unwrap();
    assert_eq!(e.state.rows.len(), 1);
    assert_eq!(e.state.rows[0].id, id);
    assert_eq!(c.center.borrow().accounts[0]["state"], "ready");
    // Taking it back works from here now, as this Mac has what that needs.
    act(&mut e, ask("from-cloud", &id)).unwrap();
    assert!(!e.state.rows[0].cloud());
    assert!(!e.dir().join("auth.json").exists());
}
#[test]
fn an_account_signed_in_again_on_another_mac_stays_in_use_here() {
    let t = Fixture::new();
    let mut e = t.engine();
    let mut c = Cloud::new(&t, &e.platform);
    let id = c.hold("a", 40.);
    c.read();
    c.give(&mut e);
    poll(&mut e);
    act(&mut e, ask("switch", &id)).unwrap();
    c.center.borrow_mut().accounts[0]["state"] = json!("awaiting_handoff");
    c.read();
    c.runtime.config.checked_at = Some(now() + 60);
    c.give(&mut e);
    poll(&mut e);
    assert!(e.state.bound(&id));
}
#[test]
fn stopping_also_drops_what_waits_for_a_background_look() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let c = Cloud::new(&t, &r.engine.as_ref().unwrap().platform);
    let engine = r.engine.clone().unwrap();
    let (done, wait) = std::sync::mpsc::channel::<()>();
    r.background = true;
    r.job = Some(std::thread::spawn(move || {
        let _ = wait.recv();
        (engine, Ok(""), true)
    }));
    r.command(ask("inspect", ""), &c.runtime).unwrap();
    assert!(r.busy());
    r.command(ask("stop", ""), &c.runtime).unwrap();
    assert!(!r.busy());
    done.send(()).unwrap();
    while r.job.is_some() {
        r.tick(&c.runtime);
    }
    assert!(r.engine.unwrap().state.records.is_empty());
}
#[test]
fn the_separate_directory_changes_account_only_with_its_windows_closed() {
    let t = Fixture::new();
    let mut e = t.engine();
    let mut c = Cloud::new(&t, &e.platform);
    let (a, b) = (c.hold("a", 40.), c.hold("b", 40.));
    c.read();
    c.give(&mut e);
    poll(&mut e);
    act(&mut e, ask("switch", &a)).unwrap();
    let dir = e.separate_dir();
    let mut cached = login("a", "studio");
    cached.entry["auth_mode"] = json!("external");
    cached.entry["refresh_token"] = Value::Null;
    let stamp = json!({"id":a,"owner":identity("a").owner(),"fingerprint":cached.fingerprint(),"expires":now() + 600});
    platform::write_json(&e.root.join("grok-lease.json"), &stamp).unwrap();
    platform::write_json(&dir.join("auth.json"), &cached.map()).unwrap();
    let mut switch = ask("switch", &b);
    switch.expected = Some(a.clone());
    fs::write(dir.join("leader.sock"), b"open").unwrap();
    assert!(e.use_cloud(&b).is_err());
    fs::remove_file(dir.join("leader.sock")).unwrap();
    act(&mut e, switch).unwrap();
    assert!(e.state.bound(&b));
    assert!(local::read(&dir).unwrap().is_none());
    // A login someone made there since is not ours to remove.
    let other = login("different", "studio");
    platform::write_json(&dir.join("auth.json"), &other.map()).unwrap();
    act(&mut e, ask("unbind", &b)).unwrap();
    assert_eq!(local::read(&dir).unwrap().unwrap().map(), other.map());
    assert!(act(&mut e, ask("switch", &a)).is_err());
    // The helper is a copy of the service and follows it.
    e.state.binding = Some(Binding {
        id: a,
        owner: String::new(),
        version: 1,
        endpoint: String::new(),
    });
    fs::write(e.root.join("grok-provider"), "an older build").unwrap();
    e.refresh_helper().unwrap();
    let size = |path: &Path| fs::metadata(path).unwrap().len();
    assert_eq!(
        size(&e.root.join("grok-provider")),
        size(&std::env::current_exe().unwrap())
    );
}
#[test]
fn pi_sees_only_the_access_of_the_account_it_names() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let mut c = Cloud::new(&t, &e.platform);
    let l = login("a", "studio");
    sign_in(e, &l);
    c.hold("b", 40.);
    c.read();
    c.give(e);
    poll(e);
    let file = e.dir().join("auth.json");
    let view = r.pi_directory(&c.runtime);
    assert!(!view.to_string().contains("fixture"));
    let (own, hosted) = (
        format!("grok-{}", identity("a").owner()),
        format!("grok-{}", identity("b").owner()),
    );
    let names: Vec<_> = view["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["id"].clone(), a["current"].clone()))
        .collect();
    assert_eq!(
        names,
        [(json!(hosted), json!(false)), (json!(own), json!(true))]
    );
    assert!(r.pi_access("other", &c.runtime).is_err());
    let reply = r.pi_access(&own, &c.runtime).unwrap();
    assert_eq!(reply["access_token"], l.entry["key"]);
    assert!(!reply.to_string().contains("synthetic-only"));
    let reply = r.pi_access(&hosted, &c.runtime).unwrap();
    assert_eq!(
        reply["access_token"],
        c.center.borrow().accounts[0]["access"]
    );
    platform::write_json(&file, &json!({})).unwrap();
    assert!(r.pi_access(&own, &c.runtime).is_err());
    r.fault = true;
    assert_eq!(r.pi_directory(&c.runtime)["recovery_needed"], true);
    assert!(r.pi_access(&hosted, &c.runtime).is_err());
}
#[test]
fn pi_uses_this_macs_login_while_the_clouds_is_refused() {
    let t = Fixture::new();
    let mut r = t.runtime();
    let e = r.engine.as_mut().unwrap();
    let mut c = Cloud::new(&t, &e.platform);
    c.hold("a", 40.);
    c.read();
    c.give(e);
    poll(e);
    let l = login("a", "studio");
    sign_in(e, &l);
    let id = format!("grok-{}", identity("a").owner());
    let hosted = c.center.borrow().accounts[0]["access"].clone();
    assert_eq!(
        r.pi_access(&id, &c.runtime).unwrap()["access_token"],
        hosted
    );
    c.runtime.config.accounts[0]["state"] = json!("reauthorization_required");
    assert_eq!(
        r.pi_directory(&c.runtime)["accounts"][0]["state"],
        "healthy"
    );
    assert_eq!(
        r.pi_access(&id, &c.runtime).unwrap()["access_token"],
        l.entry["key"]
    );
}
#[test]
fn state_of_the_former_groups_moves_over_once() {
    let t = Fixture::new();
    let owner = identity("a").owner();
    let edit = json!({"old":null,"written":true,"new_section":false,"new_file":false});
    let group = |edit: Value| json!({"active":null,"edit":edit,"pending":null,"journal":null,"automatic":false,"smart":true,"hold":0});
    let former = json!({"version":1,"rows":[],"groups":[group(edit), group(Value::Null)],"selected":1,"limit":3,
        "records":[{"time":5,"group":1,"message":"旧记录","ok":false}],
        "remote":{"enabled":true,"endpoint":"https://owned.example.invalid","custody":true,"checked":5,"deck":[],"allowed":[],"joined":[],"transfer":null,
            "rows":[{"id":"stuck","label":"A*** · Studio","owner":owner,"state":"uncertain","creator":true,"granted":true,"requested":false,"automatic":true,"version":43,"expires":9,"last_used":8,"devices":[]}],
            "selection":{"id":"stuck","owner":owner,"external":false,"version":2,"endpoint":"https://owned.example.invalid"}}});
    platform::private_dir(&t.0.join("grok")).unwrap();
    platform::write_json(&t.0.join("grok/state.json"), &former).unwrap();
    let r = t.runtime();
    assert!(!r.fault);
    let s = &r.engine.as_ref().unwrap().state;
    let row = &s.rows[0];
    assert_eq!((row.label.as_str(), row.team.as_str()), ("A***", "Studio"));
    assert!(
        matches!(&row.origin, Origin::Cloud { cloud_owner, here: true, .. } if *cloud_owner == owner)
    );
    assert!(s.bound("stuck") && s.edit.is_some() && s.records.len() == 1);
    // Written at once: the sign-in helper reads it from a process of its own.
    let saved = platform::read_json(&t.0.join("grok/state.json"))
        .unwrap()
        .unwrap();
    assert_eq!(saved["version"], 2);
    assert_eq!(t.engine().state.rows.len(), 1);
}
