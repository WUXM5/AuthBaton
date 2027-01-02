//! Auto order (12-01): the queue's ranking in the relay, switching back and each of its thresholds,
//! the person's hold, the weekly card kept, Codex switching back without pausing, the v10
//! migration and the burn kept across restarts. Synthetic accounts and readings only.
use super::*;
use crate::automation::{Config, Enabled, Order, Rule};

const H: u64 = 3600;

/// Claude accounts, the first signed in; each in the organization given.
fn claude_accounts(f: &Fixture, m: &mut Accounts, ids: &[(&str, &str)]) {
    let native = f.native();
    let mut first = None;
    for (index, (id, org)) in ids.iter().enumerate() {
        let mut bundle = claude(id, &format!("SYNTHETIC_REFRESH_{id}"));
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
        bundle.identity["organizationUuid"] = json!(org);
        f.platform.vault_write(id, &bundle.encoded()).unwrap();
        m.db.accounts.push(account(id, &bundle, index == 0));
        first.get_or_insert(bundle);
    }
    native
        .initialize(&f.platform, first.as_ref().unwrap())
        .unwrap();
    m.native_override = Some(native);
    m.client_running = |_| true;
    m.save().unwrap();
}
fn rules(ids: &[(&str, Order)]) -> Vec<Rule> {
    ids.iter().map(|(id, order)| rule(id, *order, 3)).collect()
}
fn relay(m: &mut Accounts, codex: bool, claude: bool, accounts: Vec<Rule>) {
    m.configure_strategy(
        Config {
            enabled: Enabled { codex, claude },
            accounts,
        },
        true,
    )
    .unwrap();
}
/// A reading taken now: (used percent, hours to reset) of the five-hour and the seven-day window.
fn read(m: &mut Accounts, id: &str, five: (f64, Option<u64>), week: (f64, Option<u64>)) {
    let at = |h: Option<u64>| h.map(|h| now() + h * H);
    m.quota.record_reading(
        id,
        (five.0, at(five.1)),
        (week.0, at(week.1)),
        None,
        None,
        now(),
    );
}
fn tick(m: &mut Accounts) {
    m.automation.next_check = 0;
    m.automation.placed_at = 0;
    m.automation_tick();
}
fn queue(m: &Accounts, provider: &str) -> Value {
    m.strategy_snapshot()["queue"][provider].clone()
}

/// c signed in with most of a far week left; d with 60% left that resets in 20 hours, more than it
/// can use by then (no slack). Same organization unless d's org says otherwise.
fn back_case(tweak: impl FnOnce(&Fixture, &mut Accounts)) -> (Fixture, Accounts) {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
    relay(
        &mut m,
        false,
        true,
        rules(&[("c", Order::SwitchOnly), ("d", Order::SwitchOnly)]),
    );
    read(&mut m, "c", (10.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "d", (0.0, None), (40.0, Some(20)));
    tweak(&f, &mut m);
    tick(&mut m);
    (f, m)
}

#[test]
fn the_signed_in_account_with_quota_is_switched_back_to_the_pressed_one_and_it_is_recorded() {
    let (_f, mut m) = back_case(|_, m| {
        let q = queue(m, "claude");
        assert_eq!(q["on"], true);
        let order: Vec<_> = q["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].clone())
            .collect();
        assert_eq!(order, ["d", "c"]);
        assert_eq!(q["accounts"][0]["slack_hours"], 0.0);
        assert!(
            q["accounts"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("没有富余时间")
        );
        assert_eq!(q["switch_back"]["target"], "d");
        assert!(q["switch_back"]["waiting"].is_null());
        // c and d share org-1: the page says the cache carries over.
        assert_eq!(q["switch_back"]["same_org"], true);
        // The page's next account follows the queue too.
        assert_eq!(m.strategy_snapshot()["next_claude"], "d");
    });
    assert_eq!(signed_in(&m, "claude"), "d");
    assert!(m.automation.message.contains("换回 d"));
    // The next look sees the switch: the shortest stay starts and the record is written.
    tick(&mut m);
    assert!(
        m.db.automation
            .last_switch
            .claude
            .is_some_and(|t| t + 5 >= now())
    );
    let history = m.reset_history(None, None, None).unwrap();
    let entry = &history["entries"][0];
    assert_eq!(entry["outcome"], "switch_back");
    assert_eq!(entry["account_id"], "d");
    // Reset times are written on the local clock, as the page writes them.
    let reset = m
        .quota
        .order_reading("d", now())
        .unwrap()
        .week
        .unwrap()
        .resets_at
        .unwrap();
    let at = entry["started_at"].as_u64().unwrap();
    assert_eq!(
        entry["message"],
        format!(
            "换回 d：{}，还剩 60%",
            crate::auto_order::when("周额度", reset, at, "重置")
        )
    );
    assert!(!entry["message"].as_str().unwrap().contains("小时后"));
    assert_eq!(history["total"], 1);
    // From d, c trails: nothing to switch back to.
    assert!(queue(&m, "claude")["switch_back"].is_null());
    assert!(!m.snapshot().to_string().contains("SYNTHETIC_"));
}

#[test]
fn each_switch_back_threshold_alone_holds_the_login() {
    let stays = |m: &Accounts| signed_in(m, "claude") == "c";
    // Lead: c's own slack 5 hours behind d's is not enough; 6 is.
    let (_f, m) = back_case(|_, m| read(m, "c", (10.0, Some(3)), (70.0, Some(19))));
    assert!(stays(&m) && queue(&m, "claude")["switch_back"].is_null());
    let (_f, m) = back_case(|_, m| read(m, "c", (10.0, Some(3)), (70.0, Some(20))));
    assert!(!stays(&m));
    // Slack, one organization: at most 48 hours.
    let (_f, m) = back_case(|_, m| read(m, "d", (0.0, None), (40.0, Some(80))));
    assert!(stays(&m));
    let (_f, m) = back_case(|_, m| read(m, "d", (0.0, None), (40.0, Some(77))));
    assert!(!stays(&m));
    // Across organizations: at most 24 hours.
    let other_org = |f: &Fixture, m: &mut Accounts, reset: u64| {
        let mut bundle = claude("d", "SYNTHETIC_REFRESH_d");
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
        bundle.identity["organizationUuid"] = json!("org-2");
        f.platform.vault_write("d", &bundle.encoded()).unwrap();
        m.db.accounts[1] = account("d", &bundle, false);
        read(m, "d", (0.0, None), (40.0, Some(reset)));
    };
    let (_f, m) = back_case(|f, m| other_org(f, m, 60));
    assert!(stays(&m));
    let (_f, m) = back_case(|_, m| read(m, "d", (0.0, None), (40.0, Some(60))));
    assert!(
        !stays(&m),
        "the same 30 hours of slack is close enough within one organization"
    );
    let (_f, m) = back_case(|f, m| other_org(f, m, 40));
    assert!(!stays(&m));
    // Across organizations the page warns that the cache is rebuilt (seen while it waits out a stay).
    let (_f, m) = back_case(|f, m| {
        other_org(f, m, 40);
        m.db.automation.last_switch.claude = Some(now() - 20 * 60);
    });
    assert!(stays(&m));
    assert_eq!(queue(&m, "claude")["switch_back"]["same_org"], false);
    // Shortest stay: 30 minutes after any switch.
    let (_f, m) = back_case(|_, m| m.db.automation.last_switch.claude = Some(now() - 20 * 60));
    assert!(stays(&m));
    let back = &queue(&m, "claude")["switch_back"];
    assert_eq!(back["waiting"], "stay");
    assert!(
        back["at"]
            .as_u64()
            .is_some_and(|t| t.abs_diff(now() + 10 * 60) <= 5)
    );
    let (_f, m) = back_case(|_, m| m.db.automation.last_switch.claude = Some(now() - 31 * 60));
    assert!(!stays(&m));
    // Five-hour room: 20 above the target's line, else it waits for the window to refill.
    let (_f, m) = back_case(|_, m| read(m, "d", (80.0, Some(2)), (40.0, Some(20))));
    assert!(stays(&m));
    assert_eq!(queue(&m, "claude")["switch_back"]["waiting"], "refill");
    let (_f, m) = back_case(|_, m| read(m, "d", (77.0, Some(2)), (40.0, Some(20))));
    assert!(!stays(&m));
    // Week room: 3 above the target's line.
    let (_f, m) = back_case(|_, m| read(m, "d", (0.0, None), (95.0, Some(20))));
    assert!(stays(&m));
    let (_f, m) = back_case(|_, m| read(m, "d", (0.0, None), (94.0, Some(20))));
    assert!(!stays(&m));
    // A reading older than five minutes decides nothing.
    let (_f, m) = back_case(|_, m| {
        m.quota.record_reading(
            "d",
            (0.0, None),
            (40.0, Some(now() + 20 * H)),
            None,
            None,
            now() - 400,
        )
    });
    assert!(stays(&m));
    assert_eq!(queue(&m, "claude")["switch_back"]["waiting"], "reading");
    // An account set to only reset is never switched away from.
    let (_f, m) = back_case(|_, m| m.db.automation.config.accounts[0].order = Order::ResetOnly);
    assert!(stays(&m) && queue(&m, "claude")["switch_back"].is_null());
    // Held, auto order off, or the relay off: no switch back.
    let (_f, m) = back_case(|_, m| m.hold("claude"));
    assert!(stays(&m) && queue(&m, "claude")["switch_back"].is_null());
    let (_f, m) = back_case(|_, m| m.auto_order_command("claude", "off").unwrap());
    assert!(stays(&m));
    let (_f, m) = back_case(|_, m| m.db.automation.config.enabled.claude = false);
    assert!(stays(&m));
}

#[test]
fn while_fable_is_in_use_a_switch_back_skips_an_account_whose_fable_week_is_low() {
    let fable = |used: f64, ago: u64, five: (f64, Option<u64>)| {
        move |_: &Fixture, m: &mut Accounts| {
            m.claude_mod.fable_at = Some(now() - ago);
            m.quota.record_reading(
                "d",
                five,
                (40.0, Some(now() + 20 * H)),
                Some(used),
                None,
                now(),
            );
        }
    };
    let (_f, m) = back_case(fable(98.0, 0, (0.0, None)));
    assert_eq!(signed_in(&m, "claude"), "c");
    let (_f, m) = back_case(fable(50.0, 0, (0.0, None)));
    assert_eq!(signed_in(&m, "claude"), "d");
    // Fable quiet for half an hour is a pause, not another model: going back to d would only have
    // the next Fable request move the login away again.
    let (_f, m) = back_case(fable(98.0, 30 * 60, (0.0, None)));
    assert_eq!(signed_in(&m, "claude"), "c");
    assert!(queue(&m, "claude")["switch_back"].is_null());
    let (_f, m) = back_case(fable(50.0, 30 * 60, (0.0, None)));
    assert_eq!(signed_in(&m, "claude"), "d");
    // Past two hours without Fable the week alone decides again.
    let (_f, m) = back_case(fable(
        98.0,
        crate::claude_mod::FABLE_LATELY + 1,
        (0.0, None),
    ));
    assert_eq!(signed_in(&m, "claude"), "d");
    // With its five hours used up as well, d is not shown as waiting to refill either.
    let (_f, m) = back_case(fable(98.0, 30 * 60, (99.0, Some(now() + 2 * H))));
    assert_eq!(signed_in(&m, "claude"), "c");
    assert!(queue(&m, "claude")["switch_back"].is_null());
    let (_f, m) = back_case(fable(50.0, 30 * 60, (99.0, Some(now() + 2 * H))));
    assert_eq!(queue(&m, "claude")["switch_back"]["waiting"], "refill");
}

/// Claude Code's session logs as the service finds them, read to the end of one look.
fn logged(f: &Fixture, m: &mut Accounts, lines: &[String]) {
    let projects = f.root.join("claude-projects");
    crate::claude_logs::tests::write(&projects, "work/session.jsonl", lines);
    m.claude_logs = crate::claude_logs::Runtime::start(projects);
    m.tick_claude_logs(now());
    m.claude_logs.wait();
    m.tick_claude_logs(now());
}

// 2027-01-02 13:43, a Mac without the companion mod: terminal sessions on Fable ran on c (its Fable
// week 57% used) when the queue went back to d for the 6% of its week about to reset. d's Fable
// week was spent, and four seconds later the sessions stopped.
#[test]
fn a_terminal_session_on_fable_is_known_from_its_log_alone() {
    let case = |lines: &[String]| {
        back_case(|f, m| {
            m.db.automation.config.accounts[1].below = 0;
            let reading = |m: &mut Accounts, id: &str, five, week, fable| {
                m.quota.record_reading(id, five, week, Some(fable), None, now())
            };
            reading(m, "c", (82.0, Some(now() + 3 * H)), (30.0, Some(now() + 150 * H)), 57.0);
            reading(m, "d", (0.0, None), (93.0, Some(now() + 9 * H)), 100.0);
            logged(f, m, lines);
        })
    };
    let reply = crate::claude_logs::tests::reply;
    let (_f, m) = case(&[reply(now() - 25, "sdk-cli", "claude-fable-5-2")]);
    assert_eq!(signed_in(&m, "claude"), "c");
    assert!(queue(&m, "claude")["switch_back"].is_null());
    // On another model d's last 6% is used before it resets, as before.
    let (_f, m) = case(&[reply(now() - 25, "sdk-cli", "claude-opus-5-6")]);
    assert_eq!(signed_in(&m, "claude"), "d");
    // The desktop's Code tab on its own login says nothing of the default one.
    let (_f, m) = case(&[reply(now() - 25, "claude-desktop", "claude-fable-5-2")]);
    assert_eq!(signed_in(&m, "claude"), "d");
}

// The same day at 10:45: c at its five-hour line, d first in the queue with its Fable week spent.
#[test]
fn at_the_line_a_logged_fable_session_goes_to_an_account_with_fable_left() {
    let case = |model: &str| {
        let f = Fixture::new();
        let mut m = f.manager();
        claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1"), ("e", "org-1")]);
        let accounts = rules(&[("c", Order::SwitchOnly), ("d", Order::SwitchOnly), ("e", Order::SwitchOnly)]);
        relay(&mut m, false, true, accounts);
        let mut reading = |id: &str, five, week, fable| {
            m.quota.record_reading(id, five, week, Some(fable), None, now())
        };
        reading("c", (99.0, Some(now() + H)), (30.0, Some(now() + 150 * H)), 51.0);
        reading("d", (46.0, Some(now() + 2 * H)), (92.0, Some(now() + 12 * H)), 100.0);
        reading("e", (0.0, None), (21.0, Some(now() + 100 * H)), 41.0);
        logged(&f, &mut m, &[crate::claude_logs::tests::reply(now() - 3, "cli", model)]);
        tick(&mut m);
        let moved = signed_in(&m, "claude");
        (f, m, moved)
    };
    assert_eq!(case("claude-fable-5-2").2, "e");
    let (f, mut m, moved) = case("claude-opus-5-6");
    assert_eq!(moved, "d");
    // Fable seen only after the move, as a session that turned to it between two looks: the next
    // look moves the login on.
    logged(&f, &mut m, &[crate::claude_logs::tests::reply(now(), "cli", "claude-fable-5-2")]);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "e");
}

// The relay turned on, or the service started, with Fable used meanwhile: the switch it asks for
// at once waits for the logs.
#[test]
fn the_relay_waits_for_the_look_through_the_logs_under_way() {
    let case = |model: &str| {
        let (f, mut m) = back_case(|_, m| {
            m.db.automation.config.enabled.claude = false;
            m.quota.record_reading("d", (0.0, None), (40.0, Some(now() + 20 * H)), Some(100.0), None, now());
        });
        let projects = f.root.join("claude-projects");
        let line = crate::claude_logs::tests::reply(now(), "cli", model);
        m.claude_logs = crate::claude_logs::Runtime::start(projects.clone());
        // On and off again moments ago, before the session: that look found nothing.
        m.db.automation.config.enabled.claude = true;
        crate::claude_logs::tests::write(&projects, "work/session.jsonl", &[]);
        m.tick_claude_logs(now());
        m.claude_logs.wait();
        m.db.automation.config.enabled.claude = false;
        m.tick_claude_logs(now());
        crate::claude_logs::tests::write(&projects, "work/session.jsonl", &[line]);
        m.db.automation.config.enabled.claude = true;
        m.tick_claude_logs(now());
        tick(&mut m);
        assert_eq!(signed_in(&m, "claude"), "c", "{model}");
        m.claude_logs.wait();
        m.tick_claude_logs(now());
        tick(&mut m);
        signed_in(&m, "claude")
    };
    assert_eq!(case("claude-fable-5-2"), "c");
    assert_eq!(case("claude-opus-5-6"), "d");
}

// And at 07:15: the account in use ran out of Fable, which was read only four minutes later.
#[test]
fn a_logged_usage_limit_has_the_account_read_once() {
    fn offline(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
        Err("no answer")
    }
    // c asked for its quota 40 seconds ago, and Fable already in use: only the limit can bring the
    // next query forward.
    let case = |lines: &[String]| {
        let (f, mut m) = back_case(|_, m| m.hold("claude"));
        m.claude_mod.fable_at = Some(now() - 30);
        query(&mut m, now() - 40);
        logged(&f, &mut m, lines);
        (f, m)
    };
    fn query(m: &mut Accounts, at: u64) {
        m.quota.claude_transport = Some(offline);
        let mut bundle = claude("c", "SYNTHETIC_REFRESH_c");
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
        m.quota.start_claude("c", crate::quota::ClaudeAccess::from_bundle(&bundle), None, at);
        m.quota.stop(at);
        assert_eq!(json!(m.quota.snapshot("c", at, true))["state"], "retry");
    }
    let limit = |ago| crate::claude_logs::tests::limit(now() - ago, "sdk-cli", "You've hit your Fable limit · resets 11pm");
    let (f, mut m) = case(&[limit(5)]);
    assert!(m.quota.requested("c"));
    // The query got no answer. The next looks find the same limit and leave it to the back-off.
    query(&mut m, now());
    assert!(!m.quota.requested("c"));
    m.claude_mod.last_query = 0;
    logged(&f, &mut m, &[limit(5)]);
    assert!(!m.quota.requested("c"));
    // A limit met before that query, or only a reply, asks for nothing.
    assert!(!case(&[limit(50)]).1.quota.requested("c"));
    let reply = crate::claude_logs::tests::reply(now(), "sdk-cli", "claude-fable-5-2");
    assert!(!case(&[reply]).1.quota.requested("c"));
    // One met before the login moved to c was the other account's.
    let (f, mut m) = case(&[]);
    m.claude_mod.change = Some(crate::claude_mod::Change {
        at: now() - 2,
        kind: "switch",
        label: "c".into(),
    });
    logged(&f, &mut m, &[limit(5)]);
    assert!(!m.quota.requested("c"));
}

#[test]
fn a_held_queue_keeps_the_persons_order_and_still_switches_at_the_line() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(
        &f,
        &mut m,
        &[("c", "org-1"), ("e", "org-1"), ("d", "org-1")],
    );
    let order = rules(&[
        ("c", Order::SwitchOnly),
        ("e", Order::SwitchOnly),
        ("d", Order::SwitchOnly),
    ]);
    relay(&mut m, false, true, order.clone());
    // c is at its line; d's week is pressed, e's is far.
    read(&mut m, "c", (99.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "e", (0.0, None), (10.0, Some(150)));
    read(&mut m, "d", (0.0, None), (40.0, Some(5)));
    assert_eq!(m.strategy_snapshot()["next_claude"], "d");
    // A drag holds the person's order; a change that is not a reorder holds nothing.
    let mut changed = order.clone();
    changed[1].below = 4;
    relay(&mut m, false, true, changed);
    assert!(m.db.automation.hold_until.claude.is_none());
    relay(
        &mut m,
        false,
        true,
        rules(&[
            ("e", Order::SwitchOnly),
            ("c", Order::SwitchOnly),
            ("d", Order::SwitchOnly),
        ]),
    );
    let until = m.db.automation.hold_until.claude.unwrap();
    assert!(until.abs_diff(now() + 10 * H) <= 5);
    let q = queue(&m, "claude");
    assert_eq!(q["hold_until"], until);
    let ids: Vec<_> = q["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].clone())
        .collect();
    assert_eq!(ids, ["e", "c", "d"]);
    // While held an account about to waste its week is named, the signed-in one never.
    assert_eq!(q["urgent"], json!(["d"]));
    // Undo puts the order and the hold back as they were.
    relay(&mut m, false, true, order.clone());
    m.restore_hold("claude", 0).unwrap();
    assert!(m.db.automation.hold_until.claude.is_none());
    assert!(m.restore_hold("claude", now() + 11 * H).is_err());
    // A drag that lands on the order the person had set still holds: the queue showed another.
    m.hold_after_drag("claude").unwrap();
    assert!(m.db.automation.hold_until.claude.is_some());
    m.restore_hold("claude", 0).unwrap();
    assert!(m.hold_after_drag("pi").is_err());
    // Held again: at the line the switch goes by the person's order, to e.
    m.hold("claude");
    assert_eq!(m.strategy_snapshot()["next_claude"], "e");
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "e");
    // Resuming ends the hold now.
    m.auto_order_command("claude", "resume").unwrap();
    assert!(queue(&m, "claude")["hold_until"].is_null());
    tick(&mut m);
    // Taking the switch back the queue has in view (提前换 to it) is no choice against the queue.
    assert_eq!(queue(&m, "claude")["switch_back"]["target"], "d");
    m.activate_by_person("d", true).unwrap();
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "d");
    assert!(m.db.automation.hold_until.claude.is_none());
    // Any other switch by hand holds the order, once it has landed.
    m.activate_by_person("e", true).unwrap();
    assert!(m.db.automation.hold_until.claude.is_none());
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "e");
    assert!(m.db.automation.hold_until.claude.is_some());
    assert!(m.auto_order_command("claude", "sideways").is_err());
    assert!(m.auto_order_command("pi", "on").is_err());
}

#[test]
fn the_queue_marks_accounts_that_moved_in_an_automatic_reorder() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(
        &f,
        &mut m,
        &[("c", "org-1"), ("d", "org-1"), ("e", "org-1")],
    );
    relay(
        &mut m,
        false,
        true,
        rules(&[
            ("c", Order::SwitchOnly),
            ("d", Order::SwitchOnly),
            ("e", Order::SwitchOnly),
        ]),
    );
    m.db.automation.last_switch.claude = Some(now());
    read(&mut m, "c", (10.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "d", (0.0, None), (40.0, Some(100)));
    read(&mut m, "e", (0.0, None), (40.0, Some(120)));
    tick(&mut m);
    assert!(queue(&m, "claude")["accounts"][0]["move"].is_null());
    // e's week now resets first: it moves up past d.
    read(&mut m, "e", (0.0, None), (40.0, Some(60)));
    tick(&mut m);
    let q = queue(&m, "claude");
    let moves: Vec<_> = q["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["id"].clone(), a["move"].clone()))
        .collect();
    assert_eq!(
        moves,
        [
            (json!("e"), json!("up")),
            (json!("d"), json!("down")),
            (json!("c"), Value::Null)
        ]
    );
    assert!(q["moved_at"].is_u64());
}

fn grant(clears: Value, kind: Option<&str>) -> Value {
    let mut grant = json!({"id":"grant-1","label":"Synthetic","resets_total":1,"resets_left":1,"usable_now":true,
        "paused":false,"use_requires_limit":false,"ends_at":"2099-01-01T00:00:00Z","clears":clears});
    if let Some(kind) = kind {
        grant["type"] = json!(kind);
    }
    json!({"cedar_ember":{"eligible":true,"at_limit":true,"next_grant_id":"grant-1","grants":[grant]}})
}

#[test]
fn at_the_line_a_card_whose_window_resets_soon_is_kept_and_the_login_moves_instead() {
    fn no_claim(
        _: &crate::claude_resets::Access,
        _: &crate::claude_resets::Request,
    ) -> Result<(u16, Value)> {
        panic!("a kept card must not be claimed")
    }
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
    relay(
        &mut m,
        false,
        true,
        rules(&[("c", Order::ResetFirst), ("d", Order::SwitchOnly)]),
    );
    m.claude_reset_transport = Some(no_claim);
    read(&mut m, "d", (0.0, None), (10.0, Some(150)));
    let depleted = crate::automation::Observation {
        remaining: 1.0,
        checked_at: now(),
        expires_at: now() + H,
    };
    let decide = |m: &mut Accounts, five_reset: u64, week_reset: u64, card: Value| {
        m.quota.record_reading(
            "c",
            (99.0, Some(now() + five_reset)),
            (50.0, Some(now() + week_reset)),
            None,
            Some(&card),
            now(),
        );
        let c = m.db.accounts[0].clone();
        m.strategy_action(&c, &depleted)
    };
    use crate::automation::Action;
    let full = grant(json!(["five_hour", "seven_day"]), None);
    let weekly = grant(json!(["seven_day"]), Some("weekly"));
    let session = grant(json!(["five_hour"]), None);
    // A full or weekly card with the week resetting within 24 hours is kept; later it is spent.
    assert_eq!(
        decide(&mut m, 3 * H, 10 * H, full.clone()),
        Action::Switch("d".into())
    );
    assert_eq!(
        decide(&mut m, 3 * H, 10 * H, weekly.clone()),
        Action::Switch("d".into())
    );
    assert_eq!(
        decide(&mut m, 3 * H, 25 * H, full.clone()),
        Action::Reset("grant-1".into())
    );
    // A five-hour card is kept within 30 minutes of the five-hour reset.
    assert_eq!(
        decide(&mut m, 20 * 60, 100 * H, session.clone()),
        Action::Switch("d".into())
    );
    assert_eq!(
        decide(&mut m, 40 * 60, 100 * H, session.clone()),
        Action::Reset("grant-1".into())
    );
    // A card that lapses before the week resets is spent: it would be lost anyway.
    let mut lapsing = full.clone();
    lapsing["cedar_ember"]["grants"][0]["ends_at"] =
        json!(super::desktop_boundary_tests::iso(now() + 5 * H));
    assert_eq!(
        decide(&mut m, 3 * H, 10 * H, lapsing),
        Action::Reset("grant-1".into())
    );
    // With nowhere to go the card is spent as before.
    m.db.automation.config.accounts[1].participate = false;
    assert_eq!(
        decide(&mut m, 3 * H, 10 * H, full.clone()),
        Action::Reset("grant-1".into())
    );
    m.db.automation.config.accounts[1].participate = true;
    // A hold freezes the order, not the card protection; only auto order off spends it.
    m.hold("claude");
    assert_eq!(
        decide(&mut m, 3 * H, 10 * H, full.clone()),
        Action::Switch("d".into())
    );
    m.auto_order_command("claude", "off").unwrap();
    assert_eq!(
        decide(&mut m, 3 * H, 10 * H, full.clone()),
        Action::Reset("grant-1".into())
    );
    // Kept for real: the login moves and the record says why.
    m.auto_order_command("claude", "on").unwrap();
    decide(&mut m, 3 * H, 18 * H, full);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "d");
    assert!(m.db.reset_attempts.is_empty());
    assert!(m.automation.message.contains("没用完整重置卡"));
    tick(&mut m);
    let history = m.reset_history(Some("c"), None, None).unwrap();
    let entry = &history["entries"][0];
    assert_eq!(entry["outcome"], "card_kept");
    let reset = m
        .quota
        .order_reading("c", now())
        .unwrap()
        .week
        .unwrap()
        .resets_at
        .unwrap();
    let at = entry["started_at"].as_u64().unwrap();
    assert_eq!(
        entry["message"],
        format!(
            "没用完整重置卡：{}，换到 d",
            crate::auto_order::when("周额度", reset, at, "自然重置")
        )
    );
}

/// The week resets in `week` hours with `used` percent used; the full card lapses in `card` seconds.
fn read_card(m: &mut Accounts, id: &str, (used, week): (f64, u64), card: u64) {
    let ends = super::desktop_boundary_tests::iso(now() + card);
    let resets = if m
        .db
        .accounts
        .iter()
        .any(|a| a.id == id && a.provider == "codex")
    {
        json!({"available_count":2,"credits":[
            {"id":"card-1","reset_type":"codex_rate_limits","status":"available","expires_at":ends},
            {"id":"card-2","reset_type":"codex_rate_limits","status":"available","expires_at":ends}]})
    } else {
        let mut full = grant(json!(["five_hour", "seven_day"]), None);
        full["cedar_ember"]["grants"][0]["ends_at"] = json!(ends);
        full
    };
    m.quota.record_reading(
        id,
        (0.0, None),
        (used, Some(now() + week * H)),
        None,
        Some(&resets),
        now(),
    );
}

#[test]
fn a_card_that_lapses_before_the_week_resets_places_its_account_and_draws_the_login_back() {
    let case = |order: Order, card: u64| {
        let f = Fixture::new();
        let mut m = f.manager();
        claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
        relay(
            &mut m,
            false,
            true,
            rules(&[("c", Order::SwitchOnly), ("d", order)]),
        );
        read(&mut m, "c", (10.0, Some(3)), (10.0, Some(140)));
        read_card(&mut m, "d", (10.0, 150), card);
        (f, m)
    };
    let first = |m: &Accounts| queue(m, "claude")["accounts"][0].clone();
    // d's week resets last, but its card lapses in 20 hours: what d has left by then is wiped out.
    for order in [Order::SwitchFirst, Order::SwitchOnly] {
        let (_f, mut m) = case(order, 20 * H);
        let d = first(&m);
        assert_eq!(d["id"], "d");
        assert_eq!(d["slack_hours"], 0.0);
        // The week's own reset stays what the page shows as such.
        let week = d["week_resets_at"].as_u64().unwrap();
        let card = d["card_lapses_at"].as_u64().unwrap();
        assert!(week.abs_diff(now() + 150 * H) < 5 && card.abs_diff(now() + 20 * H) < 5);
        let reason = d["reason"].as_str().unwrap();
        assert!(
            reason.starts_with("重置卡")
                && reason.contains("到期，按它到期的时间排。周额度还剩 90%")
        );
        tick(&mut m);
        assert_eq!(signed_in(&m, "claude"), "d");
        assert!(m.automation.message.contains("换回 d：重置卡"));
        assert!(m.db.reset_attempts.is_empty());
    }
    // A card that outlives the week places nothing.
    let (_f, mut m) = case(Order::SwitchFirst, 200 * H);
    assert_eq!(first(&m)["id"], "c");
    assert!(queue(&m, "claude")["accounts"][1]["card_lapses_at"].is_null());
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "c");
}

#[test]
fn at_the_week_line_a_card_that_lapses_before_the_reset_is_used_instead_of_switching() {
    fn claim(
        _: &crate::claude_resets::Access,
        request: &crate::claude_resets::Request,
    ) -> Result<(u16, Value)> {
        Ok(match request {
            crate::claude_resets::Request::Status => {
                let mut full = grant(json!(["five_hour", "seven_day"]), None);
                full["cedar_ember"]["grants"][0]["ends_at"] =
                    json!(super::desktop_boundary_tests::iso(now() + 20 * H));
                (200, full)
            }
            crate::claude_resets::Request::Claim { .. } => (200, json!({"result":"reset"})),
        })
    }
    for order in [Order::SwitchFirst, Order::SwitchOnly] {
        let f = Fixture::new();
        let mut m = f.manager();
        claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
        relay(
            &mut m,
            false,
            true,
            rules(&[("c", order), ("d", Order::SwitchOnly)]),
        );
        m.claude_reset_transport = Some(claim);
        read(&mut m, "d", (0.0, None), (10.0, Some(150)));
        read_card(&mut m, "c", (98.0, 100), 20 * H);
        tick(&mut m);
        assert!(m.reset_job.is_some());
        assert_eq!(signed_in(&m, "claude"), "c");
        assert!(m.automation.account_messages["c"].contains("重置卡快到期"));
        m.finish_reset();
        let trigger = m.db.reset_attempts[0].executions[0]
            .trigger
            .clone()
            .unwrap();
        assert!(trigger.early && !trigger.expiring);
        assert_eq!(
            m.db.reset_attempts[0].outcome,
            crate::resets::Outcome::Reset
        );
        // A real claim takes seconds: it was asked for before the latch's own time, which moves on when
        // it finishes.
        m.db.reset_attempts[0].created_at -= 4;
        m.db.automation.latches.get_mut("c").unwrap().since -= 4;
        // Readings that still show the line spend no second card in the same episode: the login moves on,
        // and the account it left does not spend one either.
        for _ in 0..2 {
            read_card(&mut m, "c", (98.0, 100), 20 * H);
            tick(&mut m);
            assert!(m.reset_job.is_none() && m.db.reset_attempts.len() == 1);
            assert_eq!(signed_in(&m, "claude"), "d");
        }
    }
    // A card with a whole week still ahead of it waits, as before: the login moves.
    for order in [Order::SwitchFirst, Order::SwitchOnly] {
        let f = Fixture::new();
        let mut m = f.manager();
        claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
        relay(
            &mut m,
            false,
            true,
            rules(&[("c", order), ("d", Order::SwitchOnly)]),
        );
        read(&mut m, "d", (0.0, None), (10.0, Some(150)));
        read_card(&mut m, "c", (98.0, 100), 300 * H);
        tick(&mut m);
        assert!(m.reset_job.is_none() && m.db.reset_attempts.is_empty());
        assert_eq!(signed_in(&m, "claude"), "d");
    }
}

#[test]
fn a_lapsing_codex_card_is_let_go_when_putting_off_the_week_costs_more_than_it_gives() {
    fn consume(
        _: &crate::codex_api::Access,
        request: &crate::codex_api::Request,
    ) -> Result<crate::codex_api::Response> {
        assert!(matches!(request, crate::codex_api::Request::Consume { .. }));
        Ok(crate::codex_api::Response {
            status: 200,
            retry_after: None,
            body: json!({"code":"reset"}),
        })
    }
    let f = Fixture::new();
    let mut m = codex_pair(&f, Order::SwitchFirst);
    m.reset_transport = Some(consume);
    read(&mut m, "b", (0.0, None), (10.0, Some(150)));
    // Half the week left and a day to its reset: a new week would put that reset off by six days.
    read_card(&mut m, "a", (50.0, 24), 1200);
    tick(&mut m);
    assert!(m.reset_job.is_none() && m.db.reset_attempts.is_empty());
    assert!(m.automation.account_messages["a"].contains("推迟到 7 天后"));
    // Six days to go and as much used: it gives back more than it costs.
    read_card(&mut m, "a", (50.0, 144), 1200);
    tick(&mut m);
    assert!(m.reset_job.is_some());
    m.finish_reset();
    let trigger = m.db.reset_attempts[0].executions[0]
        .trigger
        .clone()
        .unwrap();
    assert!(trigger.expiring && !trigger.early);
}

#[test]
fn codex_desktop_credit_hold_blocks_an_early_switch_back_on_an_older_get() {
    let f = Fixture::new();
    let mut m = codex_pair(&f, Order::SwitchOnly);
    read(&mut m, "a", (10.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "b", (0.0, None), (40.0, Some(20)));
    assert!(m.switch_back("codex").is_some());
    m.db.automation.config.accounts[0].prefer_credits = true;
    let owner = "codex:a:workspace-a";
    let mut update = crate::quota::CreditReadings::default();
    update.observe(
        &json!({"credits":{"hasCredits":true,"unlimited":false,"balance":"8.2"}}),
        now(),
    );
    m.observe_strategy_usage(&json!({"owner":owner,"creditObservation":update,
        "usageObservation":{"owner":owner,"remaining":0,"checked_at":now(),"expires_at":now()+3600}}));
    assert!(m.switch_back("codex").is_none());
    tick(&mut m);
    assert_eq!(signed_in(&m, "codex"), "a");
    assert!(!f.root.join("desktop-operations").exists());
}

#[test]
fn codex_switches_back_only_while_no_turn_runs_and_pauses_nothing() {
    let f = Fixture::new();
    let (mut m, _, _) = super::desktop_boundary_tests::setup(&f);
    m.desktop.observed(&json!({"target":"synthetic-target","instance":"synthetic-instance","owner":"codex:a:workspace-a","hash":"synthetic","mode":"chatgptAuthTokens","boundOwner":"codex:a:workspace-a"})).unwrap();
    relay(
        &mut m,
        true,
        false,
        rules(&[("a", Order::SwitchOnly), ("b", Order::SwitchOnly)]),
    );
    // Codex's queue keeps the person's order until they turn auto order on.
    assert_eq!(queue(&m, "codex")["on"], false);
    read(&mut m, "a", (10.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "b", (0.0, None), (40.0, Some(20)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "codex"), "a");
    assert!(queue(&m, "codex")["switch_back"].is_null());
    m.auto_order_command("codex", "on").unwrap();
    m.desktop.turns_running = |_| Ok(true);
    tick(&mut m);
    assert_eq!(signed_in(&m, "codex"), "a");
    assert_eq!(queue(&m, "codex")["switch_back"]["waiting"], "codex_tasks");
    assert!(!f.root.join("desktop-operations").exists());
    m.desktop.turns_running = |_| Ok(false);
    // The rollouts are read again a minute after the last look.
    tick(&mut m);
    assert_eq!(signed_in(&m, "codex"), "a");
    m.automation.codex_checked_at -= 60;
    tick(&mut m);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while let Some(job) = m.desktop.job.as_ref() {
        assert!(std::time::Instant::now() < deadline);
        if job.is_finished() {
            m.desktop_tick();
        } else {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    assert_eq!(signed_in(&m, "codex"), "b");
    let operations = fs::read_to_string(f.root.join("desktop-operations")).unwrap();
    assert_eq!(
        operations.lines().collect::<Vec<_>>(),
        ["preflight", "apply"]
    );
    assert!(m.db.automation.run.is_none());
    tick(&mut m);
    let history = m.reset_history(None, None, None).unwrap();
    assert_eq!(history["entries"][0]["outcome"], "switch_back");
    assert_eq!(history["entries"][0]["provider"], "codex");
}

#[test]
fn version_10_turns_claude_auto_order_on_and_tells_an_existing_relay_once() {
    let f = Fixture::new();
    let fresh = f.manager();
    assert_eq!(
        fresh.db.automation.auto_order,
        Enabled {
            codex: false,
            claude: true
        }
    );
    assert!(!fresh.db.automation.order_notice);
    for on in [true, false] {
        let f = Fixture::new();
        let mut m = f.manager();
        claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
        relay(
            &mut m,
            false,
            on,
            rules(&[("c", Order::SwitchOnly), ("d", Order::SwitchOnly)]),
        );
        let mut old = serde_json::to_value(&m.db).unwrap();
        old["version"] = json!(9);
        let automation = old["automation"].as_object_mut().unwrap();
        for key in [
            "auto_order",
            "hold_until",
            "last_switch",
            "order_notice",
            "rates",
            "records",
        ] {
            assert!(automation.remove(key).is_some(), "{key}");
        }
        f.platform
            .save_db(&f.root.join("accounts.sqlite3"), &old)
            .unwrap();
        let mut migrated = f.manager();
        assert_eq!(migrated.db.version, 11);
        assert_eq!(
            migrated.db.automation.auto_order,
            Enabled {
                codex: false,
                claude: true
            }
        );
        assert_eq!(migrated.db.automation.order_notice, on);
        assert_eq!(queue(&migrated, "claude")["notice"], on);
        assert_eq!(queue(&migrated, "codex")["notice"], false);
        // The first switch back waits the shortest stay, so the notice comes first.
        assert!(
            migrated
                .db
                .automation
                .last_switch
                .claude
                .is_some_and(|t| t + 5 >= now())
        );
        migrated.auto_order_command("claude", "dismiss").unwrap();
        let reopened = f.manager();
        assert!(!reopened.db.automation.order_notice);
        assert_eq!(reopened.db.version, 11);
    }
    // A database from a later version is refused without being touched.
    let f = Fixture::new();
    let m = f.manager();
    let mut later = serde_json::to_value(&m.db).unwrap();
    later["version"] = json!(12);
    f.platform
        .save_db(&f.root.join("accounts.sqlite3"), &later)
        .unwrap();
    assert!(
        Accounts::with_platform(
            &f.root,
            &f.root.join("home"),
            m.sources.clone(),
            None,
            f.platform.clone()
        )
        .is_err()
    );
}

#[test]
fn the_burn_learned_from_readings_survives_a_restart() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("c", "org-1")]);
    let reading = |m: &mut Accounts, at: u64, five: f64, week: f64| {
        m.quota.record_reading(
            "c",
            (five, Some(now() + 3 * H)),
            (week, Some(now() + 100 * H)),
            None,
            None,
            at,
        );
        m.order_sample("c");
    };
    reading(&mut m, now() - 600, 10.0, 30.0);
    reading(&mut m, now() - 300, 30.0, 33.0);
    // The same reading again teaches nothing more.
    m.order_sample("c");
    let rates = m.db.automation.rates["c"].clone();
    assert_eq!(rates.days.len(), 1);
    assert_eq!((rates.days[0].five, rates.days[0].week), (20.0, 3.0));
    assert!(rates.week_reset.is_some());
    let reopened = f.manager();
    assert_eq!(reopened.db.automation.rates["c"], rates);
}

/// Codex accounts a (signed in) and b (pressed), auto order on, for the switch back Codex would plan.
fn codex_back(a_week_reset: u64) -> Value {
    let f = Fixture::new();
    let (mut m, _, _) = super::desktop_boundary_tests::setup(&f);
    m.desktop.observed(&json!({"target":"synthetic-target","instance":"synthetic-instance","owner":"codex:a:workspace-a","hash":"synthetic","mode":"chatgptAuthTokens","boundOwner":"codex:a:workspace-a"})).unwrap();
    relay(
        &mut m,
        true,
        false,
        rules(&[("a", Order::SwitchOnly), ("b", Order::SwitchOnly)]),
    );
    m.auto_order_command("codex", "on").unwrap();
    read(&mut m, "a", (10.0, Some(3)), (70.0, Some(a_week_reset)));
    read(&mut m, "b", (0.0, None), (40.0, Some(20)));
    queue(&m, "codex")["switch_back"].clone()
}

#[test]
fn codex_switches_back_only_twelve_hours_ahead() {
    // a's own slack is about 8 hours: enough for Claude's 6, not for Codex's 12.
    assert!(codex_back(22).is_null());
    let back = codex_back(26);
    assert_eq!(back["target"], "b");
}

#[test]
fn a_signed_in_account_that_needs_signing_in_is_not_switched_away_from_by_the_queue() {
    let (_f, m) = back_case(|_, m| m.db.accounts[0].state = "reauth".into());
    assert_eq!(signed_in(&m, "claude"), "c");
    assert!(queue(&m, "claude")["switch_back"].is_null());
}

#[test]
fn code_seamless_switching_uses_only_eligible_members_in_queue_order() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(
        &f,
        &mut m,
        &[
            ("c", "org-1"),
            ("d", "org-1"),
            ("e", "org-1"),
            ("x", "org-1"),
        ],
    );
    relay(
        &mut m,
        false,
        true,
        rules(&[
            ("c", Order::SwitchOnly),
            ("d", Order::SwitchOnly),
            ("e", Order::SwitchOnly),
        ]),
    );
    read(&mut m, "c", (10.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "d", (0.0, None), (40.0, Some(100)));
    read(&mut m, "e", (0.0, None), (40.0, Some(20)));
    read(&mut m, "x", (0.0, None), (40.0, Some(30)));
    let current = m.signed_in("claude").unwrap().clone();
    assert_eq!(m.relay_fallback_order(&current), ["e", "d"]);
    m.hold("claude");
    assert_eq!(m.relay_fallback_order(&current), ["d", "e"]);
    read(&mut m, "d", (99.0, Some(2)), (40.0, Some(100)));
    assert_eq!(m.relay_fallback_order(&current), ["e"]);
    assert!(
        m.relay_fallback_order(&m.db.accounts[m.index("x").unwrap()])
            .is_empty()
    );
}

#[test]
fn code_zero_floor_keeps_every_positive_backup_and_switches_at_exactly_zero() {
    let f = Fixture::new();
    let mut m = f.manager();
    let ids = ["a", "b", "c", "d", "e", "f", "g"];
    claude_accounts(&f, &mut m, &ids.map(|id| (id, "org")));
    let queue = ids
        .iter()
        .map(|id| rule(id, Order::SwitchOnly, 0))
        .collect();
    relay(&mut m, false, true, queue);
    m.auto_order_command("claude", "off").unwrap();
    for id in ids {
        read(&mut m, id, (99.9, Some(2)), (40.0, Some(60)));
    }
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    let current = m.code_primary().unwrap().clone();
    assert_eq!(
        m.relay_fallback_order(&current),
        ["b", "c", "d", "e", "f", "g"]
    );
    read(&mut m, "b", (100.0, Some(2)), (40.0, Some(60)));
    read(&mut m, "c", (99.9, Some(2)), (100.0, Some(60)));
    assert_eq!(m.relay_fallback_order(&current), ["d", "e", "f", "g"]);
    read(&mut m, "a", (100.0, Some(2)), (40.0, Some(60)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "d");
}

#[test]
fn code_seamless_switching_offers_no_other_account_while_claudes_relay_is_off() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
    let both = rules(&[("c", Order::SwitchOnly), ("d", Order::SwitchOnly)]);
    // Codex's relay on does not count for Claude.
    relay(&mut m, true, false, both.clone());
    read(&mut m, "d", (0.0, None), (40.0, Some(100)));
    let current = m.signed_in("claude").unwrap().clone();
    assert!(m.relay_fallback_order(&current).is_empty());
    relay(&mut m, true, true, both);
    assert_eq!(m.relay_fallback_order(&current), ["d"]);
}

/// Codex accounts a (signed in) and b, with the desktop connected on a.
fn codex_pair(f: &Fixture, order: Order) -> Accounts {
    let (mut m, _, _) = super::desktop_boundary_tests::setup(f);
    m.desktop.observed(&json!({"target":"synthetic-target","instance":"synthetic-instance","owner":"codex:a:workspace-a","hash":"synthetic","mode":"chatgptAuthTokens","boundOwner":"codex:a:workspace-a"})).unwrap();
    relay(
        &mut m,
        true,
        false,
        rules(&[("a", order), ("b", Order::SwitchOnly)]),
    );
    m.auto_order_command("codex", "on").unwrap();
    m
}

#[test]
fn a_switch_by_hand_holds_the_queue_only_once_the_switch_lands() {
    let f = Fixture::new();
    let mut m = codex_pair(&f, Order::SwitchOnly);
    // The desktop refuses: the switch never lands, so nothing holds, and the wait runs out.
    fs::write(f.root.join("fail-preflight"), "busy").unwrap();
    m.activate_by_person("b", true).unwrap();
    super::desktop_boundary_tests::finish(&mut m);
    tick(&mut m);
    assert_eq!(signed_in(&m, "codex"), "a");
    assert!(m.db.automation.hold_until.codex.is_none());
    m.automation.pending_hold.get_mut("codex").unwrap().1 = now();
    tick(&mut m);
    assert!(m.automation.pending_hold.is_empty());
    // Asked again and landed: the hold starts with the switch.
    fs::remove_file(f.root.join("fail-preflight")).unwrap();
    m.activate_by_person("b", true).unwrap();
    assert!(m.db.automation.hold_until.codex.is_none());
    super::desktop_boundary_tests::finish(&mut m);
    assert_eq!(signed_in(&m, "codex"), "b");
    tick(&mut m);
    assert!(m.db.automation.hold_until.codex.is_some());
    assert!(m.automation.pending_hold.is_empty());
}

#[test]
fn codex_keeps_a_card_only_while_no_turn_runs() {
    let f = Fixture::new();
    let mut m = codex_pair(&f, Order::ResetFirst);
    read(&mut m, "b", (0.0, None), (10.0, Some(150)));
    let credits = json!({"available_count":1,"credits":[{"id":"credit","reset_type":"codex_rate_limits",
        "status":"available","expires_at":"2099-01-01T00:00:00Z"}]});
    m.quota.record_reading(
        "a",
        (99.0, Some(now() + 3 * H)),
        (50.0, Some(now() + 10 * H)),
        None,
        Some(&credits),
        now(),
    );
    let depleted = crate::automation::Observation {
        remaining: 1.0,
        checked_at: now(),
        expires_at: now() + H,
    };
    use crate::automation::Action;
    let a = m.db.accounts[0].clone();
    m.desktop.turns_running = |_| Ok(false);
    assert_eq!(m.strategy_action(&a, &depleted), Action::Switch("b".into()));
    // A turn runs: switching would pause it, so the card is spent as before.
    m.desktop.turns_running = |_| Ok(true);
    assert_eq!(
        m.strategy_action(&a, &depleted),
        Action::Reset("credit".into())
    );
}

#[test]
fn waiting_for_codex_turns_reads_the_rollouts_at_most_once_a_minute() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static READS: AtomicUsize = AtomicUsize::new(0);
    fn busy(_: &std::path::Path) -> Result<bool> {
        READS.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
    READS.store(0, Ordering::SeqCst);
    let f = Fixture::new();
    let mut m = codex_pair(&f, Order::SwitchOnly);
    read(&mut m, "a", (10.0, Some(3)), (10.0, Some(150)));
    read(&mut m, "b", (0.0, None), (40.0, Some(20)));
    m.desktop.turns_running = busy;
    for _ in 0..3 {
        tick(&mut m);
    }
    assert_eq!(READS.load(Ordering::SeqCst), 1);
    assert_eq!(queue(&m, "codex")["switch_back"]["waiting"], "codex_tasks");
    m.automation.codex_checked_at -= 60;
    tick(&mut m);
    assert_eq!(READS.load(Ordering::SeqCst), 2);
    assert_eq!(signed_in(&m, "codex"), "a");
}

#[test]
fn relay_leave_switches_immediately_and_manual_code_returns_even_with_saved_reset_only() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(
        &f,
        &mut m,
        &[("c", "org-1"), ("d", "org-1"), ("x", "org-1")],
    );
    relay(
        &mut m,
        false,
        true,
        rules(&[("c", Order::ResetOnly), ("d", Order::SwitchOnly)]),
    );
    read(&mut m, "c", (0.0, None), (20.0, Some(40)));
    read(&mut m, "d", (10.0, Some(1)), (20.0, Some(80)));
    read(&mut m, "x", (0.0, None), (10.0, Some(60)));
    let mut stale = m.db.automation.config.clone();
    stale.accounts[0].participate = false;
    assert!(m.check_relay_edit(&stale).is_err());
    assert_eq!(
        m.leave_relay("c", None, false).unwrap()["relay_leave"]["state"],
        "switched"
    );
    assert_eq!(signed_in(&m, "claude"), "d");
    assert!(!m.rule("c").unwrap().participate);
    assert_eq!(m.rule("c").unwrap().order, Order::ResetOnly);
    assert!(!m.holding("claude"));
    assert!(m.reset_job.is_none());
    assert_eq!(m.db.accounts.len(), 3);
    m.activate_by_person("c", true).unwrap();
    read(&mut m, "c", (99.5, Some(2)), (40.0, Some(80)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "c");
    assert_eq!(
        m.relay_fallback_order(m.signed_in("claude").unwrap()),
        ["d"]
    );
    assert_eq!(m.strategy_snapshot()["next_claude"], "d");
    assert_eq!(m.strategy_snapshot()["manual_code"], "c");
    assert!(queue(&m, "claude")["switch_back"].is_null());
    let card = grant(json!(["five_hour"]), None);
    m.quota.record_reading(
        "c",
        (100.0, Some(now() + 2 * H)),
        (40.0, Some(now() + 80 * H)),
        None,
        Some(&card),
        now(),
    );
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "d");
    assert!(!m.rule("c").unwrap().participate);
    assert_eq!(m.rule("c").unwrap().order, Order::ResetOnly);
    assert!(
        m.relay_fallback_order(m.signed_in("claude").unwrap())
            .is_empty()
    );
    assert!(m.reset_job.is_none());
    assert!(m.db.automation.manual_code.is_none());
}

#[test]
fn manual_code_waits_for_queue_recovery_while_order_is_held_and_never_joins() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("queued", "team"), ("manual", "team")]);
    let mut config = rules(&[("queued", Order::SwitchOnly), ("manual", Order::SwitchOnly)]);
    config[1].participate = false;
    relay(&mut m, false, true, config);
    read(&mut m, "queued", (98.0, Some(1)), (40.0, Some(60)));
    read(&mut m, "manual", (0.0, None), (40.0, Some(70)));
    m.activate_by_person("manual", true).unwrap();
    tick(&mut m);
    assert!(!m.rule("manual").unwrap().participate);
    read(&mut m, "manual", (100.0, Some(2)), (40.0, Some(70)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "manual");
    assert!(m.relay_fallback_order(m.signed_in("claude").unwrap()).is_empty());
    assert!(m.strategy_snapshot()["next_claude"].is_null());
    assert_eq!(m.strategy_snapshot()["depleted_claude"], true);
    assert!(queue(&m, "claude")["switch_back"].is_null());
    assert!(m.holding("claude"));
    read(&mut m, "queued", (0.0, None), (40.0, Some(60)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "queued");
    assert!(!m.rule("manual").unwrap().participate);
    assert_eq!(m.relay_order("claude"), ["queued"]);
    read(&mut m, "manual", (0.0, None), (20.0, Some(70)));
    read(&mut m, "queued", (100.0, Some(1)), (40.0, Some(60)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "queued");
}

#[test]
fn manual_code_without_a_rule_uses_fresh_quota_and_survives_restart() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("a", "team"), ("b", "team"), ("x", "team")]);
    relay(
        &mut m,
        false,
        true,
        rules(&[("a", Order::SwitchOnly), ("b", Order::SwitchOnly)]),
    );
    m.auto_order_command("claude", "off").unwrap();
    m.activate_by_person("x", true).unwrap();
    assert!(m.rule("x").is_none());
    drop(m);
    let mut m = f.manager();
    m.native_override = Some(f.native());
    assert_eq!(m.db.automation.manual_code.as_deref(), Some("x"));
    assert_eq!(m.quota_line(m.signed_in("claude").unwrap()), Some(0.0));
    read(&mut m, "a", (97.0, Some(1)), (10.0, Some(60)));
    read(&mut m, "b", (20.0, Some(1)), (10.0, Some(60)));
    m.quota
        .record_claude("x", Some(now() + H), 100.0, now() - 301);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "x");
    m.mod_report(crate::claude_mod::Report {
        limited: true,
        windows: vec![],
        model: None,
    });
    assert!(m.quota.requested("x"));
    read(&mut m, "x", (25.0, Some(1)), (100.0, Some(60)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    assert!(m.rule("x").is_none());
    assert!(m.db.automation.manual_code.is_none());
}

#[test]
fn manual_code_is_distinct_from_an_idle_removal_and_respects_the_master_switch() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("a", "team"), ("b", "team")]);
    let config = rules(&[("a", Order::SwitchOnly), ("b", Order::SwitchOnly)]);
    relay(&mut m, false, true, config.clone());
    m.client_running = |_| false;
    read(&mut m, "a", (30.0, Some(1)), (40.0, Some(60)));
    read(&mut m, "b", (100.0, Some(1)), (40.0, Some(60)));
    m.leave_relay("a", None, false).unwrap();
    read(&mut m, "a", (100.0, Some(1)), (40.0, Some(60)));
    read(&mut m, "b", (10.0, Some(1)), (40.0, Some(60)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    assert!(
        m.relay_fallback_order(m.signed_in("claude").unwrap())
            .is_empty()
    );
    m.activate_by_person("b", true).unwrap();
    m.activate_by_person("a", true).unwrap();
    m.stop_strategy("claude", true).unwrap();
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    assert!(m.strategy_snapshot()["manual_code"].is_null());
    assert!(
        m.relay_fallback_order(m.signed_in("claude").unwrap())
            .is_empty()
    );
    relay(&mut m, false, true, config);
    assert!(m.db.automation.manual_code.is_none());
}

#[test]
fn manual_code_fable_zero_only_matters_when_in_use_and_skips_depleted_fable_targets() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("a", "team"), ("b", "team"), ("x", "team")]);
    relay(
        &mut m,
        false,
        true,
        rules(&[("a", Order::SwitchOnly), ("b", Order::SwitchOnly)]),
    );
    m.activate_by_person("x", true).unwrap();
    for (id, used) in [("a", 99.), ("b", 25.), ("x", 100.)] {
        m.quota.record_reading(
            id,
            (60., Some(now() + H)),
            (40., Some(now() + 50 * H)),
            Some(used),
            None,
            now(),
        );
    }
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "x");
    m.claude_mod.fable_at = Some(now());
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    assert!(m.rule("x").is_none());
}

#[test]
fn relay_leave_standby_off_and_last_idle_keep_native_login_and_switch() {
    for enabled in [true, false] {
        let f = Fixture::new();
        let mut m = f.manager();
        claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-1")]);
        relay(
            &mut m,
            false,
            enabled,
            rules(&[("c", Order::SwitchOnly), ("d", Order::SwitchOnly)]),
        );
        if enabled {
            assert_eq!(
                m.leave_relay("d", None, false).unwrap()["relay_leave"]["state"],
                "removed"
            );
            m.client_running = |_| false;
        }
        assert_eq!(
            m.leave_relay("c", None, false).unwrap()["relay_leave"]["state"],
            if enabled { "retained" } else { "removed" }
        );
        assert_eq!(signed_in(&m, "claude"), "c");
        assert_eq!(m.db.automation.config.enabled.claude, enabled);
        assert!(!m.rule("c").unwrap().participate);
        assert_eq!(m.db.accounts.len(), 2);
    }
}

#[test]
fn relay_leave_unknown_quota_rechecks_and_failed_handoff_keeps_membership() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("c", "org-1"), ("d", "org-2")]);
    relay(
        &mut m,
        false,
        true,
        rules(&[("c", Order::SwitchOnly), ("d", Order::SwitchOnly)]),
    );
    assert_eq!(
        m.leave_relay("c", None, false).unwrap()["relay_leave"]["token"],
        "quota"
    );
    assert!(m.rule("c").unwrap().participate);
    read(&mut m, "d", (0.0, None), (20.0, Some(80)));
    assert!(
        m.relay_fallback_order(m.signed_in("claude").unwrap())
            .is_empty()
    );
    m.platform.vault_write("d", &json!("broken")).unwrap();
    assert!(m.leave_relay("c", Some("quota"), false).is_err());
    assert!(m.rule("c").unwrap().participate);
    assert_eq!(signed_in(&m, "claude"), "c");
}

// Capacity protection: both windows are fresh, two logins have usable weeks and the rest are spent.
fn capacity_case(org: &str) -> (Fixture, Accounts) {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(&f, &mut m, &[("a", "team"), ("b", org), ("c", "team")]);
    relay(
        &mut m,
        false,
        true,
        ["a", "b", "c"]
            .iter()
            .map(|id| rule(id, Order::SwitchOnly, 0))
            .collect(),
    );
    read(&mut m, "a", (1., Some(3)), (92., Some(104)));
    read(&mut m, "b", (0., Some(2)), (58., Some(132)));
    read(&mut m, "c", (0., Some(4)), (100., Some(27)));
    (f, m)
}
fn active_code(m: &mut Accounts) {
    m.mod_report(crate::claude_mod::Report {
        limited: false,
        windows: vec![],
        model: Some("claude-opus".into()),
    });
}

#[test]
fn capacity_preserves_the_small_week_only_during_local_work_and_records_why() {
    let (_f, mut m) = capacity_case("team");
    let q = queue(&m, "claude");
    assert_eq!(q["accounts"][0]["id"], "b");
    assert!(
        q["accounts"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("备用")
    );
    assert!(q["switch_back"].is_null());
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    active_code(&mut m);
    assert_eq!(m.switch_back("claude").unwrap().target, "b");
    m.db.automation.last_switch.claude = Some(now() - 1200);
    assert_eq!(m.switch_back("claude").unwrap().waiting, Some("stay"));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    m.db.automation.last_switch.claude = Some(now() - 1801);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    tick(&mut m);
    assert!(m.switch_back("claude").is_none());
    assert_eq!(m.strategy_snapshot()["next_claude"], "a");
    let h = m.reset_history(None, None, None).unwrap();
    assert!(
        h["entries"][0]["message"]
            .as_str()
            .unwrap()
            .contains("备用")
    );
    assert!(m.db.reset_attempts.is_empty());
}

#[test]
fn capacity_honors_manual_control_idle_and_organization() {
    let (_f, mut m) = capacity_case("other");
    active_code(&mut m);
    assert!(m.switch_back("claude").is_none());
    assert!(
        m.relay_fallback_order(m.signed_in("claude").unwrap())
            .is_empty()
    );
    let (_f, mut m) = capacity_case("team");
    active_code(&mut m);
    assert!(m.switch_back("claude").is_some());
    m.automation.code_activity = Some(("a".into(), now() - 301));
    assert!(m.switch_back("claude").is_none());
    m.automation.code_activity = Some(("b".into(), now()));
    assert!(m.switch_back("claude").is_none());
    active_code(&mut m);
    m.db.automation.config.accounts[0].order = Order::ResetOnly;
    assert!(m.switch_back("claude").is_none());
    m.db.automation.config.accounts[0].order = Order::SwitchOnly;
    m.hold("claude");
    assert_eq!(m.relay_order("claude"), ["a", "b", "c"]);
    assert!(m.switch_back("claude").is_none());
    m.auto_order_command("claude", "off").unwrap();
    assert_eq!(m.relay_order("claude"), ["a", "b", "c"]);
    assert!(m.switch_back("claude").is_none());
}

#[test]
fn capacity_counts_only_fresh_usable_accounts_and_respects_fable() {
    let (_f, mut m) = capacity_case("team");
    let rich = |m: &Accounts| m.relay_order("claude")[0] == "b";
    active_code(&mut m);
    assert!(rich(&m));
    read(&mut m, "c", (0., Some(4)), (0., Some(150)));
    assert!(!rich(&m)); // plenty of capacity
    read(&mut m, "c", (99., Some(4)), (96., Some(150)));
    assert!(rich(&m)); // three usable, still less than two full windows
    m.quota.record_reading(
        "b",
        (0., Some(now() + H)),
        (58., Some(now() + 132 * H)),
        None,
        None,
        now() - 301,
    );
    // Still counted, but no account to move to until it is read again.
    assert!(rich(&m));
    assert_eq!(m.switch_back("claude").unwrap().waiting, Some("reading"));
    m.quota.record_reading(
        "b",
        (0., Some(now() + H)),
        (58., Some(now() + 132 * H)),
        Some(100.),
        None,
        now(),
    );
    m.claude_mod.fable_at = Some(now());
    assert!(!rich(&m));
    assert!(m.switch_back("claude").is_none());
    assert_eq!(m.strategy_snapshot()["next_claude"], "c");
    m.claude_mod.fable_at = Some(now() - 1800);
    assert!(m.switch_back("claude").is_none());
    m.claude_mod.fable_at = None;
    m.db.automation.config.accounts[1].participate = false;
    assert_eq!(m.relay_order("claude"), ["a", "c"]);
    assert!(m.switch_back("claude").is_none());
}

/// c's five hours ran out and have just reset; the reading that says so is still to come.
fn just_reset(m: &mut Accounts, id: &str, week_used: f64) {
    m.quota.record_reading(
        id,
        (90., Some(now() - 10)),
        (week_used, Some(now() + 150 * H)),
        None,
        None,
        now() - 120,
    );
}

#[test]
fn capacity_counts_an_account_whose_window_just_reset() {
    let (_f, mut m) = capacity_case("team");
    active_code(&mut m);
    // With c back a, b and c hold more than two full windows: nothing to protect.
    just_reset(&mut m, "c", 50.);
    assert_eq!(m.relay_order("claude")[0], "a");
    assert!(m.switch_back("claude").is_none());
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    // An old reading counts for as long as the queue is ranked by it.
    m.quota.record_reading(
        "c",
        (0., Some(now() + H)),
        (50., Some(now() + 150 * H)),
        None,
        None,
        now() - 900,
    );
    assert_eq!(m.relay_order("claude")[0], "a");
    assert!(m.switch_back("claude").is_none());
}

#[test]
fn capacity_moves_only_on_fresh_readings() {
    let (_f, mut m) = capacity_case("team");
    active_code(&mut m);
    just_reset(&mut m, "b", 58.);
    assert_eq!(m.relay_order("claude")[0], "b");
    assert_eq!(m.switch_back("claude").unwrap().waiting, Some("reading"));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    read(&mut m, "b", (0., Some(5)), (58., Some(132)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
}

#[test]
fn claude_does_not_switch_back_before_every_account_was_read_once() {
    let (f, mut m) = capacity_case("team");
    read(&mut m, "c", (0., Some(4)), (50., Some(150)));
    active_code(&mut m);
    assert!(m.switch_back("claude").is_none());
    // The service starts again: a and b are read first, and look short without c.
    drop(m);
    let mut m = f.manager();
    m.native_override = Some(f.native());
    m.client_running = |_| true;
    read(&mut m, "a", (1., Some(3)), (92., Some(104)));
    read(&mut m, "b", (0., Some(2)), (58., Some(132)));
    active_code(&mut m);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    read(&mut m, "c", (0., Some(4)), (50., Some(150)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    // Read and spent, c leaves two accounts that are short.
    read(&mut m, "c", (0., Some(4)), (100., Some(27)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
}

/// The queue left a (its week resets in `hours`) for b to keep a's quota as a backup; then c came back
/// and nothing is short any more. The shortest stay on b has passed.
fn reserve_case(hours: u64) -> (Fixture, Accounts) {
    let (f, mut m) = capacity_case("team");
    // Two points an hour over the last day: a's week is not pressed with more than 7.5 h of slack.
    let mut demand = crate::claude_capacity::Demand::new(now() - 24 * H);
    demand.add(now() - H, 48.);
    m.db.automation.claude_demand = Some(demand);
    read(&mut m, "a", (1., Some(3)), (92., Some(hours)));
    active_code(&mut m);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    tick(&mut m);
    read(&mut m, "c", (0., Some(4)), (50., Some(150)));
    settled(&mut m);
    (f, m)
}
fn settled(m: &mut Accounts) {
    m.db.automation.last_switch.claude = Some(now() - 1801);
    m.automation.back_after.clear();
}

#[test]
fn an_account_left_as_a_backup_is_not_switched_back_to_until_its_week_presses() {
    let (f, mut m) = reserve_case(30);
    assert_eq!(m.relay_order("claude")[0], "a");
    assert!(queue(&m, "claude")["switch_back"].is_null());
    assert!(
        queue(&m, "claude")["accounts"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("留作备用")
    );
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    // Nor is it shown as waiting for its five hours to refill.
    read(&mut m, "a", (100., Some(3)), (92., Some(30)));
    assert!(queue(&m, "claude")["switch_back"].is_null());
    // Kept over a restart.
    drop(m);
    let mut m = f.manager();
    m.native_override = Some(f.native());
    m.client_running = |_| true;
    read(&mut m, "a", (1., Some(3)), (92., Some(30)));
    read(&mut m, "b", (0., Some(2)), (58., Some(132)));
    read(&mut m, "c", (0., Some(4)), (50., Some(150)));
    tick(&mut m);
    settled(&mut m);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    // About four hours of slack left: used up now, though b is less than six hours behind.
    read(&mut m, "a", (1., Some(3)), (92., Some(8)));
    read(&mut m, "b", (0., Some(2)), (58., Some(30)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    tick(&mut m);
    assert!(m.db.automation.claude_reserve.is_none());
}

#[test]
fn a_backup_yields_to_a_more_pressed_account_and_to_the_line() {
    // c has almost no slack and comes before a: it is used first.
    let (_f, mut m) = reserve_case(30);
    read(&mut m, "c", (0., Some(4)), (50., Some(27)));
    assert_eq!(m.relay_order("claude")[..2], ["c", "a"]);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "c");
    // With the others at their lines the backup is what it was kept for.
    let (_f, mut m) = reserve_case(30);
    read(&mut m, "c", (0., Some(4)), (100., Some(150)));
    read(&mut m, "b", (100., Some(2)), (58., Some(132)));
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
}

#[test]
fn a_backup_lasts_until_its_week_resets_or_the_person_steps_in() {
    let (_f, mut m) = reserve_case(30);
    m.db.automation.claude_reserve.as_mut().unwrap().until = now();
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    let (_f, mut m) = reserve_case(30);
    m.hold_after_drag("claude").unwrap();
    assert!(m.db.automation.claude_reserve.is_none());
}

#[test]
fn fable_use_is_remembered_over_a_restart() {
    let (f, mut m) = back_case(|_, m| {
        m.mod_report(crate::claude_mod::Report {
            limited: false,
            windows: vec![],
            model: Some("claude-fable-5-2".into()),
        });
        fable_low(m, "d");
    });
    assert_eq!(signed_in(&m, "claude"), "c");
    tick(&mut m);
    drop(m);
    // d's Fable week is spent: going back to it would only have the next Fable request leave it.
    let mut m = f.manager();
    m.native_override = Some(f.native());
    m.client_running = |_| true;
    read(&mut m, "c", (10.0, Some(3)), (10.0, Some(150)));
    fable_low(&mut m, "d");
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "c");
}
fn fable_low(m: &mut Accounts, id: &str) {
    m.quota.record_reading(
        id,
        (0.0, None),
        (40.0, Some(now() + 20 * H)),
        Some(98.0),
        None,
        now(),
    );
}

#[test]
fn capacity_uses_the_same_target_at_the_line_in_the_queue_and_for_desktop_retry() {
    let (_f, mut m) = capacity_case("team");
    read(&mut m, "a", (100., Some(2)), (92., Some(104)));
    read(&mut m, "c", (1., Some(2)), (92., Some(108)));
    let a = m.signed_in("claude").unwrap();
    assert_eq!(m.relay_fallback_order(a), ["b", "c"]);
    assert_eq!(m.strategy_snapshot()["next_claude"], "b");
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    assert_eq!(m.strategy_snapshot()["next_claude"], "c");
    assert!(m.db.reset_attempts.is_empty());
}

#[test]
fn capacity_threshold_follows_elapsed_demand_across_restarts() {
    let (f, mut m) = capacity_case("team");
    let t = now();
    let sample = |m: &mut Accounts, id: &str, at: u64, used: f64| {
        m.quota.record_reading(
            id,
            (used, Some(t + 2 * H)),
            (used, Some(t + 100 * H)),
            None,
            None,
            at,
        );
        m.order_sample(id);
    };
    m.db.automation.claude_demand = Some(crate::claude_capacity::Demand::new(t - 7 * 86400));
    sample(&mut m, "b", t - 600, 1.);
    sample(&mut m, "b", t - 300, 51.);
    sample(&mut m, "a", t - 600, 1.);
    sample(&mut m, "a", t - 300, 31.);
    sample(&mut m, "a", t - 300, 31.);
    sample(&mut m, "a", t, 0.);
    let expected = 0.65 * 30. / 168. + 0.35 * 30. / 24.;
    let reopened = f.manager();
    assert!((reopened.db.automation.claude_demand.unwrap().pace(t) - expected).abs() < 1e-8);
}

#[test]
fn capacity_bootstraps_only_local_consumption_and_responds_to_new_history() {
    let (_f, mut m) = capacity_case("team");
    let t = now();
    m.db.activity.since = t - 7 * 86400;
    let mut old = crate::habit::Seen {
        at: t - 3600,
        resets_at: Some(t + 3600),
        remaining: 100.,
    };
    for _ in 1..=4 {
        let new = crate::habit::Seen {
            at: old.at + 300,
            remaining: old.remaining - 25.,
            ..old
        };
        assert!(m.db.activity.reading("a", &old, &new));
        old = new;
    }
    m.order_sample("a");
    // 100 five-hour points × the cold-start ratio of 0.15 puts us above the pace floor.
    let expected = 0.65 * 15. / 168. + 0.35 * 15. / 24.;
    assert!((m.db.automation.claude_demand.as_ref().unwrap().pace(t) - expected).abs() < 1e-8);
    // A has ~26 h slack. With light use, 15 points on B can last longer than this.
    read(&mut m, "a", (1., Some(3)), (92., Some(30)));
    assert_eq!(m.relay_order("claude")[0], "a");
    m.db.automation.claude_demand.as_mut().unwrap().add(t, 60.);
    assert_eq!(m.relay_order("claude")[0], "b");
    read(&mut m, "a", (1., Some(3)), (92., Some(6)));
    assert_eq!(m.relay_order("claude")[0], "a");
}

#[test]
fn capacity_can_only_promote_a_usable_team_member_for_a_retry() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(
        &f,
        &mut m,
        &[("c", "team"), ("a", "team"), ("b", "team"), ("x", "other")],
    );
    relay(
        &mut m,
        false,
        true,
        ["a", "b", "c", "x"]
            .iter()
            .map(|id| rule(id, Order::SwitchOnly, 0))
            .collect(),
    );
    read(&mut m, "a", (1., Some(3)), (92., Some(104)));
    read(&mut m, "b", (0., Some(2)), (58., Some(132)));
    read(&mut m, "c", (0., Some(4)), (100., Some(27)));
    read(&mut m, "x", (0., Some(4)), (30., Some(160)));
    assert_eq!(m.strategy_snapshot()["next_claude"], "a");
    assert_eq!(
        m.relay_fallback_order(m.signed_in("claude").unwrap()),
        ["b", "a"]
    );
}

/// b signed in, a the account the Desktop itself is signed in with; one Team.
fn code_case(f: &Fixture, a_week: f64) -> Accounts {
    let mut m = f.manager();
    claude_accounts(f, &mut m, &[("b", "org-1"), ("a", "org-1")]);
    relay(
        &mut m,
        false,
        true,
        rules(&[("b", Order::SwitchOnly), ("a", Order::SwitchOnly)]),
    );
    read(&mut m, "b", (6.0, Some(3)), (23.0, Some(100)));
    read(&mut m, "a", (49.0, Some(2)), (a_week, Some(20)));
    m.claude_desktop_relay = crate::claude_desktop_relay::Runtime::detached();
    look(&mut m, true);
    m
}
fn look(m: &mut Accounts, force: bool) {
    let desk = DesktopIdentity {
        account_uuid: "a".into(),
        org_uuid: Some("org-1".into()),
        display: "a".into(),
    };
    m.sync_code_relay(
        force,
        Some(&desk),
        Some(desk.account_uuid.clone()),
        desk.org_uuid.clone(),
        None,
    );
}
fn code_lease(m: &Accounts) -> Value {
    m.claude_desktop_relay
        .exchange("/v1/lease", &json!({"exclude": [], "coordinate": true}))
}
const LONG: std::time::Duration = std::time::Duration::from_secs(15);

/// 12-22: a's week ran out, the relay moved to b, b's login was refused and could not be renewed.
/// From then on requests went out on the Desktop's own login, a's: "out of quota", while AuthBaton
/// showed b in use.
#[test]
fn a_selected_account_to_sign_in_again_never_hands_its_requests_to_the_desktops_other_login() {
    let f = Fixture::new();
    let mut m = code_case(&f, 100.0);
    assert_eq!(code_lease(&m)["id"], "b");
    let b = m.index("b").unwrap();
    m.db.accounts[b].state = "reauth".into();
    look(&mut m, false);
    let stopped = code_lease(&m);
    assert_eq!(stopped["blocked"], true);
    assert_eq!(
        stopped["message"],
        "b 需要重新登录。队列里 a 的额度已见底。请在 AuthBaton 重新登录 b，或换到别的账号。"
    );
    // With quota left on a, the queue takes the request over.
    read(&mut m, "a", (49.0, Some(2)), (40.0, Some(20)));
    look(&mut m, false);
    assert_eq!(code_lease(&m)["id"], "a");
    // Signed in again, b is back at once.
    m.db.accounts[b].state = "saved".into();
    look(&mut m, false);
    assert_eq!(code_lease(&m)["id"], "b");
}

#[test]
fn a_selected_login_that_cannot_be_read_leaves_the_code_tab_to_the_queue_and_is_soon_read_again() {
    let f = Fixture::new();
    let mut m = code_case(&f, 40.0);
    let store = m
        .native_override
        .as_ref()
        .unwrap()
        .directory
        .join(".credentials.json");
    let saved = fs::read(&store).unwrap();
    fs::write(&store, b"{").unwrap();
    look(&mut m, true);
    m.claude_desktop_relay.age_missing(LONG);
    // Nobody asked for it yet: it is not read again before the usual round.
    assert!(!m.poll_claude_desktop_relay());
    assert_eq!(code_lease(&m)["id"], "a");
    fs::write(&store, &saved).unwrap();
    // A request went without it: it is read again on the next tick, and three seconds apart at most.
    assert!(m.poll_claude_desktop_relay());
    assert_eq!(code_lease(&m)["id"], "a");
    assert!(!m.poll_claude_desktop_relay());
    look(&mut m, true);
    assert_eq!(code_lease(&m)["id"], "b");
    m.relay_wait_sync = None;
    assert!(
        m.poll_claude_desktop_relay(),
        "the request from before it was back"
    );
    m.relay_wait_sync = None;
    assert!(!m.poll_claude_desktop_relay());

    // Its access ran out before the next came in, and nobody else can serve.
    let mut expired: Value = serde_json::from_slice(&saved).unwrap();
    expired["claudeAiOauth"]["expiresAt"] = json!((now() + 20) * 1000);
    write_json(&store, &expired).unwrap();
    relay(
        &mut m,
        false,
        false,
        rules(&[("b", Order::SwitchOnly), ("a", Order::SwitchOnly)]),
    );
    look(&mut m, true);
    m.claude_desktop_relay.age_missing(LONG);
    let words = code_lease(&m)["message"].as_str().unwrap().to_string();
    assert!(words.contains("登录已到期，还没续上"), "{words}");
    assert!(words.contains("Claude 自动接力没开"), "{words}");
}

#[test]
fn a_stopped_request_tells_what_the_queue_holds() {
    let f = Fixture::new();
    let mut m = f.manager();
    claude_accounts(
        &f,
        &mut m,
        &[
            ("b", "org-1"),
            ("a", "org-1"),
            ("c", "org-1"),
            ("x", "org-2"),
        ],
    );
    let note = |m: &Accounts| m.no_fallback_note(m.signed_in("claude").unwrap());
    let of = |m: &mut Accounts, ids: &[&str]| {
        let all: Vec<_> = ids.iter().map(|id| (*id, Order::SwitchOnly)).collect();
        relay(m, false, true, rules(&all));
    };
    of(&mut m, &["a"]);
    assert!(note(&m).contains("它没参与自动接力"));
    of(&mut m, &["b", "x"]);
    assert_eq!(note(&m), "接力队列里没有同 Team 的其他账号。");
    of(&mut m, &["b", "a", "x"]);
    assert_eq!(note(&m), "队列里的 a 现在也不能用。");
    of(&mut m, &["b", "a", "c", "x"]);
    read(&mut m, "a", (10.0, Some(2)), (100.0, Some(20)));
    assert_eq!(note(&m), "队列里另外 2 个账号现在也不能用。");
    read(&mut m, "c", (100.0, Some(2)), (10.0, Some(20)));
    assert_eq!(note(&m), "队列里另外 2 个账号额度都已见底。");
}

// 12-24: an account went to 100% while its last query still said 6% left. The usage endpoint had
// limited the queries for 15 minutes, and the responses that said 99% only asked for another one.

fn limited_get(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    Ok((429, json!({"error":{"type":"rate_limit_error"}})))
}
/// A query answered ten seconds ago, so that a response of this second is the later one.
fn earlier(m: &mut Accounts, id: &str, five: f64) {
    let time = now();
    m.quota.record_reading(
        id,
        (five, Some(time + 2 * H)),
        (88.0, Some(time + 100 * H)),
        None,
        None,
        time - 10,
    );
}
/// b signed in with 6% of its five hours left and queries limited, a fresh; both at 1%.
fn limited_case(f: &Fixture, order: Order) -> Accounts {
    let mut m = code_case(f, 40.0);
    relay(
        &mut m,
        false,
        true,
        vec![rule("b", order, 1), rule("a", Order::SwitchOnly, 1)],
    );
    read(&mut m, "a", (0.0, Some(4)), (74.0, Some(120)));
    earlier(&mut m, "b", 94.0);
    look(&mut m, true);
    let b = m.bundle(&m.db.accounts[m.index("b").unwrap()]).unwrap();
    m.quota.claude_transport = Some(limited_get);
    m.quota.start_claude(
        "b",
        crate::quota::ClaudeAccess::from_bundle(&b),
        Some(1.0),
        now(),
    );
    m.quota.stop(now());
    m.finish_quota();
    m
}
fn response(m: &mut Accounts, status: u16, five: f64, week: f64) {
    m.claude_desktop_relay.exchange(
        "/v1/outcome",
        &json!({"id":"b","status":status,"model":"claude-opus-5-6","ms":0,"rl_5h":five,"rl_7d":week}),
    );
    m.poll_claude_desktop_relay();
}

#[test]
fn a_model_response_at_the_line_moves_the_login_while_queries_are_limited() {
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::SwitchOnly);
    assert!(m.quota.limited("b", now()));
    m.automation.next_check = now() + 60;
    response(&mut m, 200, 0.98, 0.88);
    assert!(m.automation.next_check > now());
    m.automation_tick();
    assert_eq!(signed_in(&m, "claude"), "b");
    // Above 90% it no longer asks for a query with every response.
    assert!(!m.quota.requested("b"));
    response(&mut m, 200, 0.99, 0.88);
    m.automation_tick();
    assert_eq!(signed_in(&m, "claude"), "a");
    assert_eq!(m.db.automation.latches["b"].threshold, 1);
}

#[test]
fn a_model_response_cannot_reopen_an_episode_or_pass_over_a_card_being_read() {
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::ResetFirst);
    // After a reset only a query tells whether the account is still at its line.
    m.db.automation.latches.insert(
        "b".into(),
        crate::automation::Latch {
            request_id: "r".into(),
            created_at: now() - 1,
            since: now() - 1,
            threshold: 1,
            kind: crate::automation::LatchKind::Reset,
        },
    );
    response(&mut m, 200, 1.0, 0.88);
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    assert!(m.db.automation.latches.contains_key("b"));
    m.db.automation.latches.clear();
    // The query that lists b's cards is out.
    let b = m.bundle(&m.db.accounts[m.index("b").unwrap()]).unwrap();
    m.quota.start_claude(
        "b",
        crate::quota::ClaudeAccess::from_bundle(&b),
        Some(1.0),
        now(),
    );
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "b");
    m.quota.stop(now());
    // It could not be read: the other account takes over.
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
}

#[test]
fn an_account_left_in_the_middle_of_a_request_ends_its_episode_and_spends_no_card() {
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::SwitchFirst);
    // The Code tab's request on b was refused and went through on a.
    m.claude_desktop_relay.exchange(
        "/v1/outcome",
        &json!({"id":"b","status":429,"rl_status":"rejected","ms":0,"rl_5h":1.0,"rl_7d":0.88}),
    );
    m.claude_desktop_relay.exchange(
        "/v1/outcome",
        &json!({"id":"a","status":200,"switched":true,"ms":0,"rl_5h":0.0,"rl_7d":0.74}),
    );
    m.poll_claude_desktop_relay();
    assert_eq!(signed_in(&m, "claude"), "a");
    let latch = &m.db.automation.latches["b"];
    assert_eq!(
        (latch.kind, latch.threshold),
        (crate::automation::LatchKind::Switch, 1)
    );
    // Its card is readable again: the strategy leaves it alone.
    m.quota.record_reading(
        "b",
        (100.0, Some(now() + H)),
        (88.0, Some(now() + 100 * H)),
        None,
        Some(&grant(json!(["five_hour", "seven_day"]), None)),
        now(),
    );
    tick(&mut m);
    assert!(m.reset_job.is_none() && m.db.reset_attempts.is_empty());
    // One whose rule is a card first keeps that, though the login has moved on.
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::ResetFirst);
    let b = m.db.accounts[m.index("b").unwrap()].clone();
    m.quota.observe_response("b", [100.0, 88.0], now());
    assert!(m.left_at_line(&b).is_none());
}

#[test]
fn a_latched_account_is_no_place_to_go_on_the_word_of_a_response() {
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::SwitchOnly);
    let target = |m: &Accounts| m.strategy_snapshot()["next_claude"].clone();
    assert_eq!(target(&m), "a");
    earlier(&mut m, "a", 100.0);
    m.db.automation.latches.insert(
        "a".into(),
        crate::automation::Latch {
            request_id: "s".into(),
            created_at: now() - 5,
            since: now() - 5,
            threshold: 1,
            kind: crate::automation::LatchKind::Switch,
        },
    );
    m.quota.observe_response("a", [0.0, 74.0], now());
    assert!(target(&m).is_null());
    // Nor on the word of a query from before it was left, which still showed something.
    earlier(&mut m, "a", 94.0);
    assert!(target(&m).is_null());
    read(&mut m, "a", (0.0, Some(4)), (74.0, Some(120)));
    assert_eq!(target(&m), "a");
}

#[test]
fn a_card_used_while_the_code_tab_went_on_elsewhere_brings_it_back() {
    fn claim(
        _: &crate::claude_resets::Access,
        request: &crate::claude_resets::Request,
    ) -> Result<(u16, Value)> {
        Ok((
            200,
            match request {
                crate::claude_resets::Request::Status => {
                    grant(json!(["five_hour", "seven_day"]), None)
                }
                _ => json!({"result":"reset"}),
            },
        ))
    }
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::ResetFirst);
    m.claude_reset_transport = Some(claim);
    let card = grant(json!(["five_hour", "seven_day"]), None);
    let time = now();
    m.quota.record_reading(
        "b",
        (100.0, Some(time + 2 * H)),
        (88.0, Some(time + 100 * H)),
        None,
        Some(&card),
        time,
    );
    tick(&mut m);
    assert!(m.reset_job.is_some());
    // Refused on b meanwhile, the request went through on a.
    for outcome in [
        json!({"id":"b","status":429,"rl_status":"rejected","ms":0,"rl_5h":1.0,"rl_7d":0.88}),
        json!({"id":"a","status":200,"switched":true,"ms":0,"rl_5h":0.0,"rl_7d":0.74}),
    ] {
        m.claude_desktop_relay.exchange("/v1/outcome", &outcome);
    }
    m.poll_claude_desktop_relay();
    assert_eq!(m.claude_desktop_relay.leased_id().as_deref(), Some("a"));
    m.finish_reset();
    m.poll_claude_desktop_relay();
    assert_eq!(m.db.reset_attempts.len(), 1);
    assert_eq!(signed_in(&m, "claude"), "b");
    assert_eq!(m.claude_desktop_relay.leased_id().as_deref(), Some("b"));
}

#[test]
fn only_a_limited_response_asks_for_a_query() {
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::SwitchOnly);
    earlier(&mut m, "b", 90.0);
    m.claude_mod.last_query = 0;
    // Its own numbers are enough: a query with every response is what got the queries limited.
    response(&mut m, 200, 0.95, 0.88);
    assert!(!m.quota.requested("b"));
    // Refused with quota left, as when Fable's week is spent: only a query reads that one.
    response(&mut m, 429, 0.95, 0.88);
    assert!(m.quota.requested("b"));
}

#[test]
fn a_person_asking_again_gets_a_query_or_the_reason_there_is_none() {
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::SwitchOnly);
    assert!(m.request_quota(Some("b")).unwrap_err().contains("限流"));
    // Whatever is due, as opening a page asks: nothing is.
    m.request_quota(None).unwrap();
    assert!(!m.quota.requested("a") && !m.quota.is_running("a"));
    // The refresh button asks for each account that can be asked.
    m.refresh_quota("claude").unwrap();
    assert!(m.quota.requested("a") && !m.quota.requested("b"));
    let log = fs::read_to_string(f.root.join("quota-log.jsonl")).unwrap();
    let line: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(line["account"], "b");
    assert_eq!(line["state"], "rate_limited");
    assert_eq!(line["wait"], 900);
    assert_eq!(line["asked"], false);
}

// 12-29: a terminal session answered out of the grace was told to wrap up, and stopped, although
// the queue had an account to go on with.

/// b signed in by the default login, with a reading of moments ago; a beside it. The routine
/// queries are far off.
fn grace_case(f: &Fixture, a_week: f64) -> Accounts {
    let mut m = code_case(f, a_week);
    earlier(&mut m, "b", 6.0);
    m.automation.next_check = now() + 60;
    m
}
/// Whether a report that has been settled was told that the login moves.
fn told(asker: std::thread::JoinHandle<Value>) -> Value {
    asker.join().unwrap()["moves"].clone()
}

#[test]
fn a_terminal_session_in_the_grace_goes_on_once_a_query_has_moved_the_login() {
    let f = Fixture::new();
    let mut m = grace_case(&f, 40.0);
    m.tick_native_grace();
    assert!(!m.quota.requested("b"), "nobody asked");
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    assert!(m.quota.requested("b"));
    m.tick_native_grace();
    assert!(
        m.claude_desktop_relay.grace_pending().is_some(),
        "answered before the query was in"
    );
    read(&mut m, "b", (100.0, Some(3)), (23.0, Some(100)));
    m.tick_native_grace();
    assert!(
        m.claude_desktop_relay.grace_pending().is_some(),
        "answered before the login had moved"
    );
    tick(&mut m);
    assert_eq!(signed_in(&m, "claude"), "a");
    m.tick_native_grace();
    assert_eq!(told(asker), true);
    // The other sessions hold the login they have read for a while: they go on too, and a's quota
    // is not queried for what b's grace said.
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    assert_eq!(told(asker), true);
    assert!(!m.quota.requested("a"));
    // Past that a report is about the login now in use, which has quota left.
    m.claude_mod.change.as_mut().unwrap().at -= 60;
    earlier(&mut m, "a", 49.0);
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    assert!(m.quota.requested("a"));
    read(&mut m, "a", (49.0, Some(2)), (40.0, Some(20)));
    m.tick_native_grace();
    assert_eq!(told(asker), false);
    assert_eq!(signed_in(&m, "claude"), "a");
}

#[test]
fn a_terminal_session_with_nowhere_to_go_is_told_of_the_grace() {
    // Nothing above its line in the queue; the next report of these moments asks for no query.
    let f = Fixture::new();
    let mut m = grace_case(&f, 100.0);
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    read(&mut m, "b", (100.0, Some(3)), (23.0, Some(100)));
    tick(&mut m);
    m.tick_native_grace();
    assert_eq!(told(asker), false);
    assert_eq!(signed_in(&m, "claude"), "b");
    // Known to be at its line: only where to go is looked at, however long the grace lasts.
    let f = Fixture::new();
    let mut m = grace_case(&f, 100.0);
    read(&mut m, "b", (100.0, Some(3)), (23.0, Some(100)));
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    assert_eq!(told(asker), false);
    assert!(!m.quota.requested("b"));
    // Claude's relay is off: nothing would move, so nothing is looked at.
    let f = Fixture::new();
    let mut m = grace_case(&f, 40.0);
    m.db.automation.config.enabled.claude = false;
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    assert_eq!(told(asker), false);
    assert!(!m.quota.requested("b"));
    // The usage endpoint answers no query now.
    let f = Fixture::new();
    let mut m = limited_case(&f, Order::SwitchOnly);
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    m.tick_native_grace();
    assert_eq!(told(asker), false);
    // No reading comes in, for as long as the session waits.
    let f = Fixture::new();
    let mut m = grace_case(&f, 40.0);
    let asker = m.claude_desktop_relay.ask_grace();
    m.tick_native_grace();
    m.native_grace.as_mut().unwrap().0 -= LONG;
    m.tick_native_grace();
    assert_eq!(told(asker), false);
}
