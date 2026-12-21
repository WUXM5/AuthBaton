use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(platform::random_id().unwrap());
        platform::private_dir(&path).unwrap();
        Self(path)
    }
    fn engine(&self) -> Engine {
        let helper = self.0.join("helper");
        fs::write(&helper, platform::FAKE_STORE).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let platform = Platform {
            helper,
            fixture_keychain: true,
            recovery_wait: None,
        };
        Runtime::start(&self.0, &self.0, platform).engine.unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn login(who: &str, team: &str) -> Login {
    local::parse(&json!({"https://auth.x.ai::demo":{"auth_mode":"oidc","key":format!("private-{who}"),"user_id":who,"team_id":team,"refresh_token":"synthetic-only"}})).unwrap().unwrap()
}
fn quota(remaining: f64) -> Quota {
    Quota {
        checked: 4000,
        start: 1,
        end: 60000,
        period: "周".into(),
        remaining,
        cap: None,
        prepaid: None,
        used: None,
        included: true,
        pool: Some("pool".into()),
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
    assert!(Quota::from(&v, t + 604800).is_err());
    v["config"]["creditUsagePercent"] = Value::Null;
    assert!(Quota::from(&v, t).is_err());
}
#[test]
fn switching_in_an_isolated_slot_never_rewrites_backup_on_quota_read() {
    let t = Fixture::new();
    let mut e = t.engine();
    let a = login("one", "studio");
    let b = login("two", "studio");
    let first = e.remember(&a, a.identity().unwrap()).unwrap();
    let second = e.remember(&b, b.identity().unwrap()).unwrap();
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
    e.apply(&second, false).unwrap();
    e.apply(&first, false).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let snapshot = e
        .snapshot(false, None, None, &Default::default())
        .to_string();
    let state = fs::read_to_string(e.root.join("state.json")).unwrap();
    for s in [&state, &snapshot] {
        assert!(!s.contains("private-"));
        assert!(!s.contains("synthetic-only"))
    }
}
#[test]
fn another_team_requires_separate_context_even_for_manual_switch() {
    let t = Fixture::new();
    let mut e = t.engine();
    let a = login("one", "a");
    let b = login("one", "b");
    let first = e.remember(&a, a.identity().unwrap()).unwrap();
    let second = e.remember(&b, b.identity().unwrap()).unwrap();
    assert_ne!(first, second);
    e.apply(&first, false).unwrap();
    assert!(e.apply(&second, true).is_err());
    assert_eq!(e.state.group().active.as_deref(), Some(first.as_str()));
}
#[test]
fn no_auto_decision_for_stale_unpriced_or_shared_pools() {
    let t = Fixture::new();
    let mut e = t.engine();
    for id in ["one", "two"] {
        let a = login(id, "studio");
        e.remember(&a, a.identity().unwrap()).unwrap();
    }
    let s = &mut e.state;
    s.group_mut().active = Some(s.rows[0].id.clone());
    s.rows[0].update(quota(3.));
    s.rows[1].update(quota(50.));
    assert!(s.candidate(4000).is_none());
    assert!(s.next_at_limit(4000).is_none());
    s.rows[1].quota.as_mut().unwrap().pool = Some("different".into());
    s.rows[0].quota.as_mut().unwrap().remaining = 99.;
    assert_eq!(s.next_at_limit(4000).unwrap().id, s.rows[1].id);
    assert!(s.candidate(4000).is_none());
    s.rows[0].quota.as_mut().unwrap().remaining = 3.;
    assert_eq!(
        s.candidate(4000).unwrap().id,
        s.next_at_limit(4000).unwrap().id
    );
    assert!(s.candidate(4301).is_none());
    assert!(s.next_at_limit(4301).is_none());
    s.rows[1].expires = Some(4119);
    assert!(s.next_at_limit(4000).is_none());
    s.rows[1].expires = None;
    s.rows[1].quota.as_mut().unwrap().included = false;
    assert!(s.candidate(4000).is_none());
    assert!(s.next_at_limit(4000).is_none());
}
#[test]
fn relay_preview_tracks_smart_order_and_manual_hold_without_queuing() {
    let fixture = Fixture::new();
    let mut e = fixture.engine();
    let t = now();
    for (id, remaining) in [("one", 99.), ("two", 30.), ("three", 70.)] {
        let login = login(id, "studio");
        e.remember(&login, login.identity().unwrap()).unwrap();
        let row = e.state.rows.last_mut().unwrap();
        row.update(Quota {
            checked: t,
            start: t - 7200,
            end: t + 86_400,
            pool: Some(id.into()),
            ..quota(remaining)
        });
        if id != "one" {
            row.samples = (0..4)
                .map(|i| (t - i * 1200, remaining + i as f64))
                .rev()
                .collect();
        }
    }
    let s = &mut e.state;
    s.group_mut().active = Some(s.rows[0].id.clone());
    s.group_mut().smart = true;
    let preview = |e: &Engine| e.snapshot(false, None, None, &Default::default())["next"].clone();
    assert!(preview(&e).is_null());
    e.state.group_mut().automatic = true;
    assert_eq!(preview(&e), e.state.rows[2].id);
    e.state.group_mut().hold = t + 3600;
    assert_eq!(preview(&e), e.state.rows[1].id);
    e.state.group_mut().hold = 0;
    e.state.rows[2].samples.clear();
    assert_eq!(preview(&e), e.state.rows[1].id);
    assert!(e.state.candidate(t).is_none());
    assert!(e.state.group().pending.is_none());
}

#[test]
fn pending_switch_cancel_is_durable_and_never_replayed() {
    let t = Fixture::new();
    let mut e = t.engine();
    let l = login("one", "studio");
    let id = e.remember(&l, l.identity().unwrap()).unwrap();
    let run = |e: &mut Engine, action: &str| {
        e.run(
            Request {
                action: action.into(),
                account: Some(id.clone()),
                confirm: Some(true),
                ..Default::default()
            },
            &AtomicBool::new(false),
            &Mutex::new(None),
            &Default::default(),
        )
    };
    run(&mut e, "queue").unwrap();
    assert!(e.state.group().pending.is_some());
    run(&mut e, "cancel").unwrap();
    e.save().unwrap();
    assert!(t.engine().state.group().pending.is_none());
    assert!(!e.dir().join("auth.json").exists());
}

#[test]
fn unknown_leader_never_falls_back_to_an_unattended_write() {
    let t = Fixture::new();
    let mut e = t.engine();
    let a = login("one", "same");
    let id = e.remember(&a, a.identity().unwrap()).unwrap();
    platform::private_dir(&e.dir()).unwrap();
    fs::write(e.dir().join("leader.sock"), "not a leader").unwrap();
    assert!(e.apply(&id, false).is_err());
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
    assert!(
        local::parse(
            &json!({"https://other.invalid::demo":{"auth_mode":"oidc","key":"synthetic"}})
        )
        .is_err()
    );
}
#[test]
fn directory_never_transfers_a_credential_and_old_worker_fails_closed() {
    use crate::cloud;
    let t = Fixture::new();
    let mut e = t.engine();
    let a = login("one", "same");
    let id = e.remember(&a, a.identity().unwrap()).unwrap();
    let cfg = cloud::Config {
        paired: true,
        endpoint: "https://owned.example.invalid".into(),
        ..Default::default()
    };
    e.platform
        .vault_write(
            "cloud-device-v1",
            &json!({"token":"synthetic-device","endpoint":cfg.endpoint}),
        )
        .unwrap();
    let links = remote::Links::new(&cfg, &Default::default());
    let req = |action: &str| Request {
        action: action.into(),
        account: Some(id.clone()),
        confirm: Some(true),
        ..Default::default()
    };
    cloud::test_transport(Box::new(|_, _, _, _| Ok(json!({"accounts":[]}))));
    assert!(e.remote(&req("cloud-sync"), &links).is_err());
    cloud::test_transport(Box::new(|_, op, token, v| {
        assert_eq!(token, Some("synthetic-device"));
        assert!(!v.to_string().contains("private-"));
        match op {
            "grok.directory" => Ok(json!({"protocol":1,"custody":false,"accounts":[]})),
            "grok.publish" => {
                assert_eq!(v.as_object().unwrap().len(), 2);
                Ok(json!({}))
            }
            _ => panic!("directory must not lease"),
        }
    }));
    e.remote(&req("cloud-sync"), &links).unwrap();
    e.remote(&req("publish"), &links).unwrap();
    assert!(e.remote(&req("cloud-use"), &links).is_err());
    assert!(
        !e.snapshot(false, None, None, &links)
            .to_string()
            .contains("synthetic-device")
    );
}
#[test]
fn external_account_has_separate_view_use_and_queue_permissions() {
    use crate::external;
    let t = Fixture::new();
    let mut e = t.engine();
    let source = external::Source {
        id: "source".into(),
        state: "connected".into(),
        site_url: "https://owned.example.invalid".into(),
        directory: vec![json!({
        "provider":"xai","account_ref":"a","status":"ready","credential_version":2,"grok_use":true,
        "identity":{"user_id":"demo","team_id":"test"}})],
        ..Default::default()
    };
    let ext = external::Config {
        sources: vec![source.clone()],
        ..Default::default()
    };
    let links = remote::Links::new(&Default::default(), &ext);
    let req = |action: &str| Request {
        action: action.into(),
        account: Some(external::key("source", "a")),
        confirm: Some(true),
        ..Default::default()
    };
    assert_eq!(
        e.snapshot(false, None, None, &links)["remote"]["external"][0]["source_id"],
        "source"
    );
    assert!(e.remote(&req("external-join"), &links).is_err());
    e.remote(&req("external-allow"), &links).unwrap();
    assert_eq!(
        e.snapshot(false, None, None, &links)["remote"]["external"][0]["joined"],
        false
    );
    e.remote(&req("external-join"), &links).unwrap();
    assert_eq!(
        e.snapshot(false, None, None, &links)["remote"]["external"][0]["joined"],
        true
    );
    assert!(e.state.rows.is_empty());
    assert!(e.remote(&req("publish"), &links).is_err());
    e.platform.vault_write(&external::vault_key("source"),&json!({"site_url":source.site_url,"client_id":"client","client_secret":"private","device_key":"fixture-device"})).unwrap();
    for (version, team, key, ok) in [
        (1, "test", false, false),
        (2, "other", false, false),
        (2, "test", true, false),
        (2, "test", false, true),
    ] {
        external::test_transport(Box::new(move |op, body, _| {
            assert_eq!(op, "lease");
            assert_eq!(body["consumer"], "grokbuild");
            let mut v = json!({"provider":"xai","consumer":"grokbuild","account_ref":"a","credential_version":version,
                "user_id":"demo","team_id":team,"access_token":"fixture-access","expires_at":now()+3600});
            if key {
                v["refresh_token"] = json!("forbidden");
            }
            Ok(v)
        }));
        assert_eq!(
            external::grok_access(&e.platform, &source, &source.directory[0], None).is_ok(),
            ok
        )
    }
}
#[test]
fn uncertain_switch_is_reconciled_only_from_actual_storage() {
    let t = Fixture::new();
    let mut e = t.engine();
    let a = login("a", "t");
    let id = e.remember(&a, a.identity().unwrap()).unwrap();
    e.state.group_mut().journal = Some(Journal {
        target: id.clone(),
        expected: None,
        fingerprint: a.fingerprint(),
    });
    platform::private_dir(&e.dir()).unwrap();
    let file = e.dir().join("auth.json");
    platform::write_json(&file, &login("other", "t").map()).unwrap();
    assert!(e.observe(true).is_err());
    assert!(e.state.group().journal.is_some());
    platform::write_json(&file, &a.map()).unwrap();
    e.observe(true).unwrap();
    assert!(e.state.group().journal.is_none());
    assert_eq!(e.state.group().active.as_ref(), Some(&id));
}

#[test]
fn imported_login_needs_a_matching_review_before_it_can_enter_the_vault() {
    let t = Fixture::new();
    let mut e = t.engine();
    let l = login("pending", "team");
    e.review = Some(("n".into(), now() + 300, l));
    let preview = e
        .snapshot(false, None, None, &Default::default())
        .to_string();
    assert!(!preview.contains("synthetic-only") && !preview.contains("private-"));
    let mut accept = |nonce: &str| {
        e.run(
            Request {
                action: "accept".into(),
                account: Some(nonce.into()),
                confirm: Some(true),
                ..Default::default()
            },
            &AtomicBool::new(false),
            &Mutex::new(None),
            &Default::default(),
        )
    };
    assert!(accept("old").is_err());
    assert!(accept("n").is_ok());
    assert!(accept("n").is_err());
    assert_eq!(e.state.rows.len(), 1);
    assert!(!e.dir().join("auth.json").exists());
}
#[test]
fn handoff_handles_lost_commit_reply_without_releasing_a_second_renewal() {
    use crate::cloud;
    let t = Fixture::new();
    let mut e = t.engine();
    let mut l = login("a", "t");
    l.entry["expires_at"] = json!("2030-01-02T00:00:00Z");
    let identity = l.identity().unwrap();
    let owner = identity.owner();
    let row = e.remember(&l, identity).unwrap();
    let dir = e.dir();
    platform::private_dir(&dir).unwrap();
    let file = dir.join("auth.json");
    platform::write_json(&file, &l.map()).unwrap();
    e.state.group_mut().active = Some(row);
    e.save().unwrap();
    let native = file.clone();
    let cfg = cloud::Config {
        paired: true,
        endpoint: "https://owned.example.invalid".into(),
        ..Default::default()
    };
    e.platform
        .vault_write(
            "cloud-device-v1",
            &json!({"token":"fixture","endpoint":cfg.endpoint}),
        )
        .unwrap();
    let links = remote::Links::new(&cfg, &Default::default());
    let req = |action: &str| Request {
        action: action.into(),
        account: Some("owned".into()),
        confirm: Some(true),
        ..Default::default()
    };
    let mut phase = "directory";
    let mut grant = Value::Null;
    let mut last = Value::Null;
    cloud::test_transport(Box::new(move |_, op, _, v| match op {
        "grok.directory" => Ok(
            json!({"protocol":1,"custody":true,"accounts":[{"id":"owned","label":"A","owner":owner,"state":phase,"creator":true,"granted":true,"requested":false,"automatic":true,"version":1}]}),
        ),
        "grok.status" => Ok(json!({"owner":owner,"state":phase,"last":last})),
        "grok.import" => {
            assert!(grant.is_null());
            grant = v["grant"].clone();
            phase = "importing";
            Ok(json!({}))
        }
        "grok.import.commit" => {
            assert_eq!(fs::read(&native).unwrap(), b"{}\n");
            phase = "ready";
            last = json!({"id":v["operation"],"result":op});
            Err("测试答复丢失")
        }
        "grok.export.begin" => {
            phase = "exporting";
            Ok(json!({"grant":grant}))
        }
        "grok.export.commit" => {
            phase = "directory";
            last = json!({"id":v["operation"],"result":op});
            Err("测试答复丢失")
        }
        _ => panic!("unexpected operation"),
    }));
    e.remote(&req("cloud-sync"), &links).unwrap();
    assert!(e.remote(&req("to-cloud"), &links).is_err());
    assert!(e.state.remote.transfer.is_none());
    let mut transfer = req("to-cloud");
    transfer.enabled = Some(true);
    fs::write(dir.join("leader.sock"), b"active").unwrap();
    assert!(e.remote(&transfer, &links).is_err());
    assert!(e.state.remote.transfer.is_none());
    assert_eq!(
        local::read(&dir).unwrap().unwrap().fingerprint(),
        l.fingerprint()
    );
    fs::remove_file(dir.join("leader.sock")).unwrap();
    assert!(e.remote(&transfer, &links).is_err());
    let mut e = t.engine();
    assert!(e.state.remote.transfer.is_some());
    assert!(e.remote(&req("abort-transfer"), &links).is_err());
    e.remote(&req("resume-transfer"), &links).unwrap();
    assert!(e.state.rows.is_empty());
    assert!(e.state.group().active.is_none());
    assert!(local::read(&dir).unwrap().is_none());
    // A fresh CLI caches a short bearer. Rebinding the same independent
    // group must work, without deleting a later native login.
    e.remote(&req("cloud-use"), &links).unwrap();
    assert_eq!(e.state.selected, 1);
    let isolated = e.dir();
    let mut cached = login("a", "t");
    cached.entry["auth_mode"] = json!("external");
    cached.entry["refresh_token"] = Value::Null;
    let stamp = json!({"id":"owned","owner":l.identity().unwrap().owner(),"fingerprint":cached.fingerprint()});
    platform::write_json(&e.root.join("grok-lease.json"), &stamp).unwrap();
    platform::write_json(&isolated.join("auth.json"), &cached.map()).unwrap();
    e.remote(&req("unbind"), &links).unwrap();
    assert!(local::read(&isolated).unwrap().is_none());
    e.remote(&req("cloud-use"), &links).unwrap();
    let other = login("different", "t");
    platform::write_json(&isolated.join("auth.json"), &other.map()).unwrap();
    e.remote(&req("unbind"), &links).unwrap();
    assert_eq!(
        local::read(&isolated).unwrap().unwrap().fingerprint(),
        other.fingerprint()
    );
    e.state.selected = 0;
    assert!(e.remote(&req("from-cloud"), &links).is_err());
    let mut e = t.engine();
    assert!(e.state.remote.transfer.is_some());
    e.remote(&req("resume-transfer"), &links).unwrap();
    assert_eq!(e.state.rows.len(), 1);
    assert_eq!(
        e.state.group().active.as_deref(),
        Some(e.state.rows[0].id.as_str())
    );
    assert_eq!(
        local::read(&dir).unwrap().unwrap().fingerprint(),
        l.fingerprint()
    );
    assert_eq!(
        e.vault(&e.state.rows[0]).unwrap().fingerprint(),
        l.fingerprint()
    );
    assert!(e.state.remote.transfer.is_none());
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
fn pi_sees_only_the_scoped_access_of_the_requested_owner() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let t = Fixture::new();
    let mut r = Runtime {
        engine: Some(t.engine()),
        ..Default::default()
    };
    let e = r.engine.as_mut().unwrap();
    let mut login = login("a", "t");
    let until = now() + 3600;
    let claims = json!({"iss":local::ISSUER,"scope":"grok-cli:access api:access","exp":until});
    login.entry["key"] = json!(format!(
        "fixture.{}.fixture",
        URL_SAFE_NO_PAD.encode(claims.to_string())
    ));
    login.entry["expires_at"] = json!(
        chrono::DateTime::from_timestamp(until as i64, 0)
            .unwrap()
            .to_rfc3339()
    );
    let row = e.remember(&login, login.identity().unwrap()).unwrap();
    let dir = e.dir();
    platform::private_dir(&dir).unwrap();
    platform::write_json(&dir.join("auth.json"), &login.map()).unwrap();
    e.state.group_mut().active = Some(row);
    let cfg = Default::default();
    let view = r.pi_directory(&cfg);
    assert!(!view.to_string().contains("fixture."));
    let id = view["accounts"][0]["id"].as_str().unwrap();
    assert_eq!(view["accounts"][0]["current"], true);
    assert!(r.pi_access("other", &cfg).is_err());
    let reply = r.pi_access(id, &cfg).unwrap();
    assert_eq!(reply["access_token"], login.entry["key"]);
    assert_eq!(reply["expires_at"], until);
    assert!(!reply.to_string().contains("synthetic-only"));
    assert!(!r.snapshot().to_string().contains("fixture."));
    platform::write_json(&dir.join("auth.json"), &json!({})).unwrap();
    assert!(r.pi_access(id, &cfg).is_err());
    r.fault = true;
    assert_eq!(r.pi_directory(&cfg)["recovery_needed"], true);
    assert!(r.pi_access(id, &cfg).is_err());
}
