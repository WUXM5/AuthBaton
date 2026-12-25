use super::*;
use crate::automation::{Config, Enabled, LatchKind, Order, Phase, Rule};
use crate::codex_api::{Access, Request, Response, Transport};

#[path = "codex_credit_tests.rs"]
mod codex_credit_tests;

fn response(request: &Request, used: u64) -> Response {
    Response {
        status: 200,
        retry_after: None,
        body: match request {
            Request::Usage => {
                json!({"rate_limit":{"primary_window":{"used_percent":used,"reset_at":now()+3600,"limit_window_seconds":18000}},"code_review_rate_limit":{"primary_window":{"used_percent":100,"reset_at":now()+3600}}})
            }
            Request::ResetCredits => {
                json!({"available_count":2,"credits":[{"id":"credit","reset_type":"codex_rate_limits","status":"available","expires_at":"2099-01-01T00:00:00Z"}]})
            }
            Request::Consume { .. } => panic!("quota polling must never POST"),
        },
    }
}
fn low(_: &Access, r: &Request) -> Result<Response> {
    Ok(response(r, 99))
}
fn high(_: &Access, r: &Request) -> Result<Response> {
    Ok(response(r, 10))
}
fn quota(manager: &mut Accounts, id: &str, transport: Transport, time: u64) {
    manager.quota.transport = Some(transport);
    manager
        .quota
        .start(id, Ok(Access::synthetic(now() + 3600)), None, time);
    manager.quota.stop(time);
}
fn setup(f: &Fixture) -> Accounts {
    let (mut m, _, _) = super::desktop_boundary_tests::setup(f);
    let helper = super::desktop_boundary_tests::FAKE_DESKTOP.replace(
        "if request['operation'] == 'preflight'",
        &format!("{AUTO_HELPER}\nif request['operation'] == 'preflight'"),
    );
    fs::write(m.desktop.helper.as_ref().unwrap(), helper).unwrap();
    m.desktop.observed(&json!({"instance":"synthetic-instance","owner":"codex:a:workspace-a","hash":"synthetic","mode":"chatgptAuthTokens","boundOwner":"codex:a:workspace-a"})).unwrap();
    quota(&mut m, "a", low, now());
    quota(&mut m, "b", high, now());
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![
                rule("a", Order::SwitchOnly, 2),
                rule("b", Order::SwitchOnly, 2),
            ],
        },
        true,
    )
    .unwrap();
    m
}
fn settle(m: &mut Accounts) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "automation did not settle"
        );
        if m.desktop.job.as_ref().is_some_and(|j| j.is_finished()) {
            m.desktop_tick();
        }
        m.automation_tick();
        // Stopped for the person, or a switch waiting for the desktop poll to confirm the target.
        if m.automation.job.is_none()
            && m.desktop.job.is_none()
            && m.db.automation.run.as_ref().is_none_or(|r| {
                r.phase == Phase::Attention
                    || (r.phase == Phase::Switching && m.automation.switch_until.is_some())
            })
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
const AUTO_HELPER: &str = r#"
if request['operation'].startswith('auto_'):
    op = request['operation']
    db = json.loads((root / 'accounts.sqlite3').read_text())
    run = db['automation']['run']
    statefile = root / 'auto-tasks.json'
    tasks = json.loads(statefile.read_text()) if statefile.exists() else []
    owner = 'codex:a:workspace-a'
    if op == 'auto_prepare':
        if run is None:
            assert params['owner']==params['targetOwner'] and db['automation']['retired_batch']==params['batchId']
        else:
            assert run['id'] == params['batchId'] and run['phase'] == 'preparing'
        tasks = [{'thread_id':i, 'turn_id':'turn-'+i, 'resume_key':'resume-'+i, 'state':'planned', 'resumed_turn_id':None} for i in ['one','two']]
        if (root/'no-tasks').exists(): tasks = []
        if (root/'new-turn').exists(): tasks[0]['turn_id'] = 'new-turn'
    elif op == 'auto_pause':
        assert run['phase'] == 'pausing'
        current = next(t for t in tasks if t['thread_id']==params['threadId'])
        assert next(t for t in run['tasks'] if t['thread_id']==params['threadId'])['state']=='interrupt_sent'
        if current['thread_id']=='two' and (root/'fail-second-stop').exists():
            print(json.dumps({'ok':False,'code':'pause_unconfirmed'}));sys.exit(0)
        current['state']='paused'
    elif op == 'auto_resume':
        assert run['phase'] == 'resuming' and db['switch'] is None
        assert json.loads((root / 'home/.codex/auth.json').read_text())['tokens']['account_id']=='workspace-b'
        current = next(t for t in tasks if t['thread_id']==params['threadId'])
        assert next(t for t in run['tasks'] if t['thread_id']==params['threadId'])['state']=='resume_sent'
        current['state']='resumed';current['resumed_turn_id']='new-'+params['threadId'];owner='codex:b:workspace-b'
    elif op == 'auto_cancel':
        if (root/'fail-cancel').exists():
            print(json.dumps({'ok':False,'code':'shared_server_missing'}));sys.exit(0)
        print(json.dumps({'ok':True,'instance':'synthetic-instance','cancelled':True}));sys.exit(0)
    statefile.write_text(json.dumps(tasks))
    if (root/('fail-'+op)).exists():
        code = (root/('fail-'+op)).read_text()
        if code != 'tasks_waiting': code = 'resume_unconfirmed' if op=='auto_resume' else 'task_probe_failed'
        print(json.dumps({'ok':False,'code':code}));sys.exit(0)
    print(json.dumps({'ok':True,'tasks':tasks,'owner':owner,'instance':'synthetic-instance','hash':'synthetic','mode':'chatgptAuthTokens','boundOwner':owner}));sys.exit(0)
"#;

#[test]
fn two_sessions_pause_before_auth_and_resume_only_after_native_commit() {
    let f = Fixture::new();
    let mut m = setup(&f);
    settle(&mut m);
    assert!(m.db.automation.run.is_none());
    assert!(m.db.accounts[1].native);
    let operations = fs::read_to_string(f.root.join("desktop-operations")).unwrap();
    assert_eq!(
        operations.lines().collect::<Vec<_>>(),
        vec![
            "auto_prepare",
            "auto_pause",
            "auto_pause",
            "auto_verify",
            "apply",
            "auto_resume",
            "auto_resume",
            "auto_cancel"
        ]
    );
    assert!(
        m.snapshot()["strategy"]["message"]
            .as_str()
            .unwrap()
            .contains("2 个")
    );
    let snapshot = m.snapshot().to_string();
    assert!(!snapshot.contains("codex:a:workspace-a"));
    assert!(!snapshot.contains("SYNTHETIC-"));
}
#[test]
fn lost_prepare_reply_keeps_batch_id_and_can_be_cancelled() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-auto_prepare"), b"1").unwrap();
    settle(&mut m);
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    assert!(m.db.accounts[0].native);
    m.stop_strategy("codex", true).unwrap();
    settle(&mut m);
    assert!(m.db.automation.run.is_none());
    assert_eq!(
        fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        vec!["auto_prepare", "auto_cancel"]
    );
}
#[test]
fn tasks_awaiting_input_delay_the_switch_without_stopping_anything_else() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-auto_prepare"), b"tasks_waiting").unwrap();
    settle(&mut m);
    // The bridge refused before it made a batch: nothing was paused, so nothing waits on the user.
    assert!(m.db.automation.run.is_none());
    assert!(m.db.automation.config.enabled.codex);
    assert!(m.automation.message.contains("延后"));
    assert!(m.quota_paused().is_none());
    assert!(m.request_quota(Some("b")).is_ok());
    // New low readings do not cancel the desktop's 30-second refusal.
    let deferred = m.automation.next_check;
    quota(&mut m, "a", low, now());
    m.finish_quota();
    assert_eq!(m.automation.next_check, deferred);
    assert!(deferred > now());
    // Once the tasks are answered, the strategy switches on its own.
    fs::remove_file(f.root.join("fail-auto_prepare")).unwrap();
    m.automation.next_check = 0;
    settle(&mut m);
    assert!(m.db.automation.run.is_none());
    assert!(m.db.accounts[1].native);
}
#[test]
fn lost_resume_reply_restart_and_lost_connection_never_replay() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-auto_resume"), b"1").unwrap();
    settle(&mut m);
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().tasks[0].state,
        "resume_sent"
    );
    let mut reopened = f.manager();
    reopened.desktop.helper = m.desktop.helper.clone();
    reopened.desktop.other_clients = |_| false;
    for _ in 0..3 {
        reopened.automation_tick();
    }
    let count = fs::read_to_string(f.root.join("desktop-operations"))
        .unwrap()
        .lines()
        .filter(|s| *s == "auto_resume")
        .count();
    assert_eq!(count, 1);
    fs::write(f.root.join("fail-cancel"), b"1").unwrap();
    reopened.stop_strategy("codex", true).unwrap();
    settle(&mut reopened);
    for _ in 0..3 {
        reopened.automation_tick();
    }
    assert_eq!(
        fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .lines()
            .filter(|s| *s == "auto_cancel")
            .count(),
        1
    );
    assert!(
        !reopened
            .db
            .automation
            .run
            .as_ref()
            .unwrap()
            .cancel_requested
    );
    assert!(reopened.forget_strategy(false).is_err());
    reopened.forget_strategy(true).unwrap();
    assert!(reopened.ensure_idle().is_ok());
    assert!(!reopened.db.automation.config.enabled.codex);
    assert!(!reopened.db.accounts[0].native);
    assert_eq!(reopened.db.automation.latches["a"].kind, LatchKind::Switch);
}
#[test]
fn auth_partial_failure_never_resumes_and_leaves_no_auth_journal() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-completion"), b"1").unwrap();
    settle(&mut m);
    // The login never landed: the polls meanwhile show the source, so the wait runs out.
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Switching
    );
    super::desktop_boundary_tests::poll(&mut m);
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Switching
    );
    m.automation.switch_until = Some(0);
    m.automation_tick();
    assert!(m.db.switch.is_none());
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    assert!(
        !fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .contains("auto_resume")
    );
    m.forget_strategy(true).unwrap();
    assert!(m.db.switch.is_none());
    // The switch latch stands exactly when the source stopped being current.
    assert_eq!(
        m.db.automation.latches.contains_key("a"),
        !m.db.accounts[0].native
    );
}
#[test]
fn priority_requires_fresh_core_quota_and_ignores_depleted_review_window() {
    let f = Fixture::new();
    let mut m = setup(&f);
    assert_eq!(
        m.quota
            .automation_observation("b", now())
            .unwrap()
            .remaining,
        90.
    );
    quota(&mut m, "b", high, now() - 301);
    m.automation_tick();
    assert!(m.automation.job.is_none());
    assert!(m.db.automation.run.is_none());
    assert!(!f.root.join("desktop-operations").exists());
    quota(&mut m, "b", high, now());
    m.db.automation.config.accounts[1].participate = false;
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.automation.job.is_none());
    m.db.automation.config.accounts[1].participate = true;
    m.db.accounts[1].state = "reauth".into();
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.automation.job.is_none());
}
#[test]
fn pending_intent_save_failure_prevents_any_desktop_action() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-db"), b"1").unwrap();
    m.automation_tick();
    assert!(m.automation.job.is_none());
    assert!(m.storage_fault.get());
    assert!(!f.root.join("desktop-operations").exists());
}
#[test]
fn automatic_reset_latch_survives_low_cache_and_restart_without_second_credit() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static POSTS: AtomicUsize = AtomicUsize::new(0);
    fn transport(_: &Access, r: &Request) -> Result<Response> {
        if let Request::Consume { .. } = r {
            POSTS.fetch_add(1, Ordering::SeqCst);
            return Ok(Response {
                status: 200,
                retry_after: None,
                body: json!({"code":"reset"}),
            });
        }
        Ok(response(r, 99))
    }
    POSTS.store(0, Ordering::SeqCst);
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::ResetFirst;
    m.db.automation.config.accounts[1].participate = false;
    m.reset_transport = Some(transport);
    m.automation_tick();
    m.finish_reset();
    assert_eq!(POSTS.load(Ordering::SeqCst), 1);
    for _ in 0..3 {
        quota(&mut m, "a", low, now());
        m.automation.next_check = 0;
        m.automation_tick();
        assert!(m.reset_job.is_none());
    }
    let mut reopened = f.manager();
    reopened.desktop.helper = m.desktop.helper.clone();
    reopened.desktop.other_clients = |_| false;
    reopened.desktop.observed(&json!({"instance":"synthetic-instance","owner":"codex:a:workspace-a","hash":"synthetic","mode":"chatgptAuthTokens","boundOwner":"codex:a:workspace-a"})).unwrap();
    reopened.reset_transport = Some(transport);
    quota(&mut reopened, "a", low, now());
    reopened.automation_tick();
    assert!(reopened.reset_job.is_none());
    assert_eq!(POSTS.load(Ordering::SeqCst), 1);
    quota(&mut reopened, "a", high, now());
    reopened.automation.next_check = 0;
    reopened.automation_tick();
    assert!(!reopened.db.automation.latches.contains_key("a"));
}
#[test]
fn strategy_confirmation_and_validation_fail_before_any_side_effect() {
    let f = Fixture::new();
    let mut m = setup(&f);
    let mut config = m.db.automation.config.clone();
    assert!(m.configure_strategy(config.clone(), false).is_err());
    config.accounts.push(config.accounts[0].clone());
    assert!(m.configure_strategy(config, true).is_err());
    assert!(!f.root.join("desktop-operations").exists());
    assert_eq!(crate::resets::parse_expiry("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(
        crate::resets::parse_expiry("1970-01-01T08:00:00.000+08:00"),
        Some(0)
    );
    assert!(crate::resets::parse_expiry("2026-02-29T00:00:00Z").is_none());
    assert!(crate::resets::parse_expiry("2026-01-01T-1:00:00Z").is_none());
}

#[test]
fn account_group_uses_source_order_and_selects_candidates_across_groups() {
    use crate::automation::Action;
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::ResetFirst;
    m.db.automation.config.accounts[1].order = Order::SwitchFirst;
    let usage = m.quota.automation_observation("a", now()).unwrap();
    assert_eq!(
        m.strategy_action(&m.db.accounts[0], &usage),
        Action::Reset("credit".into())
    );
    // Source policy wins, even when the target is in the other group.
    quota(&mut m, "a", high, now());
    quota(&mut m, "b", low, now());
    m.db.accounts[0].native = false;
    m.db.accounts[1].native = true;
    m.desktop.owner = Some("codex:b:workspace-b".into());
    let usage = m.quota.automation_observation("b", now()).unwrap();
    assert_eq!(
        m.strategy_action(&m.db.accounts[1], &usage),
        Action::Switch("a".into())
    );
    m.db.automation.config.accounts[0].participate = false;
    assert_eq!(
        m.strategy_action(&m.db.accounts[1], &usage),
        Action::Reset("credit".into())
    );
    assert!(!f.root.join("desktop-operations").exists());
    assert!(m.reset_job.is_none());
}

#[test]
fn account_group_changes_do_not_reorder_global_candidate_priority() {
    use crate::automation::Action;
    let f = Fixture::new();
    let mut m = setup(&f);
    let mut third = m.db.accounts[1].clone();
    third.id = "c".into();
    third.native = false;
    m.db.accounts.push(third);
    let mut rule = m.db.automation.config.accounts[1].clone();
    rule.id = "c".into();
    rule.order = Order::ResetFirst;
    m.db.automation.config.accounts.insert(1, rule);
    quota(&mut m, "c", high, now());
    let usage = m.quota.automation_observation("a", now()).unwrap();
    assert_eq!(
        m.strategy_action(&m.db.accounts[0], &usage),
        crate::automation::Action::Switch("c".into())
    );
    m.db.automation.config.accounts[1].order = Order::SwitchFirst;
    assert_eq!(
        m.strategy_action(&m.db.accounts[0], &usage),
        crate::automation::Action::Switch("c".into())
    );
    m.db.automation.config.accounts.swap(1, 2);
    assert_eq!(
        m.strategy_action(&m.db.accounts[0], &usage),
        Action::Switch("b".into())
    );
}

#[test]
fn duplicate_account_in_different_groups_is_rejected_without_saving() {
    let f = Fixture::new();
    let mut m = setup(&f);
    let before = fs::read(f.root.join("accounts.sqlite3")).unwrap();
    let mut config = m.db.automation.config.clone();
    let mut duplicate = config.accounts[0].clone();
    duplicate.order = Order::ResetFirst;
    config.accounts.push(duplicate);
    assert!(m.configure_strategy(config, true).is_err());
    assert_eq!(fs::read(f.root.join("accounts.sqlite3")).unwrap(), before);
    assert!(!f.root.join("desktop-operations").exists());
    let mut wire = serde_json::to_value(&m.db.automation.config).unwrap();
    wire["accounts"][0]["order"] = json!("both");
    assert!(serde_json::from_value::<Config>(wire.clone()).is_err());
    wire["accounts"][0].as_object_mut().unwrap().remove("order");
    assert!(serde_json::from_value::<Config>(wire).is_err());
}

/// Rewrites the saved current-format database into the pre-v8 two-threshold shape, with the one
/// relay switch those versions had.
fn legacy_db(m: &Accounts, version: u64, switch_below: u8, resets: &[Option<u8>]) -> Value {
    let mut old = serde_json::to_value(&m.db).unwrap();
    old["version"] = json!(version);
    let on = old["automation"]["config"]["enabled"]["codex"].clone();
    old["automation"]["config"]["enabled"] = on;
    let latches = old["automation"]["latches"].take();
    let automation = old["automation"].as_object_mut().unwrap();
    automation.remove("latches");
    automation.insert("reset_latches".into(), latches);
    let config = &mut old["automation"]["config"];
    config["switch_below"] = json!(switch_below);
    for (rule, reset) in config["accounts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(resets)
    {
        let rule = rule.as_object_mut().unwrap();
        rule.remove("below");
        rule.insert("reset_below".into(), json!(reset));
    }
    old
}

#[test]
fn v4_strategy_migration_preserves_order_thresholds_and_reset_recovery() {
    for (legacy, migrated_order) in [
        ("reset_first", Order::ResetFirst),
        ("switch_first", Order::SwitchFirst),
    ] {
        let f = Fixture::new();
        let mut m = setup(&f);
        m.db.automation.config.accounts[1].participate = false;
        m.db.automation.latches.insert(
            "a".into(),
            crate::automation::Latch {
                request_id: "unchanged-reset-request".into(),
                created_at: now(),
                since: now(),
                threshold: 2,
                kind: LatchKind::Reset,
            },
        );
        m.db.reset_attempts.push(crate::resets::Attempt {
            executions: vec![],
            account_id: "a".into(),
            owner: "codex:a:workspace-a".into(),
            request_id: "unchanged-reset-request".into(),
            credit_id: "credit".into(),
            expires_at: None,
            created_at: now(),
            outcome: crate::resets::Outcome::Reset,
        });
        let mut old = legacy_db(&m, 4, 2, &[Some(2), None]);
        old["automation"]["config"]["order"] = json!(legacy);
        for rule in old["automation"]["config"]["accounts"]
            .as_array_mut()
            .unwrap()
        {
            rule.as_object_mut().unwrap().remove("order");
        }
        f.platform
            .save_db(&f.root.join("accounts.sqlite3"), &old)
            .unwrap();
        let migrated = f.manager();
        assert_eq!(migrated.db.version, 11);
        assert_eq!(
            migrated.db.automation.config.enabled,
            crate::automation::Enabled::both(true)
        );
        let rules = &migrated.db.automation.config.accounts;
        assert_eq!((rules[0].order, rules[0].below), (migrated_order, 2));
        // No automatic reset before the upgrade means none after it.
        assert_eq!((rules[1].order, rules[1].below), (Order::SwitchOnly, 2));
        assert!(!rules[1].participate);
        migrated.save().unwrap();
        let saved = read_json(&f.root.join("accounts.sqlite3"))
            .unwrap()
            .unwrap();
        assert_eq!(saved["accounts"], old["accounts"]);
        let latch = &saved["automation"]["latches"]["a"];
        assert_eq!(latch["request_id"], "unchanged-reset-request");
        assert_eq!(latch["kind"], "reset");
        assert!(saved["automation"].get("reset_latches").is_none());
        let config = &saved["automation"]["config"];
        assert!(config.get("order").is_none() && config.get("switch_below").is_none());
        let reopened = f.manager();
        assert_eq!(
            reopened.db.automation.config.accounts[0].order,
            migrated_order
        );
        assert!(!f.root.join("desktop-operations").exists());
        assert!(
            reopened.job.is_none()
                && reopened.reset_job.is_none()
                && reopened.automation.job.is_none()
        );
    }
}

#[test]
fn v7_migration_keeps_each_accounts_earliest_trigger_as_its_single_line() {
    let f = Fixture::new();
    let mut m = setup(&f);
    let mut rules = vec![];
    for (id, order) in [
        ("a", Order::ResetFirst),
        ("b", Order::SwitchFirst),
        ("c", Order::ResetFirst),
        ("d", Order::SwitchFirst),
    ] {
        rules.push(rule(id, order, 0));
        if !m.db.accounts.iter().any(|a| a.id == id) {
            let mut extra = m.db.accounts[1].clone();
            extra.id = id.into();
            extra.native = false;
            m.db.accounts.push(extra);
        }
    }
    m.db.automation.config.accounts = rules;
    // The reported case: reset ≤2% first under a 3% switch line used to switch at 3%.
    let old = legacy_db(&m, 7, 3, &[Some(2), Some(1), None, Some(5)]);
    f.platform
        .save_db(&f.root.join("accounts.sqlite3"), &old)
        .unwrap();
    let migrated = f.manager();
    let got: Vec<_> = migrated
        .db
        .automation
        .config
        .accounts
        .iter()
        .map(|r| (r.id.as_str(), r.order, r.below))
        .collect();
    assert_eq!(
        got,
        vec![
            ("a", Order::ResetFirst, 3),
            ("b", Order::SwitchFirst, 3),
            ("c", Order::SwitchOnly, 3),
            ("d", Order::SwitchFirst, 5),
        ]
    );
    // A v7 rule must carry its own order; a leftover global order is not guessed around.
    let mut mixed = old.clone();
    mixed["automation"]["config"]["order"] = json!("reset_first");
    f.platform
        .save_db(&f.root.join("accounts.sqlite3"), &mixed)
        .unwrap();
    let home = f.root.join("home");
    let sources = Sources {
        codex_home: home.join(".codex"),
        pi_home: home.join(".pi"),
        claude_bin: None,
    };
    assert!(Accounts::with_platform(&f.root, &home, sources, None, f.platform.clone()).is_err());
}

fn group_reset_success(_: &Access, r: &Request) -> Result<Response> {
    if let Request::Consume { .. } = r {
        return Ok(Response {
            status: 200,
            retry_after: None,
            body: json!({"code":"reset"}),
        });
    }
    Ok(response(r, 99))
}

#[test]
fn group_reset_never_switches_on_old_http_or_desktop_cache() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::ResetFirst;
    m.reset_transport = Some(group_reset_success);
    let old = crate::automation::Observation {
        remaining: 1.,
        checked_at: now(),
        expires_at: now() + 3600,
    };
    m.automation.observation = Some(("codex:a:workspace-a".into(), old.clone()));
    m.automation_tick();
    assert!(m.reset_job.is_some());
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.automation.job.is_none());
    assert!(m.db.automation.run.is_none());
    m.finish_reset();
    assert!(m.quota.automation_observation("a", now()).is_none());
    for _ in 0..3 {
        // Repeating the same old event, even with the same second timestamp, must not authorize switch.
        m.automation.observation = Some(("codex:a:workspace-a".into(), old.clone()));
        m.automation.next_check = 0;
        m.automation_tick();
        assert!(m.automation.job.is_none());
        assert!(m.db.automation.run.is_none());
    }
    assert!(!f.root.join("desktop-operations").exists());
    quota(&mut m, "a", high, now());
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.automation.job.is_none());
    assert!(m.db.automation.run.is_none());
}

#[test]
fn group_reset_new_low_get_falls_back_to_switch() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::ResetFirst;
    m.reset_transport = Some(group_reset_success);
    m.automation_tick();
    m.finish_reset();
    quota(&mut m, "a", low, now());
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_none());
    assert_eq!(m.db.automation.run.as_ref().unwrap().target, "b");
    m.stop_strategy("codex", true).unwrap();
    settle(&mut m);
}

#[test]
fn disconnected_desktop_does_not_block_resets_for_default_or_other_accounts() {
    for id in ["a", "b"] {
        let f = Fixture::new();
        let mut m = setup(&f);
        let native_path = f.root.join("home/.codex/auth.json");
        let native_before = fs::read(&native_path).unwrap();
        m.db.desktop.enabled = false;
        m.desktop.connected = false;
        m.desktop.owner = None;
        m.desktop.other_clients = |_| true; // Running clients do not block access-only reset.
        let mut config = m.db.automation.config.clone();
        for rule in &mut config.accounts {
            rule.order = if rule.id == id {
                Order::ResetFirst
            } else {
                Order::SwitchOnly
            };
        }
        m.configure_strategy(config, true).unwrap();
        quota(&mut m, id, low, now());
        m.reset_transport = Some(group_reset_success);
        m.automation_tick();
        assert!(m.reset_job.is_some());
        assert_eq!(m.db.reset_attempts.last().unwrap().account_id, id);
        assert!(m.db.automation.run.is_none());
        m.finish_reset();
        assert_eq!(
            m.db.reset_attempts.last().unwrap().outcome,
            crate::resets::Outcome::Reset
        );
        assert!(!f.root.join("desktop-operations").exists());
        assert_eq!(fs::read(native_path).unwrap(), native_before);
    }
}

#[test]
fn disconnected_switch_waits_and_unknown_reset_does_not_block_other_accounts() {
    let f = Fixture::new();
    let mut m = setup(&f);
    // The Codex page marks where a switch would go now, by the same rule the switch uses.
    assert_eq!(m.strategy_snapshot()["next_codex"], "b");
    assert!(m.strategy_snapshot()["next_claude"].is_null());
    m.desktop.connected = false;
    // Without the desktop no switch can happen, so nothing is marked.
    assert!(m.strategy_snapshot()["next_codex"].is_null());
    m.automation_tick();
    assert!(m.db.automation.run.is_none());
    assert!(m.automation.account_messages["a"].contains("桌面没连上"));
    m.db.reset_attempts.push(crate::resets::Attempt {
        executions: vec![],
        account_id: "a".into(),
        owner: "codex:a:workspace-a".into(),
        request_id: "unknown".into(),
        credit_id: "credit".into(),
        expires_at: None,
        created_at: now(),
        outcome: crate::resets::Outcome::Unknown,
    });
    m.db.automation.config.accounts[1].order = Order::SwitchFirst;
    quota(&mut m, "b", low, now());
    m.reset_transport = Some(group_reset_success);
    m.automation.next_check = 0;
    m.automation_tick();
    assert_eq!(m.db.reset_attempts.last().unwrap().account_id, "b");
    assert!(m.automation.account_messages["a"].contains("待确认"));
    m.finish_reset();
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::Unknown
    );
    assert!(!f.root.join("desktop-operations").exists());
}

#[test]
fn preparation_failure_releases_unsent_latch_and_retries_after_backoff() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.desktop.connected = false;
    m.db.automation.config.accounts[0].order = Order::SwitchFirst;
    let native = f.root.join("home/.codex/auth.json");
    let before = fs::read(&native).unwrap();
    fs::write(&native, b"{}").unwrap();
    m.reset_transport = Some(group_reset_success);
    m.automation_tick();
    assert!(m.reset_job.is_none());
    assert_eq!(m.db.reset_attempts.len(), 1);
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::NotSent
    );
    assert!(!m.db.automation.latches.contains_key("a"));
    assert!(m.automation.retry_after["a"] > now());
    fs::write(native, before).unwrap();
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_none());
    m.automation.retry_after.insert("a".into(), 0);
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_some());
    m.finish_reset();
    assert_eq!(m.db.reset_attempts.len(), 2);
    assert_eq!(
        m.db.reset_attempts[1].outcome,
        crate::resets::Outcome::Reset
    );
    let history = m.reset_history(Some("a"), None, None).unwrap();
    assert_eq!(history["total"], 2);
    assert_eq!(history["entries"][0]["outcome"], "reset");
    assert_eq!(history["entries"][1]["outcome"], "not_sent");
    assert_eq!(history["entries"][1]["source"], "automatic");
}

#[test]
fn not_sent_reset_releases_latch_but_requires_fresh_usage_and_backoff() {
    fn no_connection(_: &Access, r: &Request) -> Result<Response> {
        assert!(matches!(r, Request::ResetCredits));
        Err("synthetic offline before POST")
    }
    let f = Fixture::new();
    let mut m = setup(&f);
    m.desktop.connected = false;
    m.db.automation.config.accounts[0].order = Order::SwitchFirst;
    m.reset_transport = Some(no_connection);
    m.automation_tick();
    m.finish_reset();
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::NotSent
    );
    assert!(!m.db.automation.latches.contains_key("a"));
    assert!(m.quota.automation_observation("a", now()).is_none());
    m.reset_transport = Some(group_reset_success);
    quota(&mut m, "a", low, now());
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_none());
    m.automation.retry_after.insert("a".into(), 0);
    m.automation.next_check = 0;
    m.automation_tick();
    m.finish_reset();
    assert_eq!(m.db.reset_attempts.len(), 2);
    assert_eq!(
        m.db.reset_attempts[1].outcome,
        crate::resets::Outcome::Reset
    );
}

#[test]
fn restart_clears_only_proven_unsent_legacy_latches() {
    let f = Fixture::new();
    let mut m = setup(&f);
    for (id, outcome) in [
        ("orphan", None),
        ("not-sent", Some(crate::resets::Outcome::NotSent)),
        ("unknown", Some(crate::resets::Outcome::Unknown)),
        ("pending", Some(crate::resets::Outcome::Pending)),
        ("reset", Some(crate::resets::Outcome::Reset)),
        ("redeemed", Some(crate::resets::Outcome::AlreadyRedeemed)),
    ] {
        m.db.automation.latches.insert(
            id.into(),
            crate::automation::Latch {
                request_id: id.into(),
                created_at: now(),
                since: now(),
                threshold: 2,
                kind: LatchKind::Reset,
            },
        );
        if let Some(outcome) = outcome {
            m.db.reset_attempts.push(crate::resets::Attempt {
                executions: vec![],
                account_id: id.into(),
                owner: "synthetic".into(),
                request_id: id.into(),
                credit_id: "credit".into(),
                expires_at: None,
                created_at: now(),
                outcome,
            });
        }
    }
    // A switch latch has no Attempt and still survives the restart.
    m.db.automation.latches.insert(
        "switched".into(),
        crate::automation::Latch {
            request_id: "batch".into(),
            created_at: now(),
            since: now(),
            threshold: 2,
            kind: LatchKind::Switch,
        },
    );
    m.save().unwrap();
    let reopened = f.manager();
    assert_eq!(reopened.db.automation.latches.len(), 5);
    for id in ["unknown", "pending", "reset", "redeemed", "switched"] {
        assert!(reopened.db.automation.latches.contains_key(id));
    }
    assert!(reopened.reset_job.is_none());
}

#[test]
fn automatic_reset_history_is_durable_before_post_and_keeps_trigger_and_result_times() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.desktop.connected = false;
    m.db.automation.config.accounts[0].order = Order::SwitchFirst;
    m.db.automation.config.accounts[0].below = 3;
    m.reset_transport = Some(group_reset_success);
    let start = now();
    m.automation_tick();
    let saved = read_json(&f.root.join("accounts.sqlite3"))
        .unwrap()
        .unwrap();
    let entry = &saved["reset_attempts"][0]["executions"][0];
    assert_eq!(entry["source"], "automatic");
    assert_eq!(entry["outcome"], "pending");
    assert!(entry["finished_at"].is_null());
    assert_eq!(entry["trigger"]["remaining_percent"], 1.0);
    assert_eq!(entry["trigger"]["threshold_percent"], 3);
    assert!(entry["started_at"].as_u64().unwrap() >= start);
    let pending = m.reset_history(None, None, Some(30)).unwrap();
    assert_eq!(pending["entries"][0]["outcome"], "pending");
    m.finish_reset();
    let history = f.manager().reset_history(None, None, None).unwrap();
    let entry = &history["entries"][0];
    assert_eq!(entry["outcome"], "reset");
    assert!(entry["finished_at"].as_u64().unwrap() >= entry["started_at"].as_u64().unwrap());
    assert!(!history.to_string().contains("codex:a:workspace-a"));
    assert!(!history.to_string().contains("credit"));
}

fn nearly_low(_: &Access, r: &Request) -> Result<Response> {
    Ok(response(r, 97))
}
fn low_without_credit(_: &Access, r: &Request) -> Result<Response> {
    if let Request::ResetCredits = r {
        return Ok(Response {
            status: 200,
            retry_after: None,
            body: json!({"available_count":0,"credits":[]}),
        });
    }
    Ok(response(r, 99))
}

#[test]
fn one_line_per_account_makes_the_chosen_order_decide_at_the_line() {
    use crate::automation::Action;
    let f = Fixture::new();
    let mut m = setup(&f);
    // The reported case: reset first at a 3% line. Remaining 3% must reset, not switch.
    quota(&mut m, "a", nearly_low, now());
    m.db.automation.config.accounts[0].below = 3;
    let usage = m.quota.automation_observation("a", now()).unwrap();
    assert_eq!(usage.remaining, 3.);
    let action = |m: &mut Accounts, order| {
        m.db.automation.config.accounts[0].order = order;
        m.strategy_action(&m.db.accounts[0], &usage)
    };
    assert_eq!(
        action(&mut m, Order::ResetFirst),
        Action::Reset("credit".into())
    );
    assert_eq!(
        action(&mut m, Order::ResetOnly),
        Action::Reset("credit".into())
    );
    assert_eq!(
        action(&mut m, Order::SwitchFirst),
        Action::Switch("b".into())
    );
    assert_eq!(
        action(&mut m, Order::SwitchOnly),
        Action::Switch("b".into())
    );
    // Above the account's own line nothing happens, whatever the order.
    m.db.automation.config.accounts[0].below = 2;
    for order in [Order::ResetFirst, Order::SwitchFirst] {
        assert_eq!(action(&mut m, order), Action::None);
    }
    // A candidate counts only while above its own line.
    m.db.automation.config.accounts[0].below = 3;
    m.db.automation.config.accounts[1].below = 95;
    assert_eq!(action(&mut m, Order::SwitchOnly), Action::None);
    assert_eq!(
        action(&mut m, Order::SwitchFirst),
        Action::Reset("credit".into())
    );
    m.db.automation.config.accounts[1].below = 2;
    // Without credits a reset-first account falls back to switching; reset-only waits.
    quota(&mut m, "a", low_without_credit, now());
    let usage = m.quota.automation_observation("a", now()).unwrap();
    let action = |m: &mut Accounts, order| {
        m.db.automation.config.accounts[0].order = order;
        m.strategy_action(&m.db.accounts[0], &usage)
    };
    assert_eq!(
        action(&mut m, Order::ResetFirst),
        Action::Switch("b".into())
    );
    assert_eq!(action(&mut m, Order::ResetOnly), Action::None);
    m.automation_tick();
    assert!(m.automation.job.is_none() && m.reset_job.is_none());
    let message = &m.automation.account_messages["a"];
    assert!(message.contains("已见底") && message.contains("没有可用的重置卡"));
    assert!(!f.root.join("desktop-operations").exists());
}

#[test]
fn switching_away_ends_the_episode_so_the_source_is_not_also_reset() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::SwitchFirst;
    m.reset_transport = Some(group_reset_success);
    settle(&mut m);
    assert!(m.db.automation.run.is_none());
    assert!(!m.db.accounts[0].native && m.db.accounts[1].native);
    let latch = m.db.automation.latches["a"].clone();
    assert_eq!((latch.kind, latch.threshold), (LatchKind::Switch, 2));
    // The former current account is still depleted and has a credit, yet stays untouched.
    for _ in 0..3 {
        quota(&mut m, "a", low, now());
        m.automation.next_check = 0;
        m.automation_tick();
        assert!(m.reset_job.is_none() && m.automation.job.is_none());
        assert!(m.db.reset_attempts.is_empty());
    }
    assert!(m.automation.account_messages["a"].contains("已换走"));
    let reopened = f.manager();
    assert_eq!(reopened.db.automation.latches["a"].kind, LatchKind::Switch);
    // A newer observation above the line starts the next episode.
    quota(&mut m, "a", high, now());
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(!m.db.automation.latches.contains_key("a"));
    assert!(m.automation.account_messages["a"].contains("额度充足"));
}

#[test]
fn a_batch_that_never_switched_keeps_the_episodes_reset_latch() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::ResetFirst;
    m.reset_transport = Some(group_reset_success);
    // The episode's one card.
    m.automation_tick();
    m.finish_reset();
    assert_eq!(m.db.automation.latches["a"].kind, LatchKind::Reset);
    // A newer reading is still at the line: the fallback is a batch, whose login never lands.
    fs::write(f.root.join("fail-completion"), b"1").unwrap();
    quota(&mut m, "a", low, now());
    m.automation.next_check = 0;
    settle(&mut m);
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Switching
    );
    assert_eq!(m.db.automation.latches["a"].kind, LatchKind::Switch);
    m.automation.switch_until = Some(0);
    m.automation_tick();
    m.forget_strategy(true).unwrap();
    assert!(m.db.accounts[0].native);
    assert_eq!(m.db.automation.latches["a"].kind, LatchKind::Reset);
    assert_eq!(
        f.manager().db.automation.latches["a"].kind,
        LatchKind::Reset
    );
    // The relay is turned on again in the same episode: no second card.
    let mut config = m.db.automation.config.clone();
    config.enabled.codex = true;
    m.configure_strategy(config, true).unwrap();
    quota(&mut m, "a", low, now());
    m.automation_tick();
    assert!(m.reset_job.is_none());
    assert_eq!(m.db.reset_attempts.len(), 1);
    m.stop_strategy("codex", true).unwrap();
    settle(&mut m);
}

const GRANT: &str = "grant_launch";
// The real shape: an idle five-hour window has no reset time, and utilization is not capped.
fn claude_usage(week_used: u64) -> Value {
    json!({"five_hour":{"utilization":0,"resets_at":null},
        "seven_day":{"utilization":week_used,"resets_at":"2099-01-02T00:00:00Z"},
        "cedar_ember":{"eligible":true,"at_limit":false,"next_grant_id":GRANT,"grants":[{"id":GRANT,"label":"Synthetic launch",
            "resets_total":1,"resets_left":1,"usable_now":true,"paused":false,"use_requires_limit":false,
            "ends_at":"2099-01-01T00:00:00Z","clears":["five_hour","seven_day"]}]}})
}
/// Claude account c beside the Codex pair: saved, not signed in, its access good for an hour.
fn claude_c(f: &Fixture, m: &mut Accounts) -> Bundle {
    let mut c = claude("c", "SYNTHETIC_REFRESH_C");
    c.credential["expiresAt"] = json!((now() + 3600) * 1000);
    f.platform.vault_write("c", &c.encoded()).unwrap();
    m.db.accounts.push(account("c", &c, false));
    m.save().unwrap();
    c
}
fn claude_quota(m: &mut Accounts, bundle: &Bundle, transport: crate::maintenance::Transport) {
    m.quota.claude_transport = Some(transport);
    m.quota.start_claude(
        "c",
        crate::quota::ClaudeAccess::from_bundle(bundle),
        None,
        now(),
    );
    m.quota.stop(now());
}
fn claude_low(_: &str, _: Option<&str>, body: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    assert!(body.is_none(), "quota polling must never claim");
    Ok((200, claude_usage(101)))
}
fn claude_high(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    Ok((200, claude_usage(10)))
}

#[test]
fn claude_reset_only_spends_one_grant_per_episode_and_codex_never_switches_to_claude() {
    use crate::claude_resets::{Access as ClaudeAccess, Request as ClaudeRequest};
    static CLAIMS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    fn claim(_: &ClaudeAccess, request: &ClaudeRequest) -> Result<(u16, Value)> {
        match request {
            ClaudeRequest::Status => Ok((200, claude_usage(101))),
            ClaudeRequest::Claim {
                grant_id,
                request_id,
            } => {
                CLAIMS
                    .lock()
                    .unwrap()
                    .push((grant_id.clone(), request_id.clone()));
                Ok((200, json!({"result":"reset"})))
            }
        }
    }
    CLAIMS.lock().unwrap().clear();
    let f = Fixture::new();
    let mut m = setup(&f);
    let c = claude_c(&f, &mut m);
    m.claude_reset_transport = Some(claim);
    claude_quota(&mut m, &c, claude_high);
    let mut config = m.db.automation.config.clone();
    config.accounts[1].participate = false;
    config.accounts.push(rule("c", Order::ResetOnly, 2));
    m.configure_strategy(config.clone(), true).unwrap();
    // A depleted Codex account never switches to a Claude account, however much it has left.
    let usage = m.quota.automation_observation("a", now()).unwrap();
    assert_eq!(
        m.strategy_action(&m.db.accounts[0], &usage),
        crate::automation::Action::None
    );
    // Only the Claude account participates now; its reset needs no desktop.
    config.accounts[0].participate = false;
    m.configure_strategy(config, true).unwrap();
    m.desktop.connected = false;
    claude_quota(&mut m, &c, claude_low);
    assert_eq!(
        m.quota
            .automation_observation("c", now())
            .unwrap()
            .remaining,
        0.
    );
    m.automation_tick();
    assert!(m.reset_job.is_some() && m.automation.job.is_none());
    m.finish_reset();
    let attempt = m.db.reset_attempts.last().unwrap().clone();
    assert_eq!(
        (attempt.account_id.as_str(), attempt.credit_id.as_str()),
        ("c", GRANT)
    );
    assert_eq!(attempt.outcome, crate::resets::Outcome::Reset);
    // Resetting an account no session is signed in with moves no running session.
    assert!(m.claude_mod.change.is_none());
    assert_eq!(
        attempt.executions[0]
            .trigger
            .as_ref()
            .unwrap()
            .threshold_percent,
        2
    );
    assert_eq!(
        *CLAIMS.lock().unwrap(),
        vec![(GRANT.to_string(), attempt.request_id.clone())]
    );
    // Still depleted after the reset: the episode spent its one grant and reset-only never switches.
    for _ in 0..3 {
        claude_quota(&mut m, &c, claude_low);
        m.automation.next_check = 0;
        m.automation_tick();
        assert!(m.reset_job.is_none() && m.automation.job.is_none());
    }
    assert_eq!(CLAIMS.lock().unwrap().len(), 1);
    assert!(m.automation.account_messages["c"].contains("这一轮已重置过"));
    assert!(!f.root.join("desktop-operations").exists());
    // Grant IDs stay out of the UI; a retry is addressed by the operation alone.
    let snapshot = m.snapshot();
    assert!(!snapshot.to_string().contains(GRANT));
    assert!(snapshot["accounts"][2]["reset"]["credit_id"].is_null());
    assert_eq!(m.retry_credit(&attempt.request_id).unwrap(), GRANT);
    claude_quota(&mut m, &c, claude_high);
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(!m.db.automation.latches.contains_key("c"));
    assert!(m.automation.account_messages["c"].contains("额度充足"));
}

#[test]
fn a_manual_claude_reset_spends_the_next_grant_without_the_view_naming_it() {
    use crate::claude_resets::{Access as ClaudeAccess, Request as ClaudeRequest};
    static CLAIMS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    fn claim(_: &ClaudeAccess, request: &ClaudeRequest) -> Result<(u16, Value)> {
        match request {
            ClaudeRequest::Status => Ok((200, claude_usage(40))),
            ClaudeRequest::Claim {
                grant_id,
                request_id,
            } => {
                CLAIMS
                    .lock()
                    .unwrap()
                    .push((grant_id.clone(), request_id.clone()));
                Ok((200, json!({"result":"reset"})))
            }
        }
    }
    CLAIMS.lock().unwrap().clear();
    let f = Fixture::new();
    let mut m = setup(&f);
    let c = claude_c(&f, &mut m);
    m.claude_reset_transport = Some(claim);
    // Nothing to name before a fresh reading; Codex credits are always named by the view.
    assert!(m.next_grant("c", None).is_err());
    assert!(m.next_grant("a", None).is_err());
    claude_quota(&mut m, &c, claude_high);
    // The view learns that a card is usable now and when it ends, never which one.
    let snapshot = m.snapshot();
    let entry = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "c")
        .unwrap();
    assert_eq!(
        entry["usage"]["claude_resets"]["next"],
        json!({"ends_at": "2099-01-01T00:00:00Z", "kind": "full", "limits": ["5 小时额度", "每周额度"], "remaining": 1})
    );
    assert!(!snapshot.to_string().contains(GRANT));
    let grant = m.next_grant("c", None).unwrap();
    m.reset_quota("c", &grant, "manual-claude-1", true).unwrap();
    m.finish_reset();
    // An answer to a request sent before the card was used tells the old numbers.
    m.quota.observe_response("c", [99.0, 40.0], now() - 1);
    assert!(m.quota.automation_observation("c", now()).is_none());
    let attempt = m.db.reset_attempts.last().unwrap();
    assert_eq!(
        (attempt.credit_id.as_str(), attempt.outcome),
        (GRANT, crate::resets::Outcome::Reset)
    );
    assert!(attempt.executions[0].source == crate::resets::Source::Manual);
    assert_eq!(
        *CLAIMS.lock().unwrap(),
        vec![(GRANT.to_string(), "manual-claude-1".to_string())]
    );
}

#[test]
fn a_manual_claude_reset_spends_the_chosen_kind_even_when_it_is_not_the_next_grant() {
    use crate::claude_resets::{Access as ClaudeAccess, Request as ClaudeRequest};
    static CLAIMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    // The real shape of November 2026: a full reset is next, a Fable reset (gives back what Fable
    // used this week) ends later.
    fn two_kinds(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
        Ok((200, usage()))
    }
    fn usage() -> Value {
        let mut usage = claude_usage(40);
        usage["cedar_ember"]["grants"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"grant_fable","label":"Synthetic Fable","resets_total":1,"resets_left":1,
                "usable_now":true,"paused":false,"use_requires_limit":false,"gives_back_weekly":true,
                "ends_at":"2099-03-01T00:00:00Z","clears":["five_hour","seven_day_overage_included"]}));
        usage
    }
    fn claim(_: &ClaudeAccess, request: &ClaudeRequest) -> Result<(u16, Value)> {
        match request {
            ClaudeRequest::Status => Ok((200, usage())),
            ClaudeRequest::Claim { grant_id, .. } => {
                CLAIMS.lock().unwrap().push(grant_id.clone());
                Ok((200, json!({"result":"reset"})))
            }
        }
    }
    CLAIMS.lock().unwrap().clear();
    let f = Fixture::new();
    let mut m = setup(&f);
    let c = claude_c(&f, &mut m);
    m.claude_reset_transport = Some(claim);
    claude_quota(&mut m, &c, two_kinds);
    // The view sees one offer per kind with its count and end, never a grant ID.
    let snapshot = m.snapshot();
    let resets = &snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "c")
        .unwrap()["usage"]["claude_resets"];
    assert_eq!(
        resets["offers"],
        json!([
            {"kind":"fable","limits":["本周 Fable 用量","5 小时额度"],"remaining":1,"ends_at":"2099-03-01T00:00:00Z"},
            {"kind":"full","limits":["5 小时额度","每周额度"],"remaining":1,"ends_at":"2099-01-01T00:00:00Z"}
        ])
    );
    assert_eq!(
        resets["grants"]["items"][1]["limits"],
        json!(["本周 Fable 用量", "5 小时额度"])
    );
    assert!(!snapshot.to_string().contains("grant_fable"));
    // A kind with no usable card, or a made-up kind, names nothing.
    assert!(m.next_grant("c", Some("session")).is_err());
    assert!(m.next_grant("c", Some("grant_fable")).is_err());
    assert_eq!(m.next_grant("c", None).unwrap(), GRANT);
    let grant = m.next_grant("c", Some("fable")).unwrap();
    m.reset_quota("c", &grant, "manual-claude-fable", true)
        .unwrap();
    m.finish_reset();
    let attempt = m.db.reset_attempts.last().unwrap();
    assert_eq!(
        (attempt.credit_id.as_str(), attempt.outcome),
        ("grant_fable", crate::resets::Outcome::Reset)
    );
    assert_eq!(attempt.expires_at.as_deref(), Some("2099-03-01T00:00:00Z"));
    assert_eq!(*CLAIMS.lock().unwrap(), vec!["grant_fable".to_string()]);
}

#[test]
fn depleted_claude_switches_in_place_beside_running_clients() {
    use crate::claude_locks::RefreshLocks;
    fn no_claim(
        _: &crate::claude_resets::Access,
        _: &crate::claude_resets::Request,
    ) -> Result<(u16, Value)> {
        panic!("switch-only must never touch Claude resets")
    }
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    let mut c = claude("c", "SYNTHETIC_REFRESH_C");
    let mut d = claude("d", "SYNTHETIC_REFRESH_D");
    for bundle in [&mut c, &mut d] {
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
    }
    native.initialize(&f.platform, &c).unwrap();
    f.platform.vault_write("c", &c.encoded()).unwrap();
    f.platform.vault_write("d", &d.encoded()).unwrap();
    m.native_override = Some(native.clone());
    // Claude Code keeps running and no desktop is connected: neither blocks a Claude switch.
    m.client_running = |_| true;
    m.desktop.connected = false;
    m.claude_reset_transport = Some(no_claim);
    m.db.accounts.push(account("c", &c, true));
    m.db.accounts.push(account("d", &d, false));
    m.save().unwrap();
    for (id, bundle, transport) in [("c", &c, claude_low as _), ("d", &d, claude_high as _)] {
        m.quota.claude_transport = Some(transport);
        m.quota.start_claude(
            id,
            crate::quota::ClaudeAccess::from_bundle(bundle),
            None,
            now(),
        );
        m.quota.stop(now());
    }
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![
                rule("c", Order::SwitchOnly, 2),
                rule("d", Order::SwitchOnly, 2),
            ],
        },
        true,
    )
    .unwrap();
    // The Claude page marks where a switch would go now, by the same rule the switch uses.
    assert_eq!(m.strategy_snapshot()["next_claude"], "d");
    // Companion mod readings only bring the GET forward, at the account's own line, at most
    // once per 30 s; they never decide a switch themselves.
    let report = |limited, used| crate::claude_mod::Report {
        limited,
        windows: vec![crate::claude_mod::Window {
            kind: "five_hour".into(),
            used,
        }],
        model: None,
    };
    let reply = m.mod_report(report(false, 97.0));
    assert_eq!(m.claude_mod.last_query, 0);
    assert!(reply["change"].is_null() && reply["account"] == m.db.accounts[0].label);
    m.mod_report(report(false, 98.0));
    let asked = m.claude_mod.last_query;
    assert!(asked > 0 && m.db.switch.is_none() && m.db.automation.latches.is_empty());
    m.claude_mod.last_query = asked - 10;
    m.mod_report(report(true, 0.0));
    assert_eq!(m.claude_mod.last_query, asked - 10);
    // An official refresh in progress defers the switch; nothing is written or latched.
    let locks = RefreshLocks::acquire(&native.directory).unwrap();
    m.automation_tick();
    assert!(native.read(&f.platform).unwrap() == c);
    assert!(m.db.automation.latches.is_empty() && m.db.switch.is_none());
    assert!(m.automation.retry_after.contains_key("c"));
    assert_eq!(
        m.automation.account_messages["c"],
        crate::claude_locks::BUSY
    );
    drop(locks);
    m.automation.retry_after.clear();
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(native.read(&f.platform).unwrap() == d);
    assert!(!m.db.accounts[0].native && m.db.accounts[1].native);
    assert!(m.db.switch.is_none() && m.db.automation.run.is_none());
    assert!(m.reset_job.is_none() && m.automation.job.is_none());
    assert_eq!(m.db.automation.latches["c"].kind, LatchKind::Switch);
    assert!(m.automation.account_messages["c"].contains("30 秒内"));
    let reply = m.mod_report(report(true, 100.0));
    assert_eq!(reply["change"]["kind"], "switch");
    assert!(
        reply["account"] == m.db.accounts[1].label && reply["change"]["label"] == reply["account"]
    );
    assert!(!f.root.join("desktop-operations").exists());
    // The switched-away source keeps its latch and is not switched back to while depleted.
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(native.read(&f.platform).unwrap() == d);
    assert!(m.automation.account_messages["c"].contains("已换走"));
    // From d the only other account is at its line: nowhere to go next.
    assert!(m.strategy_snapshot()["next_claude"].is_null());
}

#[test]
fn a_failed_fallback_switch_keeps_the_episodes_reset_latch() {
    use crate::claude_locks::RefreshLocks;
    use crate::claude_resets::{Access as ClaudeAccess, Request as ClaudeRequest};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CLAIMS: AtomicUsize = AtomicUsize::new(0);
    fn claim(_: &ClaudeAccess, request: &ClaudeRequest) -> Result<(u16, Value)> {
        match request {
            ClaudeRequest::Status => Ok((200, claude_usage(101))),
            ClaudeRequest::Claim { .. } => {
                CLAIMS.fetch_add(1, Ordering::SeqCst);
                Ok((200, json!({"result":"reset"})))
            }
        }
    }
    CLAIMS.store(0, Ordering::SeqCst);
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    let mut c = claude("c", "SYNTHETIC_REFRESH_C");
    let mut d = claude("d", "SYNTHETIC_REFRESH_D");
    for bundle in [&mut c, &mut d] {
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
    }
    native.initialize(&f.platform, &c).unwrap();
    f.platform.vault_write("c", &c.encoded()).unwrap();
    f.platform.vault_write("d", &d.encoded()).unwrap();
    m.native_override = Some(native.clone());
    m.client_running = |_| true;
    m.desktop.connected = false;
    m.claude_reset_transport = Some(claim);
    m.db.accounts.push(account("c", &c, true));
    m.db.accounts.push(account("d", &d, false));
    m.save().unwrap();
    let read = |m: &mut Accounts| {
        for (id, bundle, transport) in [("c", &c, claude_low as _), ("d", &d, claude_high as _)] {
            m.quota.claude_transport = Some(transport);
            m.quota.start_claude(
                id,
                crate::quota::ClaudeAccess::from_bundle(bundle),
                None,
                now(),
            );
            m.quota.stop(now());
        }
    };
    read(&mut m);
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![
                rule("c", Order::ResetFirst, 2),
                rule("d", Order::SwitchOnly, 2),
            ],
        },
        true,
    )
    .unwrap();
    // The episode's one card.
    m.automation_tick();
    assert!(m.reset_job.is_some());
    m.finish_reset();
    assert_eq!(CLAIMS.load(Ordering::SeqCst), 1);
    assert_eq!(m.db.automation.latches["c"].kind, LatchKind::Reset);
    // A newer reading is still at the line: the fallback is a switch, and it fails while an
    // official refresh holds the locks.
    let locks = RefreshLocks::acquire(&native.directory).unwrap();
    let retry = |m: &mut Accounts| {
        read(m);
        m.automation.retry_after.clear(); // the wait has passed
        m.automation.next_check = 0;
        m.automation_tick();
    };
    retry(&mut m);
    assert!(native.read(&f.platform).unwrap() == c);
    assert_eq!(m.db.automation.latches["c"].kind, LatchKind::Reset);
    // The next try finds the episode as it was: no second card.
    retry(&mut m);
    assert!(m.reset_job.is_none());
    assert_eq!(CLAIMS.load(Ordering::SeqCst), 1);
    drop(locks);
    retry(&mut m);
    assert!(native.read(&f.platform).unwrap() == d);
    assert_eq!(m.db.automation.latches["c"].kind, LatchKind::Switch);
}

// The real shape of November 2026: the Fable week is a model-scoped weekly limit.
fn fable_usage(week_used: u64, fable_used: u64) -> Value {
    let mut usage = claude_usage(week_used);
    usage["limits"] = json!([{"group":"weekly","percent":fable_used,"resets_at":"2099-01-03T00:00:00Z",
        "scope":{"model":{"display_name":"Fable"}}}]);
    usage
}
fn fable_spent(_: &str, _: Option<&str>, body: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    assert!(body.is_none(), "quota polling must never claim");
    Ok((200, fable_usage(40, 98)))
}
fn fable_also_spent(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    Ok((200, fable_usage(10, 99)))
}
fn fable_left(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    Ok((200, fable_usage(10, 50)))
}

#[test]
fn the_fable_week_moves_the_claude_login_only_while_claude_code_uses_fable() {
    fn no_claim(
        _: &crate::claude_resets::Access,
        _: &crate::claude_resets::Request,
    ) -> Result<(u16, Value)> {
        panic!("the Fable line must never spend a reset card")
    }
    let f = Fixture::new();
    let mut m = f.manager();
    let native = f.native();
    let mut bundles = vec![];
    for id in ["c", "d", "e"] {
        let mut bundle = claude(id, &format!("SYNTHETIC_REFRESH_{id}"));
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
        f.platform.vault_write(id, &bundle.encoded()).unwrap();
        m.db.accounts.push(account(id, &bundle, id == "c"));
        bundles.push(bundle);
    }
    native.initialize(&f.platform, &bundles[0]).unwrap();
    m.native_override = Some(native.clone());
    m.client_running = |_| true;
    m.desktop.connected = false;
    m.claude_reset_transport = Some(no_claim);
    m.save().unwrap();
    let transports: [crate::maintenance::Transport; 3] = [fable_spent, fable_also_spent, fable_left];
    let load = |m: &mut Accounts| {
        for ((id, bundle), transport) in ["c", "d", "e"].iter().zip(&bundles).zip(transports) {
            m.quota.claude_transport = Some(transport);
            m.quota.start_claude(id, crate::quota::ClaudeAccess::from_bundle(bundle), None, now());
            m.quota.stop(now());
        }
    };
    load(&mut m);
    assert_eq!(m.quota.fable_remaining("c", now()), Some(2.0));
    assert_eq!(m.quota.fable_remaining("e", now()), Some(50.0));
    // c resets first: a card is usable, its main quota is 60% left, its Fable week 2%.
    m.configure_strategy(
        Config {
            enabled: crate::automation::Enabled::both(true),
            accounts: vec![
                rule("c", Order::ResetFirst, 3),
                rule("d", Order::SwitchOnly, 3),
                rule("e", Order::SwitchOnly, 3),
            ],
        },
        true,
    )
    .unwrap();
    let tick = |m: &mut Accounts| {
        m.automation.next_check = 0;
        m.automation_tick();
    };
    // No session has named Fable yet, then only Opus: the Fable week counts for nothing.
    tick(&mut m);
    assert!(native.read(&f.platform).unwrap() == bundles[0]);
    assert!(m.automation.account_messages["c"].contains("额度充足"));
    let report = |model: &str| crate::claude_mod::Report {
        limited: false,
        windows: vec![],
        model: Some(model.into()),
    };
    m.mod_report(report("claude-opus-5-5"));
    assert!(m.claude_mod.fable_at.is_none() && m.claude_mod.last_query == 0);
    tick(&mut m);
    assert!(native.read(&f.platform).unwrap() == bundles[0]);
    // A reset-only rule never moves the login for Fable, and Fable never spends its card.
    m.db.automation.config.accounts[0].order = Order::ResetOnly;
    m.mod_report(report("claude-fable-5-2"));
    let asked = m.claude_mod.last_query;
    assert!(m.claude_mod.fable_at.is_some() && asked == 0, "a reset-only rule has nothing to look at");
    tick(&mut m);
    assert!(native.read(&f.platform).unwrap() == bundles[0]);
    assert!(m.automation.account_messages["c"].contains("只重置"));
    // Fable use that has gone quiet for over ten minutes no longer counts.
    m.db.automation.config.accounts[0].order = Order::ResetFirst;
    m.claude_mod.fable_at = Some(now() - crate::claude_mod::FABLE_RECENT - 1);
    tick(&mut m);
    assert!(native.read(&f.platform).unwrap() == bundles[0]);
    assert!(m.automation.account_messages["c"].contains("额度充足"));
    // A session starts on Fable again: the GET comes forward once, and the next check moves the
    // login past d (its Fable week is under its own line) to e, spending no card.
    m.mod_report(report("fable"));
    let asked = m.claude_mod.last_query;
    assert!(asked > 0);
    m.mod_report(report("claude-fable-5-2"));
    assert_eq!(m.claude_mod.last_query, asked, "Fable use already known brings nothing forward");
    load(&mut m);
    tick(&mut m);
    assert!(native.read(&f.platform).unwrap() == bundles[2]);
    assert!(m.db.accounts[2].native && !m.db.accounts[0].native);
    assert!(m.db.reset_attempts.is_empty() && m.reset_job.is_none());
    assert_eq!(m.db.automation.latches["c"].kind, LatchKind::Switch);
    assert!(m.automation.account_messages["c"].contains("Fable 额度到了见底线"));
    assert!(m.automation.account_messages["c"].contains("30 秒内"));
    // c's main quota is above the line, so the next reading ends its episode; with Fable still in
    // use it is no target for e either way.
    load(&mut m);
    tick(&mut m);
    assert!(!m.db.automation.latches.contains_key("c"));
    assert!(native.read(&f.platform).unwrap() == bundles[2]);
    // With main quota under the line, Fable in use rules out d and c; without it d is next.
    let depleted = crate::automation::Observation {
        remaining: 1.0,
        checked_at: now(),
        expires_at: now() + 3600,
    };
    assert_eq!(m.strategy_action(&m.db.accounts[2], &depleted), crate::automation::Action::None);
    assert!(m.automation.account_messages["e"].contains("额度充足"));
    m.claude_mod.fable_at = None;
    // Claude's queue follows the weeks by default. c's card lapses a day before the weeks reset, so
    // c comes first while its rule spends cards.
    assert_eq!(
        m.strategy_action(&m.db.accounts[2], &depleted),
        crate::automation::Action::Switch("c".into())
    );
    // Without the card d has more week to use before the same reset; in the person's order c leads.
    m.db.automation.config.accounts[0].order = Order::SwitchOnly;
    assert_eq!(
        m.strategy_action(&m.db.accounts[2], &depleted),
        crate::automation::Action::Switch("d".into())
    );
    m.auto_order_command("claude", "off").unwrap();
    assert_eq!(
        m.strategy_action(&m.db.accounts[2], &depleted),
        crate::automation::Action::Switch("c".into())
    );
}

#[test]
fn reset_of_the_signed_in_claude_account_is_announced_to_the_companion_mod() {
    let f = Fixture::new();
    let mut m = f.manager();
    let c = claude("c", "SYNTHETIC_REFRESH_C");
    m.db.accounts.push(account("c", &c, true));
    for (request_id, outcome) in [
        ("r1", crate::resets::Outcome::NothingToReset),
        ("r2", crate::resets::Outcome::Reset),
    ] {
        m.db.reset_attempts.push(crate::resets::Attempt {
            account_id: "c".into(),
            owner: c.metadata().unwrap().owner,
            request_id: request_id.into(),
            credit_id: GRANT.into(),
            expires_at: None,
            created_at: now(),
            outcome: crate::resets::Outcome::Pending,
            executions: vec![],
        });
        m.reset_job = Some((request_id.into(), std::thread::spawn(move || outcome)));
        m.finish_reset();
        if outcome != crate::resets::Outcome::Reset {
            assert!(m.claude_mod.change.is_none());
        }
    }
    let change = m.claude_mod.change.clone().unwrap();
    assert_eq!(
        (change.kind, change.label),
        ("reset", m.db.accounts[0].label.clone())
    );
}

#[test]
fn a_credit_gone_before_the_post_leaves_the_episode_open_for_another() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static POSTS: AtomicUsize = AtomicUsize::new(0);
    fn credit2() -> Value {
        json!({"available_count":1,"credits":[{"id":"credit2","reset_type":"codex_rate_limits","status":"available","expires_at":"2099-01-01T00:00:00Z"}]})
    }
    // The chosen credit was used elsewhere; another one is still available.
    fn reset(_: &Access, r: &Request) -> Result<Response> {
        match r {
            Request::ResetCredits => Ok(Response {
                status: 200,
                retry_after: None,
                body: credit2(),
            }),
            Request::Consume { .. } => {
                POSTS.fetch_add(1, Ordering::SeqCst);
                Ok(Response {
                    status: 200,
                    retry_after: None,
                    body: json!({"code":"reset"}),
                })
            }
            Request::Usage => unreachable!(),
        }
    }
    fn low_with_credit2(_: &Access, r: &Request) -> Result<Response> {
        if let Request::ResetCredits = r {
            return Ok(Response {
                status: 200,
                retry_after: None,
                body: credit2(),
            });
        }
        Ok(response(r, 99))
    }
    POSTS.store(0, Ordering::SeqCst);
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::ResetOnly;
    m.desktop.connected = false;
    m.reset_transport = Some(reset);
    m.automation_tick();
    m.finish_reset();
    let first = m.db.reset_attempts.last().unwrap();
    assert_eq!(first.outcome, crate::resets::Outcome::NoCredit);
    assert_eq!(POSTS.load(Ordering::SeqCst), 0);
    // Nothing was spent, so the episode stays open, and a restart does not close it either.
    assert!(!m.db.automation.latches.contains_key("a"));
    assert!(!f.manager().db.automation.latches.contains_key("a"));
    quota(&mut m, "a", low_with_credit2, now());
    m.automation.retry_after.clear(); // the wait has passed
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_some());
    m.finish_reset();
    assert_eq!(POSTS.load(Ordering::SeqCst), 1);
    assert_eq!(m.db.reset_attempts.last().unwrap().credit_id, "credit2");
}

#[test]
fn a_claim_the_server_keeps_refusing_waits_longer_each_time() {
    use crate::claude_resets::{Access as ClaudeAccess, Request as ClaudeRequest};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static POSTS: AtomicUsize = AtomicUsize::new(0);
    fn claim(_: &ClaudeAccess, request: &ClaudeRequest) -> Result<(u16, Value)> {
        match request {
            ClaudeRequest::Status => Ok((200, claude_usage(101))),
            ClaudeRequest::Claim { .. } => {
                POSTS.fetch_add(1, Ordering::SeqCst);
                Ok((403, json!({"error":"forbidden"})))
            }
        }
    }
    POSTS.store(0, Ordering::SeqCst);
    let f = Fixture::new();
    let mut m = setup(&f);
    let c = claude_c(&f, &mut m);
    m.claude_reset_transport = Some(claim);
    let mut config = m.db.automation.config.clone();
    config.accounts[0].participate = false;
    config.accounts[1].participate = false;
    config.accounts.push(rule("c", Order::ResetOnly, 2));
    m.configure_strategy(config, true).unwrap();
    m.desktop.connected = false;
    let mut waits = vec![];
    for _ in 0..8 {
        claude_quota(&mut m, &c, claude_low);
        m.automation.retry_after.clear(); // the wait has passed
        m.automation.next_check = 0;
        m.automation_tick();
        if m.reset_job.is_some() {
            m.finish_reset();
        }
        waits.push(m.automation.retry_after["c"] - now());
    }
    assert_eq!(POSTS.load(Ordering::SeqCst), 8);
    assert!(waits.windows(2).all(|w| w[1] >= w[0]), "{waits:?}");
    assert!(waits[0] <= 60 && waits[7] >= 3600, "{waits:?}");
}

/// Usage `used`% with the one credit lapsing in `lead` seconds; a POST spends it.
fn lapsing(r: &Request, used: u64, lead: u64) -> Result<Response> {
    if let Request::Consume { .. } = r {
        return Ok(Response {
            status: 200,
            retry_after: None,
            body: json!({"code":"reset"}),
        });
    }
    let mut response = response(r, used);
    if let Request::ResetCredits = r {
        response.body["credits"][0]["expires_at"] =
            json!(super::desktop_boundary_tests::iso(now() + lead));
    }
    Ok(response)
}
fn lapsing_used(_: &Access, r: &Request) -> Result<Response> {
    lapsing(r, 10, 1200)
}
fn lapsing_untouched(_: &Access, r: &Request) -> Result<Response> {
    lapsing(r, 0, 1200)
}
fn lapsing_later(_: &Access, r: &Request) -> Result<Response> {
    lapsing(r, 10, 2400)
}
fn lapsing_low(_: &Access, r: &Request) -> Result<Response> {
    lapsing(r, 99, 1200)
}

#[test]
fn a_card_lapsing_within_30_minutes_is_spent_above_the_line_once_quota_is_used() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.reset_transport = Some(lapsing_used);
    let tick = |m: &mut Accounts, transport: Transport, order: Order| {
        quota(m, "a", transport, now());
        m.db.automation.config.accounts[0].order = order;
        m.automation.next_check = 0;
        m.automation_tick();
    };
    // Untouched windows have nothing to restore; more than 30 minutes left waits for the line;
    // a switch-only account never spends a card.
    tick(&mut m, lapsing_untouched, Order::ResetFirst);
    tick(&mut m, lapsing_later, Order::ResetFirst);
    tick(&mut m, lapsing_used, Order::SwitchOnly);
    assert!(m.reset_job.is_none() && m.db.reset_attempts.is_empty());
    assert!(m.automation.account_messages["a"].contains("额度充足"));
    // 90% left, far above the 2% line, and the card lapses in 20 minutes: spend it now.
    tick(&mut m, lapsing_used, Order::ResetFirst);
    assert!(m.reset_job.is_some());
    assert!(m.automation.job.is_none() && m.db.automation.run.is_none());
    assert!(m.automation.account_messages["a"].contains("30 分钟内到期"));
    let trigger = m.db.reset_attempts[0].executions[0]
        .trigger
        .clone()
        .unwrap();
    assert!(trigger.expiring && trigger.remaining_percent == 90.);
    m.finish_reset();
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::Reset
    );
    let history = m.reset_history(None, None, None).unwrap();
    assert_eq!(history["entries"][0]["trigger"]["expiring"], true);
    // The newer reading after the reset ends the latch without spending another card.
    tick(&mut m, high, Order::ResetFirst);
    assert!(m.reset_job.is_none() && m.db.reset_attempts.len() == 1);
    assert!(!m.db.automation.latches.contains_key("a"));
    // A line-triggered reset still records the line, not an expiry.
    tick(&mut m, low, Order::ResetFirst);
    m.finish_reset();
    let line = m.db.reset_attempts[1].executions[0]
        .trigger
        .clone()
        .unwrap();
    assert!(!line.expiring && line.remaining_percent == 1.);
}

#[test]
fn a_lapsing_card_still_serves_a_switched_away_account_without_ending_its_episode() {
    fn offline(_: &Access, r: &Request) -> Result<Response> {
        assert!(matches!(r, Request::ResetCredits));
        Err("synthetic offline before POST")
    }
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].order = Order::SwitchFirst;
    settle(&mut m);
    assert!(!m.db.accounts[0].native && m.db.accounts[1].native);
    let episode = m.db.automation.latches["a"].clone();
    assert_eq!(episode.kind, LatchKind::Switch);
    let tick = |m: &mut Accounts, transport: Transport| {
        quota(m, "a", transport, now());
        m.automation.retry_after.clear(); // any wait has passed
        m.automation.next_check = 0;
        m.automation_tick();
    };
    // Still depleted with a card lapsing in 20 minutes. Nothing sent keeps the switch latch and
    // waits before trying again.
    m.reset_transport = Some(offline);
    tick(&mut m, lapsing_low);
    m.finish_reset();
    assert_eq!(
        m.db.reset_attempts[0].outcome,
        crate::resets::Outcome::NotSent
    );
    assert_eq!(m.db.automation.latches["a"].request_id, episode.request_id);
    assert!(m.automation.retry_after["a"] > now());
    m.reset_transport = Some(lapsing_low);
    tick(&mut m, lapsing_low);
    m.finish_reset();
    let spent = &m.db.reset_attempts[1];
    assert_eq!(spent.outcome, crate::resets::Outcome::Reset);
    assert!(spent.executions[0].trigger.as_ref().unwrap().expiring);
    assert_eq!(m.db.automation.latches["a"].request_id, episode.request_id);
    assert_eq!(m.db.automation.latches["a"].kind, LatchKind::Switch);
    // Still depleted with only a distant card: the episode it was switched away in holds.
    tick(&mut m, low);
    assert!(m.reset_job.is_none() && m.db.reset_attempts.len() == 2);
    assert!(m.automation.account_messages["a"].contains("已换走"));
}

#[test]
fn a_claude_grant_lapsing_within_30_minutes_is_claimed_before_the_line() {
    use crate::claude_resets::{Access as ClaudeAccess, Request as ClaudeRequest};
    static CLAIMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    fn usage() -> Value {
        let mut usage = claude_usage(10);
        usage["cedar_ember"]["grants"][0]["ends_at"] =
            json!(super::desktop_boundary_tests::iso(now() + 1200));
        usage
    }
    fn lapsing(_: &str, _: Option<&str>, body: Option<&Value>, _: bool) -> Result<(u16, Value)> {
        assert!(body.is_none(), "quota polling must never claim");
        Ok((200, usage()))
    }
    fn claim(_: &ClaudeAccess, request: &ClaudeRequest) -> Result<(u16, Value)> {
        match request {
            ClaudeRequest::Status => Ok((200, usage())),
            ClaudeRequest::Claim { grant_id, .. } => {
                CLAIMS.lock().unwrap().push(grant_id.clone());
                Ok((200, json!({"result":"reset"})))
            }
        }
    }
    CLAIMS.lock().unwrap().clear();
    let f = Fixture::new();
    let mut m = setup(&f);
    let c = claude_c(&f, &mut m);
    m.claude_reset_transport = Some(claim);
    let mut config = m.db.automation.config.clone();
    config.accounts[0].participate = false;
    config.accounts[1].participate = false;
    config.accounts.push(rule("c", Order::SwitchFirst, 3));
    m.configure_strategy(config, true).unwrap();
    // 90% of the week left, far above the 3% line; the grant ends in 20 minutes.
    claude_quota(&mut m, &c, lapsing);
    m.automation_tick();
    assert!(m.reset_job.is_some());
    m.finish_reset();
    let attempt = m.db.reset_attempts.last().unwrap();
    assert_eq!(attempt.outcome, crate::resets::Outcome::Reset);
    assert!(attempt.executions[0].trigger.as_ref().unwrap().expiring);
    assert_eq!(*CLAIMS.lock().unwrap(), vec![GRANT.to_string()]);
    // The same grant far from its end waits for the line as before.
    claude_quota(&mut m, &c, claude_high);
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.reset_job.is_none());
    assert_eq!(CLAIMS.lock().unwrap().len(), 1);
}

#[test]
fn a_login_whose_reply_was_lost_is_finished_from_the_desktop_and_sessions_resume() {
    // 2026-11-28: Codex 26.11 replaces its main window when the account changes, so the bridge's
    // answer to a login that landed was lost. The relay stopped for checking at once, and the poll
    // that would have seen the new login does not run while a relay run exists.
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-after-login"), b"1").unwrap();
    settle(&mut m);
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Switching
    );
    assert!(m.db.accounts[0].native);
    super::desktop_boundary_tests::poll(&mut m);
    settle(&mut m);
    assert!(m.db.automation.run.is_none());
    assert!(m.db.accounts[1].native);
    assert_eq!(m.db.desktop.selected.as_deref(), Some("b"));
    assert!(m.db.automation.config.enabled.codex);
    let operations = fs::read_to_string(f.root.join("desktop-operations")).unwrap();
    assert_eq!(
        operations
            .lines()
            .filter(|op| *op != "poll")
            .collect::<Vec<_>>(),
        vec![
            "auto_prepare",
            "auto_pause",
            "auto_pause",
            "auto_verify",
            "apply",
            "bind",
            "auto_resume",
            "auto_resume",
            "auto_cancel"
        ]
    );
}
#[test]
fn a_run_stopped_for_checking_blocks_only_the_next_desktop_switch() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-after-login"), b"1").unwrap();
    settle(&mut m);
    m.automation.switch_until = Some(0);
    m.automation_tick();
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    // Quota, checks and renewals go on for every account while the person has not looked yet.
    assert!(m.quota_paused().is_none());
    assert!(m.request_quota(Some("a")).is_ok());
    assert_eq!(m.snapshot()["checks_blocked"], false);
    assert_eq!(m.snapshot()["busy"], false);
    assert!(m.ensure_idle().is_ok());
    assert!(m.request_desktop_switch("a").is_err());
    // The desktop is still polled: the login that landed is finished, so the page shows the target.
    super::desktop_boundary_tests::poll(&mut m);
    assert!(m.desktop.connected);
    assert!(m.db.accounts[1].native);
    assert_eq!(m.db.desktop.selected.as_deref(), Some("b"));
    assert_eq!(default_file_account(&m), "workspace-b");
    // Nothing is resumed: the run waits for the person.
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    assert!(
        !fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .contains("auto_resume")
    );
    m.forget_strategy(true).unwrap();
    assert!(m.db.automation.run.is_none());
}
fn default_file_account(m: &Accounts) -> String {
    let file = fs::read_to_string(m.sources.codex_home.join("auth.json")).unwrap();
    serde_json::from_str::<Value>(&file).unwrap()["tokens"]["account_id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_v8_database_keeps_its_one_relay_switch_for_both_tools() {
    for on in [true, false] {
        let f = Fixture::new();
        let m = setup(&f);
        let mut old = serde_json::to_value(&m.db).unwrap();
        old["version"] = json!(8);
        old["automation"]["config"]["enabled"] = json!(on);
        f.platform
            .save_db(&f.root.join("accounts.sqlite3"), &old)
            .unwrap();
        let migrated = f.manager();
        assert_eq!(migrated.db.version, 11);
        assert_eq!(migrated.db.automation.config.enabled, Enabled::both(on));
        assert_eq!(migrated.db.automation.config.accounts.len(), 2);
    }
    // Live IPC only takes the current shape.
    assert!(serde_json::from_value::<Config>(json!({"enabled": true, "accounts": []})).is_err());
}

/// Claude accounts c (signed in, at its line) and d (above it), switched in place as in
/// depleted_claude_switches_in_place_beside_running_clients.
fn claude_pair(f: &Fixture, m: &mut Accounts) {
    let native = f.native();
    let mut c = claude("c", "SYNTHETIC_REFRESH_C");
    let mut d = claude("d", "SYNTHETIC_REFRESH_D");
    for bundle in [&mut c, &mut d] {
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
    }
    native.initialize(&f.platform, &c).unwrap();
    f.platform.vault_write("c", &c.encoded()).unwrap();
    f.platform.vault_write("d", &d.encoded()).unwrap();
    m.native_override = Some(native);
    m.client_running = |_| true;
    m.db.accounts.push(account("c", &c, true));
    m.db.accounts.push(account("d", &d, false));
    m.save().unwrap();
    for (id, bundle, transport) in [("c", &c, claude_low as _), ("d", &d, claude_high as _)] {
        m.quota.claude_transport = Some(transport);
        m.quota.start_claude(
            id,
            crate::quota::ClaudeAccess::from_bundle(bundle),
            None,
            now(),
        );
        m.quota.stop(now());
    }
}
fn switch_only(ids: &[&str]) -> Vec<Rule> {
    ids.iter()
        .map(|id| rule(id, Order::SwitchOnly, 2))
        .collect()
}

#[test]
fn finished_claude_get_at_the_line_switches_in_the_same_tick() {
    fn at_line(_: &str, _: Option<&str>, body: Option<&Value>, _: bool) -> Result<(u16, Value)> {
        assert!(body.is_none());
        let mut usage = claude_usage(59);
        usage["five_hour"]["utilization"] = json!(98);
        Ok((200, usage))
    }
    let f = Fixture::new();
    let mut m = f.manager();
    claude_pair(&f, &mut m);
    m.finish_quota();
    m.configure_strategy(
        Config {
            enabled: Enabled {
                codex: false,
                claude: true,
            },
            accounts: switch_only(&["c", "d"]),
        },
        true,
    )
    .unwrap();
    let c = m.bundle(&m.db.accounts[0]).unwrap();
    claude_quota(&mut m, &c, claude_high);
    for a in &mut m.db.accounts {
        a.next_check = now() + 3600;
    }
    m.tick();
    let next = m.automation.next_check;
    assert!(next > now());
    assert_eq!(signed_in(&m, "claude"), "c");

    // A burst of hints can request the GET but cannot authorize a switch.
    for _ in 0..64 {
        m.mod_report(crate::claude_mod::Report {
            limited: true,
            windows: vec![],
            model: None,
        });
    }
    assert_eq!(m.automation.next_check, next);
    assert!(m.db.automation.latches.is_empty());
    m.quota.claude_transport = Some(at_line);
    m.quota.start_claude(
        "c",
        crate::quota::ClaudeAccess::from_bundle(&c),
        Some(2.),
        now(),
    );
    m.quota.wait();
    m.tick();
    assert_eq!(signed_in(&m, "claude"), "d");
    assert_eq!(m.db.automation.latches["c"].threshold, 2);
    assert_eq!(m.db.automation.latches.len(), 1);
    m.tick();
    assert_eq!(signed_in(&m, "claude"), "d");
    assert!(m.db.reset_attempts.is_empty());
}

#[test]
fn only_fresh_actionable_readings_bring_a_check_forward() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_pair(&f, &mut m);
    m.configure_strategy(
        Config {
            enabled: Enabled {
                codex: false,
                claude: true,
            },
            accounts: switch_only(&["c", "d"]),
        },
        true,
    )
    .unwrap();
    let at = now();
    m.automation.next_check = at + 5;
    // A standby can reset in place, but cannot switch away.
    m.quota.record_claude("d", None, 98., at);
    assert!(!m.quota_wakes_strategy(&m.db.accounts[1]));
    m.db.automation.config.accounts[1].order = Order::ResetOnly;
    assert!(m.quota_wakes_strategy(&m.db.accounts[1]));
    m.quota.record_claude("c", None, 100., at - 301);
    assert!(!m.quota_wakes_strategy(&m.db.accounts[0]));
    m.quota
        .record_reading("c", (97.9, None), (50., None), Some(98.), None, at);
    assert!(!m.quota_wakes_strategy(&m.db.accounts[0]));
    m.claude_mod.fable_at = Some(at);
    assert!(m.quota_wakes_strategy(&m.db.accounts[0]));
    // A manual login ignores its old line and returns at zero, including Fable in use.
    m.db.automation.config.accounts[0].participate = false;
    m.db.automation.manual_code = Some("c".into());
    assert!(!m.quota_wakes_strategy(&m.db.accounts[0]));
    m.quota.record_claude("c", None, 100., at);
    assert!(m.quota_wakes_strategy(&m.db.accounts[0]));
    m.db.automation.config.enabled.claude = false;
    assert!(!m.quota_wakes_strategy(&m.db.accounts[0]));
}

#[test]
fn only_matching_new_low_desktop_usage_wakes_the_relay() {
    let f = Fixture::new();
    let mut m = setup(&f);
    quota(&mut m, "a", high, now() - 2);
    m.finish_quota();
    let scheduled = now() + 5;
    m.automation.next_check = scheduled;
    let owner = "codex:a:workspace-a";
    let time = now();
    let event = |who: &str, left: f64, at: u64| {
        json!({
            "owner":who,
            "usageObservation":{"owner":who, "remaining":left, "checked_at":at, "expires_at":time+3600}
        })
    };
    for value in [
        event("codex:b:workspace-b", 0., time),
        event(owner, 0., time - 301),
        event(owner, 2.1, time),
    ] {
        m.observe_strategy_usage(&value);
        assert_eq!(m.automation.next_check, scheduled);
    }
    let at_line = event(owner, 2., time);
    m.observe_strategy_usage(&at_line);
    assert_eq!(m.automation.next_check, 0);
    m.automation.next_check = scheduled;
    m.observe_strategy_usage(&at_line);
    assert_eq!(m.automation.next_check, scheduled);
}

#[test]
fn each_tool_turns_its_relay_on_and_off_alone() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_pair(&f, &mut m);
    let only = |codex, claude| Config {
        enabled: Enabled { codex, claude },
        accounts: switch_only(&["c", "d"]),
    };
    // Codex's switch on, Claude's off: the Claude account at its line stays, unmarked and unread.
    m.configure_strategy(only(true, false), true).unwrap();
    assert!(m.strategy_snapshot()["next_claude"].is_null());
    m.automation_tick();
    assert_eq!(signed_in(&m, "claude"), "c");
    assert!(m.db.automation.latches.is_empty());
    assert!(!m.automation.account_messages.contains_key("c"));
    m.mod_report(crate::claude_mod::Report {
        limited: true,
        windows: vec![],
        model: None,
    });
    assert_eq!(m.claude_mod.last_query, 0, "readings only hurry a relay that is on");
    // Claude's on and Codex's off: Claude switches in place.
    m.configure_strategy(only(false, true), true).unwrap();
    assert_eq!(m.strategy_snapshot()["next_claude"], "d");
    m.automation_tick();
    assert_eq!(signed_in(&m, "claude"), "d");
    // Turning one off leaves the other as it was.
    m.configure_strategy(only(true, true), true).unwrap();
    assert!(m.stop_strategy("claude", false).is_err());
    m.stop_strategy("claude", true).unwrap();
    assert_eq!(
        m.db.automation.config.enabled,
        Enabled {
            codex: true,
            claude: false
        }
    );
    assert!(m.stop_strategy("pi", true).is_err());
}

#[test]
fn a_codex_run_waiting_to_be_checked_does_not_hold_back_claudes_relay() {
    let f = Fixture::new();
    let mut m = setup(&f);
    fs::write(f.root.join("fail-auto_prepare"), b"1").unwrap();
    settle(&mut m);
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    // The stopped run turns off Codex's switch only.
    assert_eq!(
        m.db.automation.config.enabled,
        Enabled {
            codex: false,
            claude: true
        }
    );
    claude_pair(&f, &mut m);
    let mut config = m.db.automation.config.clone();
    config.accounts.extend(switch_only(&["c", "d"]));
    m.configure_strategy(config.clone(), true).unwrap();
    m.automation_tick();
    assert_eq!(signed_in(&m, "claude"), "d");
    // Codex stays where it stopped, even with its switch turned back on: no new batch.
    config.enabled.codex = true;
    m.configure_strategy(config, true).unwrap();
    m.automation_tick();
    assert_eq!(
        m.db.automation.run.as_ref().unwrap().phase,
        Phase::Attention
    );
    assert_eq!(signed_in(&m, "codex"), "a");
    assert_eq!(
        fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        vec!["auto_prepare"]
    );
    // Turning Claude's off does not cancel the Codex run.
    m.stop_strategy("claude", true).unwrap();
    assert!(!m.db.automation.run.as_ref().unwrap().cancel_requested);
}

#[test]
fn the_queue_is_called_depleted_only_when_fresh_readings_put_every_candidate_at_its_line() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_pair(&f, &mut m);
    m.configure_strategy(
        Config {
            enabled: Enabled::both(true),
            accounts: switch_only(&["c", "d"]),
        },
        true,
    )
    .unwrap();
    let told = |m: &Accounts| {
        let strategy = m.strategy_snapshot();
        (
            strategy["next_claude"].clone(),
            strategy["depleted_claude"].clone(),
        )
    };
    // d is above its line: it is next, and nothing is depleted.
    assert_eq!(told(&m), (json!("d"), json!(false)));
    // A fresh reading puts d at its line too.
    m.quota.record_claude("d", None, 99.0, now());
    assert_eq!(told(&m), (Value::Null, json!(true)));
    assert_eq!(m.strategy_snapshot()["depleted_codex"], false);
    // The same reading once it is too old to go by: not known, so not said.
    m.quota.record_claude("d", None, 99.0, now() - 301);
    assert_eq!(told(&m), (Value::Null, json!(false)));
    // An account that needs signing in again is no candidate, at its line or not.
    m.quota.record_claude("d", None, 99.0, now());
    m.db.accounts[1].state = "reauth".into();
    assert_eq!(told(&m), (Value::Null, json!(false)));
    m.db.accounts[1].state = "saved".into();
    assert_eq!(told(&m), (Value::Null, json!(true)));
    // Nothing is said about a relay that is off, or an account that only resets.
    m.db.automation.config.accounts[0].order = Order::ResetOnly;
    assert_eq!(told(&m), (Value::Null, json!(false)));
    m.db.automation.config.accounts[0].order = Order::SwitchOnly;
    m.db.automation.config.enabled.claude = false;
    assert_eq!(told(&m), (Value::Null, json!(false)));
    m.db.automation.config.enabled.claude = true;
    // While Fable is in use, a Fable week at the line counts as the main quota does.
    m.quota
        .record_reading("d", (0.0, None), (10.0, None), Some(99.0), None, now());
    assert_eq!(told(&m), (json!("d"), json!(false)));
    m.claude_mod.fable_at = Some(now());
    assert_eq!(told(&m), (Value::Null, json!(true)));
}

#[test]
fn a_switch_that_is_blocked_is_not_called_a_depleted_queue() {
    let f = Fixture::new();
    let mut m = setup(&f);
    quota(&mut m, "b", low, now());
    let strategy = m.strategy_snapshot();
    assert!(strategy["next_codex"].is_null());
    assert_eq!(strategy["depleted_codex"], true);
    // Codex 桌面 is gone: no switch can happen, whatever the queue has left.
    m.desktop.connected = false;
    assert_eq!(m.strategy_snapshot()["depleted_codex"], false);
}

fn relay_leave_prompt(f: &Fixture) -> (Accounts, String) {
    let mut m = setup(f);
    quota(&mut m, "b", low, now());
    let reply = m.leave_relay("a", None, false).unwrap();
    let token = reply["relay_leave"]["token"].as_str().unwrap().to_string();
    settle(&mut m);
    let prompt = m.leave_relay("a", Some(&token), false).unwrap();
    assert_eq!(prompt["relay_leave"]["state"], "confirm");
    assert_eq!(prompt["relay_leave"]["count"], 2);
    assert!(m.rule("a").unwrap().participate);
    assert_eq!(
        fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["auto_prepare", "auto_cancel"]
    );
    (m, token)
}

#[test]
fn relay_leave_stops_only_confirmed_turns_without_resume_or_logout() {
    let f = Fixture::new();
    let (mut m, token) = relay_leave_prompt(&f);
    assert!(m.leave_relay("a", Some("invalid"), true).is_err());
    m.leave_relay("a", Some(&token), true).unwrap();
    settle(&mut m);
    assert!(m.db.automation.run.is_none());
    assert_eq!(signed_in(&m, "codex"), "a");
    assert!(!m.rule("a").unwrap().participate);
    let calls = fs::read_to_string(f.root.join("desktop-operations")).unwrap();
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        [
            "auto_prepare",
            "auto_cancel",
            "auto_prepare",
            "auto_pause",
            "auto_pause",
            "auto_verify",
            "auto_cancel"
        ]
    );
}

#[test]
fn relay_leave_new_turn_invalidates_old_consent() {
    let f = Fixture::new();
    let (mut m, token) = relay_leave_prompt(&f);
    fs::write(f.root.join("new-turn"), b"1").unwrap();
    m.leave_relay("a", Some(&token), true).unwrap();
    settle(&mut m);
    assert!(m.rule("a").unwrap().participate);
    assert!(
        !fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .contains("auto_pause")
    );
}

#[test]
fn relay_leave_partial_stop_keeps_membership_and_does_not_restart_the_first_turn() {
    let f = Fixture::new();
    let (mut m, token) = relay_leave_prompt(&f);
    fs::write(f.root.join("fail-second-stop"), b"1").unwrap();
    m.leave_relay("a", Some(&token), true).unwrap();
    settle(&mut m);
    let run = m.db.automation.run.as_ref().unwrap();
    assert_eq!(run.phase, Phase::Attention);
    assert_eq!(run.tasks[0].state, "paused");
    assert_eq!(run.tasks[1].state, "interrupt_sent");
    assert!(m.rule("a").unwrap().participate);
    assert_eq!(signed_in(&m, "codex"), "a");
    let calls = fs::read_to_string(f.root.join("desktop-operations")).unwrap();
    assert!(!calls.contains("auto_resume"));
    assert!(!calls.contains("apply"));
}

#[test]
fn relay_leave_target_depleted_before_first_pause_keeps_both_accounts() {
    let f = Fixture::new();
    let mut m = setup(&f);
    quota(&mut m, "a", high, now());
    m.leave_relay("a", None, false).unwrap();
    quota(&mut m, "b", low, now());
    settle(&mut m);
    assert!(m.rule("a").unwrap().participate);
    assert!(m.rule("b").unwrap().participate);
    assert_eq!(signed_in(&m, "codex"), "a");
    let calls = fs::read_to_string(f.root.join("desktop-operations")).unwrap();
    assert!(!calls.contains("auto_pause"));
}

#[test]
fn relay_leave_recovered_target_during_confirmation_uses_normal_pause_and_resume() {
    let f = Fixture::new();
    let (mut m, token) = relay_leave_prompt(&f);
    quota(&mut m, "b", high, now());
    assert_eq!(
        m.leave_relay("a", Some(&token), true).unwrap()["relay_leave"]["state"],
        "switching"
    );
    assert!(m.rule("a").unwrap().participate);
    settle(&mut m);
    assert_eq!(signed_in(&m, "codex"), "b");
    assert!(!m.rule("a").unwrap().participate);
    assert!(
        fs::read_to_string(f.root.join("desktop-operations"))
            .unwrap()
            .contains("auto_resume")
    );
}

#[test]
fn relay_leave_idle_codex_needs_no_confirmation() {
    let f = Fixture::new();
    let mut m = setup(&f);
    quota(&mut m, "b", low, now());
    fs::write(f.root.join("no-tasks"), b"1").unwrap();
    let result = m.leave_relay("a", None, false).unwrap();
    settle(&mut m);
    let reply = m
        .leave_relay("a", result["relay_leave"]["token"].as_str(), false)
        .unwrap();
    assert_eq!(reply["relay_leave"]["state"], "retained");
    assert!(!m.rule("a").unwrap().participate);
    assert_eq!(signed_in(&m, "codex"), "a");
}
