//! Synthetic balances, reset cards and desktop events; no live requests.
use super::*;
use crate::automation::Action;

fn with_balance(_: &Access, request: &Request) -> Result<Response> {
    let mut data = response(request, 100);
    if matches!(request, Request::Usage) {
        data.body = json!({
            "rate_limit":{"primary_window":{"used_percent":100, "reset_at":now()+3600,
                "limit_window_seconds":604800}, "limit_reached":true},
            "credits":{"has_credits":true,"unlimited":false,"balance":"12345.0000000000",
                "private_field":"private-credit-detail"}
        });
    }
    Ok(data)
}

fn event(m: &mut Accounts, owner: &str, funds: Value, left: f64) {
    let mut data = crate::quota::CreditReadings::default();
    data.observe(&funds, now());
    m.observe_strategy_usage(&json!({"owner":owner, "creditObservation":data,
        "usageObservation":{"owner":owner,"remaining":left,"checked_at":now(),"expires_at":now()+3600}}));
}

fn decision(m: &Accounts) -> Action {
    let a = &m.db.accounts[0];
    m.strategy_action(a, &m.strategy_observation(a).unwrap())
}

#[test]
fn current_credits_keep_turns_running_until_the_balance_is_spent() {
    let f = Fixture::new();
    let mut m = setup(&f);
    quota(&mut m, "a", with_balance, now() - 2);
    let snapshot = m.snapshot();
    let usage = &snapshot["accounts"][0]["usage"];
    assert_eq!(usage["windows"].as_array().unwrap().len(), 1);
    assert_eq!(usage["reset_credits"]["available_count"], 2);
    assert_eq!(
        usage["codex_credits"],
        json!({"balance":"12345","unlimited":false,
        "state":"available","subscription_exhausted":true})
    );
    assert!(!snapshot.to_string().contains("private-credit-detail"));
    assert_eq!(decision(&m), Action::Switch("b".into()));
    let mut config = m.db.automation.config.clone();
    config.accounts[0].prefer_credits = true;
    config.accounts[0].order = Order::SwitchFirst;
    config.accounts[0].below = 4;
    m.configure_strategy(config, true).unwrap();
    assert!(f.manager().rule("a").unwrap().prefer_credits);
    let owner = "codex:a:workspace-a";
    for left in [4., 0.] {
        event(&mut m, owner, json!({}), left);
        m.automation.next_check = 0;
        m.automation_tick();
        assert!(m.db.automation.run.is_none() && m.reset_job.is_none());
        assert!(m.db.automation.latches.is_empty() && m.db.reset_attempts.is_empty());
        assert!(!f.root.join("desktop-operations").exists());
        let view = m.snapshot();
        assert_eq!(
            view["accounts"][0]["usage"]["codex_credits"]["subscription_exhausted"],
            left == 0.
        );
        assert!(view["strategy"]["next_codex"].is_null());
        assert_eq!(view["strategy"]["depleted_codex"], false);
        assert!(m.automation.account_messages["a"].contains("积分"));
    }
    let empty = json!({"credits":{"hasCredits":false,"unlimited":false,"balance":"0.000"}});
    event(&mut m, "codex:b:workspace-b", empty.clone(), 0.);
    assert_eq!(decision(&m), Action::None);
    event(&mut m, owner, empty, 0.);
    assert_eq!(decision(&m), Action::Switch("b".into()));
    assert_eq!(m.strategy_snapshot()["next_codex"], "b");
    m.automation.next_check = 0;
    settle(&mut m);
    assert_eq!(signed_in(&m, "codex"), "b");
    assert!(m.db.reset_attempts.is_empty());
}

#[test]
fn balance_never_promotes_a_standby_or_overrides_reset_first_or_expiry() {
    let f = Fixture::new();
    let mut m = setup(&f);
    quota(&mut m, "a", with_balance, now() - 2);
    quota(&mut m, "b", with_balance, now() - 2);
    m.db.automation.config.accounts[1].prefer_credits = true;
    assert_eq!(m.strategy_snapshot()["depleted_codex"], true);
    assert_eq!(decision(&m), Action::None);
    m.db.automation.config.accounts[0].prefer_credits = true;
    assert_eq!(m.strategy_snapshot()["depleted_codex"], false);
    for order in [Order::SwitchFirst, Order::SwitchOnly] {
        m.db.automation.config.accounts[0].order = order;
        assert_eq!(decision(&m), Action::None);
    }
    for order in [Order::ResetFirst, Order::ResetOnly] {
        m.db.automation.config.accounts[0].order = order;
        assert_eq!(decision(&m), Action::Reset("credit".into()));
    }
    m.db.automation.config.accounts[0].order = Order::SwitchFirst;
    quota(&mut m, "a", lapsing_low, now() - 1);
    event(
        &mut m,
        "codex:a:workspace-a",
        json!({"credits":{"hasCredits":true,"unlimited":false,"balance":"5"}}),
        1.,
    );
    m.reset_transport = Some(lapsing_used);
    m.automation_tick();
    assert!(m.reset_job.is_some());
    assert!(
        m.db.reset_attempts[0].executions[0]
            .trigger
            .as_ref()
            .unwrap()
            .expiring
    );
    m.finish_reset();
}

#[test]
fn missing_balance_waits_for_one_success_then_uses_the_original_rule() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].prefer_credits = true;
    m.automation_tick();
    assert!(m.db.automation.run.is_none() && m.reset_job.is_none());
    assert!(m.automation.account_messages["a"].contains("确认积分"));
    assert!(!m.quota.due("a", now()));
    assert!(m.quota.due("a", now() + 31));
    quota(&mut m, "a", low, now());
    assert_eq!(decision(&m), Action::Switch("b".into()));
    assert!(m.snapshot()["accounts"][0]["usage"]["codex_credits"].is_null());
}

#[test]
fn recovered_windows_restrictions_and_relay_off_win_over_the_balance() {
    let f = Fixture::new();
    let mut m = setup(&f);
    m.db.automation.config.accounts[0].prefer_credits = true;
    quota(&mut m, "a", with_balance, now() - 2);
    let owner = "codex:a:workspace-a";
    event(&mut m, owner, json!({}), 100.);
    assert_eq!(
        m.snapshot()["accounts"][0]["usage"]["codex_credits"]["subscription_exhausted"],
        false
    );
    assert_eq!(decision(&m), Action::None);
    event(&mut m, owner, json!({"spendControlReached":true}), 0.);
    assert_eq!(decision(&m), Action::Switch("b".into()));
    assert_eq!(
        m.snapshot()["accounts"][0]["usage"]["codex_credits"]["state"],
        "restricted"
    );
    m.stop_strategy("codex", true).unwrap();
    m.automation_tick();
    assert!(m.db.automation.run.is_none() && m.reset_job.is_none());
    assert!(m.strategy_snapshot()["next_codex"].is_null());
}
