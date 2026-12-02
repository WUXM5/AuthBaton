//! Background work and the way to each provider's servers (the user, 11-29: after a restart
//! AuthBaton often starts before the proxy app). Synthetic probes only; nothing here reaches the
//! network.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn offline(
    _: &crate::codex_api::Access,
    _: &crate::codex_api::Request,
) -> Result<crate::codex_api::Response> {
    Err("synthetic offline")
}

static CLAUDE_USAGE_CALLS: AtomicUsize = AtomicUsize::new(0);
fn claude_usage(url: &str, _: Option<&str>, body: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    assert_eq!(url, crate::claude_resets::USAGE_URL);
    assert!(body.is_none());
    CLAUDE_USAGE_CALLS.fetch_add(1, Ordering::SeqCst);
    Ok((
        200,
        json!({"five_hour":{"utilization":20},"seven_day":{"utilization":30}}),
    ))
}

/// Probes reach Anthropic; chatgpt.com only once the returned switch is on.
fn without_a_way_to_codex(manager: &mut Accounts) -> Arc<AtomicBool> {
    let open = Arc::new(AtomicBool::new(false));
    let reach = open.clone();
    manager.netwatch = crate::network_watch::Runtime::with(
        Arc::new(|| None),
        Arc::new(move |url| url.contains("anthropic") || reach.load(Ordering::SeqCst)),
    );
    open
}

/// A failed background request and a failed probe: `provider` is down.
fn cut_off(manager: &mut Accounts, provider: &str) {
    manager.netwatch.suspect(provider, now());
    manager.netwatch.wait();
    manager.tick();
    assert!(manager.netwatch.down(provider));
}

fn add(fixture: &Fixture, manager: &mut Accounts, id: &str, automatic: bool) {
    let bundle = codex_bundle();
    fixture.platform.vault_write(id, &bundle.encoded()).unwrap();
    let mut a = account(id, &bundle, false);
    a.automatic = automatic;
    manager.db.accounts.push(a);
}

fn add_claude(fixture: &Fixture, manager: &mut Accounts, id: &str) {
    let mut bundle = claude(id, "SYNTHETIC_REFRESH");
    bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
    fixture.platform.vault_write(id, &bundle.encoded()).unwrap();
    let mut a = account(id, &bundle, false);
    // No real Claude check runs here.
    a.automatic = false;
    manager.db.accounts.push(a);
}

fn next_update(manager: &Accounts, id: &str) -> u64 {
    serde_json::to_value(manager.quota.snapshot(id, now(), true)).unwrap()["next_update"]
        .as_u64()
        .unwrap()
}

#[test]
fn without_a_way_to_codex_its_background_checks_and_quota_wait_and_what_a_person_asks_for_goes() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    without_a_way_to_codex(&mut manager);
    manager.codex = Some(fixture.codex(false));
    manager.quota.transport = Some(offline);
    add(&fixture, &mut manager, "a", false);
    // A background query fails and the probe finds no way to chatgpt.com.
    manager.quota_tick();
    assert!(manager.quota.is_running("a"));
    manager.quota.wait();
    manager.quota_tick();
    assert!(manager.netwatch.probing("codex"));
    manager.netwatch.wait();
    manager.tick();
    assert!(manager.netwatch.down("codex") && !manager.netwatch.down("claude"));
    // Due work waits: a renewal check and a first quota query.
    add(&fixture, &mut manager, "b", true);
    manager.last_scan = 0;
    manager.tick();
    assert!(
        manager.job.is_none(),
        "no background check without a way out"
    );
    assert!(
        !manager.quota.is_running("b"),
        "no background quota without a way out"
    );
    // What a person asks for still goes, and reports its own failure.
    manager.request_quota(Some("b")).unwrap();
    manager.quota_tick();
    assert!(manager.quota.is_running("b"));
    manager.quota.wait();
    manager.quota_tick();
    assert!(
        !manager.netwatch.probing("codex"),
        "one probe a minute, not one per failure"
    );
    manager.check("b", true).unwrap();
    assert!(manager.job.is_some());
    finish_account_job(&mut manager);
}

#[test]
fn a_way_cut_off_to_codex_leaves_claude_background_work_going() {
    // The proxy's OpenAI route is down, Anthropic's works.
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    without_a_way_to_codex(&mut manager);
    manager.quota.transport = Some(offline);
    manager.quota.claude_transport = Some(claude_usage);
    add(&fixture, &mut manager, "x", false);
    manager.quota_tick();
    manager.quota.wait();
    manager.quota_tick();
    manager.netwatch.wait();
    manager.tick();
    assert!(manager.netwatch.down("codex"));
    // A Claude account due for its first query is queried in the background.
    add_claude(&fixture, &mut manager, "c");
    CLAUDE_USAGE_CALLS.store(0, Ordering::SeqCst);
    manager.quota_tick();
    assert!(manager.quota.is_running("c"));
    manager.quota.wait();
    manager.quota_tick();
    assert_eq!(CLAUDE_USAGE_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(manager.snapshot()["accounts"][1]["usage"]["state"], "ready");
    assert!(manager.netwatch.down("codex") && !manager.netwatch.down("claude"));
}

#[test]
fn a_request_that_gets_through_ends_the_wait_and_what_waited_goes() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    without_a_way_to_codex(&mut manager);
    manager.codex = Some(fixture.codex(false));
    add(&fixture, &mut manager, "a", false);
    add(&fixture, &mut manager, "r", true);
    {
        let r = &mut manager.db.accounts[1];
        r.state = "retry".into();
        r.failures = 4;
        r.next_check = now() + 3600;
    }
    cut_off(&mut manager, "codex");
    // A person's check gets an answer, though the probe would still fail (a slow way out).
    manager.check("a", true).unwrap();
    finish_account_job(&mut manager);
    assert_eq!(manager.db.accounts[0].state, "healthy");
    assert!(!manager.netwatch.down("codex"));
    // The next tick lets what waited go: the hour's back-off is gone.
    manager.tick();
    let r = &manager.db.accounts[1];
    assert!(
        r.failures == 0 && r.next_check <= now(),
        "{} {}",
        r.failures,
        r.next_check
    );
    if manager.job.is_some() {
        finish_account_job(&mut manager);
    }
}

#[test]
fn when_the_way_to_codex_is_back_its_failed_renewals_and_quota_go_again_without_their_back_off() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    manager.quota.transport = Some(offline);
    add(&fixture, &mut manager, "a", true);
    add(&fixture, &mut manager, "b", true);
    add(&fixture, &mut manager, "l", true);
    add_claude(&fixture, &mut manager, "c");
    manager.db.accounts[0].failures = 4;
    manager.db.accounts[0].state = "retry".into();
    manager.db.accounts[0].next_check = now() + 3600;
    let b_due = now() + 1800;
    manager.db.accounts[1].next_check = b_due;
    // Failures with an answer, and another provider's, keep their schedule.
    let later = now() + 1700;
    for (index, state) in [(2, "limited"), (3, "retry")] {
        let a = &mut manager.db.accounts[index];
        a.state = state.into();
        a.failures = 4;
        a.next_check = later;
    }
    manager.quota_tick();
    assert!(manager.quota.is_running("a"));
    manager.quota.wait();
    manager.quota.stop(now());
    let attempted = manager.quota.attempted("a").unwrap();
    assert!(next_update(&manager, "a") >= attempted + 300);
    manager.network_back("codex");
    let a = &manager.db.accounts[0];
    assert!(
        a.failures == 0 && a.next_check <= now(),
        "the hour's back-off is gone"
    );
    assert_eq!(
        manager.db.accounts[1].next_check, b_due,
        "a healthy account keeps its schedule"
    );
    for index in [2, 3] {
        let a = &manager.db.accounts[index];
        assert_eq!((a.failures, a.next_check), (4, later), "{}", a.id);
    }
    // Not within 30 seconds of the last attempt: the usage endpoint's limit.
    assert_eq!(next_update(&manager, "a"), now().max(attempted + 30));
}

#[test]
fn a_check_that_renews_a_login_has_its_quota_asked_again_at_once() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    manager.codex = Some(fixture.codex(false));
    manager.quota.transport = Some(offline);
    add(&fixture, &mut manager, "a", false);
    manager.quota_tick();
    manager.quota.wait();
    manager.quota.stop(now());
    let attempted = manager.quota.attempted("a").unwrap();
    assert!(next_update(&manager, "a") >= attempted + 300);
    manager.check("a", true).unwrap();
    finish_account_job(&mut manager);
    assert_eq!(manager.db.accounts[0].state, "healthy");
    let next = next_update(&manager, "a");
    assert!(next >= attempted + 30 && next <= now().max(attempted + 30));
}

#[test]
fn a_background_check_the_network_may_explain_has_its_providers_way_probed() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    without_a_way_to_codex(&mut manager);
    manager.codex = Some(fixture.codex(false));
    add(&fixture, &mut manager, "a", true);
    fs::write(fixture.root.join("quota-outage"), b"synthetic").unwrap();
    manager.last_scan = 0;
    manager.tick();
    assert!(manager.job.is_some());
    finish_account_job(&mut manager);
    assert_eq!(manager.db.accounts[0].state, "retry");
    assert!(manager.netwatch.probing("codex") && !manager.netwatch.probing("claude"));
    manager.netwatch.wait();
    manager.tick();
    assert!(manager.netwatch.down("codex") && !manager.netwatch.down("claude"));
}

#[test]
fn a_quota_query_that_gets_through_ends_the_wait() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    manager.quota.claude_transport = Some(claude_usage);
    manager.netwatch = crate::network_watch::Runtime::with(Arc::new(|| None), Arc::new(|_| false));
    add_claude(&fixture, &mut manager, "c");
    cut_off(&mut manager, "claude");
    manager.request_quota(Some("c")).unwrap();
    manager.quota_tick();
    manager.quota.wait();
    manager.quota_tick();
    assert!(!manager.netwatch.down("claude"));
}

#[test]
fn without_a_way_out_a_held_renewal_is_still_written_back() {
    let fixture = Fixture::new();
    let mut manager = fixture.manager();
    let old = claude("a", "SYNTHETIC_OLD_REFRESH");
    let next = claude("a", "SYNTHETIC_PENDING_REFRESH");
    fixture.platform.vault_write("a", &old.encoded()).unwrap();
    manager.db.accounts.push(account("a", &old, false));
    hold_unsaved(&mut manager, &old, &next);
    manager.netwatch = crate::network_watch::Runtime::with(Arc::new(|| None), Arc::new(|_| false));
    cut_off(&mut manager, "claude");
    manager.db.accounts[0].next_check = 0;
    manager.last_scan = 0;
    manager.tick();
    assert_eq!(fixture.platform.vault_read("a").unwrap(), next.encoded());
}
