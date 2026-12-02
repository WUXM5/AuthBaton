//! Automatic Claude warm-up through the account service (v0.40): the DB v11 migration, use the
//! service records, who takes part and in what order, a day kept once it started, and sending within
//! a day's span. Synthetic accounts only; the warm-up launcher is a stand-in.
use super::*;
use crate::automation::{Config, Enabled, Order, Rule};
use crate::habit::{self, Snap, Span};
use crate::warmup::Plan;

/// Claude accounts with logins in the vault, the first signed in to Claude Code; each with an
/// automatic plan when `auto`.
fn claudes(f: &Fixture, m: &mut Accounts, ids: &[&str], auto: bool) {
    let native = f.native();
    let mut first = None;
    for (i, id) in ids.iter().enumerate() {
        let mut bundle = claude(id, &format!("SYNTHETIC_REFRESH_{id}"));
        bundle.credential["expiresAt"] = json!((now() + 3600) * 1000);
        f.platform.vault_write(id, &bundle.encoded()).unwrap();
        let mut a = account(id, &bundle, i == 0);
        if auto {
            a.warmup = Some(Plan {
                hour: 6,
                auto: true,
                ..Default::default()
            });
        }
        m.db.accounts.push(a);
        first.get_or_insert(bundle);
    }
    native
        .initialize(&f.platform, first.as_ref().unwrap())
        .unwrap();
    m.native_override = Some(native);
    m.client_running = |_| true;
    m.save().unwrap();
}
fn relay(m: &mut Accounts, on: bool, ids: &[&str]) {
    m.configure_strategy(
        Config {
            enabled: Enabled {
                codex: false,
                claude: on,
            },
            accounts: ids
                .iter()
                .map(|id| Rule {
                    id: (*id).into(),
                    order: Order::SwitchOnly,
                    participate: true,
                    below: 5,
                })
                .collect(),
        },
        true,
    )
    .unwrap();
    // The person's order, whatever the weeks say.
    m.auto_order_command("claude", "off").unwrap();
}
/// Minutes after the 04:00 cut of a clock time.
fn clock(time: &str) -> i32 {
    let (h, min) = time.split_once(':').unwrap();
    (h.parse::<i32>().unwrap() * 60 + min.parse::<i32>().unwrap() - 240).rem_euclid(1440)
}
/// A Monday in 2024.
fn monday() -> i64 {
    (19_750..).find(|d| (d + 4) % 7 == 1).unwrap() + 28
}
/// Four weeks of workdays 10:30–12:30 and 13:30–23:30 before `today`.
fn workdays(m: &mut Accounts, today: i64) {
    // Recorded from the start of the first of those days.
    m.db.activity.since = habit::at(today - 28, 0);
    for day in today - 28..today {
        if habit::weekend(day) {
            continue;
        }
        for (from, to) in [("10:30", "12:30"), ("13:30", "23:30")] {
            for minute in (clock(from)..clock(to)).step_by(10) {
                m.db.activity.turn(None, habit::at(day, minute));
            }
        }
    }
}
/// A reading at `time`: the five-hour window (used, reset time) and a week that has started.
fn read(m: &mut Accounts, id: &str, five: (f64, Option<u64>), week_used: f64, time: u64) {
    m.quota.record_reading(
        id,
        five,
        (week_used, Some(time + 3 * 86400)),
        None,
        None,
        time,
    );
}
fn plan<'a>(m: &'a Accounts, id: &str) -> &'a Plan {
    let a = m.db.accounts.iter().find(|a| a.id == id).unwrap();
    a.warmup.as_ref().or(a.warmup_off.as_ref()).unwrap()
}

#[test]
fn a_v10_database_turns_claude_warmup_on_and_automatic_and_new_accounts_start_so() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["none", "six", "eight", "off"], false);
    let at = |hour| {
        Some(Plan {
            hour,
            ..Default::default()
        })
    };
    m.db.accounts[1].warmup = at(6);
    m.db.accounts[2].warmup = at(8);
    m.db.accounts[3].warmup_off = at(9);
    m.db.accounts.push(account("codex", &codex_bundle(), false));
    let mut old = serde_json::to_value(&m.db).unwrap();
    old["version"] = json!(10);
    old.as_object_mut().unwrap().remove("activity");
    for a in old["accounts"].as_array_mut().unwrap() {
        for key in ["warmup", "warmup_off"] {
            if let Some(plan) = a.get_mut(key).and_then(Value::as_object_mut) {
                assert!(plan.remove("auto").is_some());
            }
        }
    }
    let path = f.root.join("accounts.sqlite3");
    f.platform.save_db(&path, &old).unwrap();
    let mut migrated = f.manager();
    assert_eq!(migrated.db.version, 11);
    let row = |id: &str| migrated.db.accounts.iter().find(|a| a.id == id).unwrap();
    let on = |id: &str| row(id).warmup.as_ref().map(|p| (p.auto, p.hour));
    let off = |id: &str| row(id).warmup_off.as_ref().map(|p| (p.auto, p.hour));
    // Never set: on and automatic. On, at the old default 06:00 or an hour chosen by hand: automatic.
    // Off: stays off, automatic once switched on. Codex has no five-hour window.
    assert_eq!((on("none"), off("none")), (Some((true, 6)), None));
    assert_eq!(on("six"), Some((true, 6)));
    assert_eq!(on("eight"), Some((true, 8)));
    assert_eq!((on("off"), off("off")), (None, Some((true, 9))));
    assert!(row("codex").warmup.is_none() && row("codex").warmup_off.is_none());
    assert!(migrated.db.activity.since + 5 >= now());
    // Written at once, so the next start does not migrate again: an hour chosen afterwards stays.
    assert_eq!(f.platform.load_db(&path).unwrap().unwrap()["version"], 11);
    migrated
        .configure_warmup("eight", true, Some(false), Some(8))
        .unwrap();
    let mut reopened = f.manager();
    assert!(!plan(&reopened, "eight").auto);
    // New accounts: a Claude account starts on and automatic, others without a plan.
    let mut fresh = claude("fresh", "SYNTHETIC_REFRESH_FRESH");
    fresh.identity["accountUuid"] = json!("fresh");
    reopened.save_import(fresh, "", false, None).unwrap();
    let added = reopened
        .db
        .accounts
        .iter()
        .find(|a| a.label == "fresh@example.invalid")
        .unwrap();
    assert!(added.warmup.as_ref().is_some_and(|p| p.auto) && added.warmup_off.is_none());
    assert!(super::warmup_accounts::new_warmup("codex").is_none());
}

#[test]
fn the_day_is_placed_from_the_learned_habit_in_relay_order_and_explained() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a", "b", "c"], true);
    relay(&mut m, true, &["b", "c"]);
    let today = monday();
    workdays(&mut m, today);
    let t = habit::at(today, clock("06:00"));
    for id in ["a", "b", "c"] {
        read(&mut m, id, (0.0, None), 10.0, t);
    }
    let board = m.warmup_board(t);
    // Claude Code's account goes first, then the relay queue.
    let shown = |id: &str| board[id].shown(t).unwrap().clone();
    for (id, rank, start) in [("a", 0, "07:30"), ("b", 1, "08:20"), ("c", 2, "09:10")] {
        let span = shown(id);
        assert_eq!(
            (span.day, span.rank, span.count, span.start),
            (today, rank, 3, habit::at(today, clock(start))),
            "{id}"
        );
        // Each day's last window ends before the next day's start.
        assert_eq!(span.stop, habit::at(today, clock("23:00")));
        assert!(!board[id].skipped);
    }
    assert_eq!(shown("a").snap, Snap::LunchStart);
    assert!(!shown("a").queued && shown("b").queued);
    assert_eq!(
        board["a"].explain,
        "工作日多在 10:30 开工、12:30 午休，排第 1 位，07:30 预热正好午休时回满。"
    );
    assert_eq!(
        board["b"].explain,
        "工作日多在 10:30 开工，排接力第 2 位，比 #1 错开 50 分钟，避免同时见底。"
    );
    // Yesterday was a Sunday with nothing learned yet; tomorrow is a workday again.
    assert_eq!(board["a"].spans.len(), 3);
    assert_eq!(
        board["a"].spans[2].start,
        habit::at(today + 1, clock("07:30"))
    );
    // After the day's stop the next day's start is shown, and expected next.
    let late = habit::at(today, clock("23:30"));
    assert_eq!(board["a"].shown(late).unwrap().day, today + 1);
    assert_eq!(
        board["a"].next(late, None),
        Some(habit::at(today + 1, clock("07:30")))
    );
    // Within the day a running window's reset is next; while none runs one is due now.
    let noon = habit::at(today, clock("12:00"));
    assert_eq!(board["a"].next(noon, Some(noon + 600)), Some(noon + 600));
    assert_eq!(board["a"].next(noon, None), None);
    assert_eq!(board["a"].current(noon).unwrap().day, today);
}

#[test]
fn accounts_are_skipped_for_an_unstarted_week_the_line_login_idleness_and_a_quiet_spell() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a", "week", "line", "login", "spare"], true);
    relay(&mut m, true, &["a", "week", "line", "login"]);
    let today = monday();
    let t = habit::at(today, clock("09:00"));
    read(&mut m, "a", (0.0, None), 10.0, t);
    m.quota
        .record_reading("week", (0.0, None), (0.0, None), None, None, t);
    read(&mut m, "line", (0.0, None), 96.0, t);
    m.db.accounts[3].state = "reauth".into();
    read(&mut m, "spare", (0.0, None), 10.0, t);
    let board = m.warmup_board(t);
    let why = |id: &str| {
        (
            board[id].skipped,
            board[id].explain.as_str(),
            board[id].spans.len(),
        )
    };
    assert_eq!(
        why("week"),
        (
            true,
            "本周 7 天额度还没开始计时，暂不自动预热，避免提前起算。",
            0
        )
    );
    assert_eq!(
        why("line"),
        (true, "7 天额度已到见底线（5%），已跳过自动预热。", 0)
    );
    assert_eq!(
        why("login"),
        (true, "账号认证状态待处理，暂不自动预热。", 0)
    );
    assert_eq!(
        why("spare"),
        (true, "未加入接力且近 7 天未用，已跳过自动预热。", 0)
    );
    assert!(!board["a"].skipped && board["a"].shown(t).unwrap().count == 1);
    // Used in the last 7 days, an account outside the queue takes part after it.
    m.db.activity.used.insert("spare".into(), t - 6 * 86400);
    let board = m.warmup_board(t);
    assert_eq!(board["spare"].shown(t).unwrap().rank, 1);
    assert!(!board["spare"].shown(t).unwrap().queued);
    // Three whole days without any use pause every account until the next use.
    m.db.activity.since = t - 10 * 86400;
    m.db.activity.slots.clear();
    let paused = m.warmup_board(t);
    assert!(paused["a"].skipped && paused["spare"].skipped && paused["a"].spans.is_empty());
    assert_eq!(
        paused["a"].explain,
        "已连续 9 天未使用 Claude，暂缓自动预热，下次使用时自动恢复。"
    );
    m.db.activity.turn(Some("a"), t - 60);
    assert!(!m.warmup_board(t)["a"].skipped);
}

#[test]
fn with_the_relay_off_the_account_in_use_goes_first_then_weeks_resetting_sooner() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a", "b", "c", "manual"], true);
    m.db.accounts[3].warmup.as_mut().unwrap().auto = false;
    workdays(&mut m, monday());
    let t = habit::at(monday(), clock("06:00"));
    for (id, week) in [("a", 5), ("b", 2), ("c", 1), ("manual", 1)] {
        m.quota.record_reading(
            id,
            (0.0, None),
            (10.0, Some(t + week * 86400)),
            None,
            None,
            t,
        );
        m.db.activity.used.insert(id.into(), t - 86400);
    }
    let board = m.warmup_board(t);
    let rank = |id: &str| board[id].shown(t).unwrap().rank;
    assert_eq!((rank("a"), rank("c"), rank("b")), (0, 1, 2));
    // A plan by hand takes no part in the automatic order.
    assert!(!board.contains_key("manual"));
    assert!(board["a"].explain.contains("排第 1 位"));
}

#[test]
fn a_day_whose_first_window_started_keeps_its_place_and_the_others_are_placed_again() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a", "b", "c"], true);
    relay(&mut m, true, &["b", "c"]);
    let today = monday();
    workdays(&mut m, today);
    let t = habit::at(today, clock("07:40"));
    // b's first window of the day is running: the person opened it at 07:00.
    read(
        &mut m,
        "b",
        (10.0, Some(habit::at(today, clock("12:00")))),
        10.0,
        t,
    );
    read(&mut m, "c", (0.0, None), 10.0, t);
    m.warmup_learn(t);
    let kept = plan(&m, "b").fixed.clone().unwrap();
    assert_eq!(
        (kept.day, kept.rank, kept.start),
        (today, 1, habit::at(today, clock("08:20")))
    );
    assert!(plan(&m, "c").fixed.is_none() && plan(&m, "a").fixed.is_none());
    // The queue changes: c, not started yet, moves up; b keeps the day it started.
    relay(&mut m, true, &["c", "b"]);
    m.warmup_learn(t + 60);
    let board = &m.warmup.board;
    assert_eq!(board["b"].shown(t).unwrap(), &kept);
    let c = board["c"].shown(t).unwrap();
    assert_eq!((c.rank, c.start), (1, habit::at(today, clock("08:20"))));
    // Tomorrow b is placed again by the queue.
    assert_eq!(board["b"].spans[2].rank, 2);
    // A warm-up of ours that started the day keeps it too, and the kept day survives a restart.
    m.db.accounts[2].warmup.as_mut().unwrap().sent = Some(t + 120);
    m.warmup_learn(t + 180);
    assert_eq!(plan(&m, "c").fixed.as_ref().unwrap().rank, 1);
    let reopened = f.manager();
    assert_eq!(plan(&reopened, "b").fixed.as_ref(), Some(&kept));
}

static AUTO_SENDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[test]
fn an_automatic_plan_sends_within_its_span_and_its_own_window_is_not_use() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a"], true);
    m.sources.claude_bin = Some(PathBuf::from("/synthetic/claude"));
    m.warmup.launch = Some(|_, _, token| {
        assert_eq!(token, "SYNTHETIC_ACCESS_a");
        AUTO_SENDS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let time = now();
    let today = habit::day_of(time).0;
    let span = |start: u64, stop: u64| Span {
        day: today,
        start,
        stop,
        rank: 0,
        count: 1,
        step: 0,
        snap: Snap::None,
        alone: false,
        queued: false,
    };
    // A day that ended a minute ago: an idle window is left alone.
    m.db.accounts[0].warmup.as_mut().unwrap().fixed = Some(span(time - 7200, time - 60));
    read(&mut m, "a", (0.0, None), 10.0, now() - 10);
    m.warmup_observe("a");
    assert!(m.warmup.seen.contains_key("a"));
    m.warmup.recheck();
    m.quota_tick();
    assert!(!m.warmup.running("a"));
    // Within the day it is sent, with the account's token.
    let within = span(time - 600, time + 6 * 3600);
    m.db.accounts[0].warmup.as_mut().unwrap().fixed = Some(within.clone());
    m.warmup.recheck();
    m.quota_tick();
    assert!(m.warmup.running("a"));
    while m.warmup.running("a") {
        std::thread::sleep(std::time::Duration::from_millis(5));
        m.quota_tick();
    }
    m.quota.stop(now());
    assert_eq!(AUTO_SENDS.load(Ordering::SeqCst), 1);
    let sent = plan(&m, "a").sent.unwrap();
    assert_eq!(plan(&m, "a").slot, Some(within.start));
    assert!(m.db.activity.sent.iter().any(|(id, _)| id == "a"));
    // The window it opened, read a little later, is not the person's use.
    let opened = (sent - 30) / habit::SLOT * habit::SLOT + 5 * 3600;
    read(&mut m, "a", (1.0, Some(opened)), 10.0, now());
    m.warmup_observe("a");
    assert_eq!(m.warmup.seen["a"].resets_at, Some(opened));
    assert!(m.db.activity.slots.is_empty() && m.db.activity.used.is_empty());
    // The card: automatic, where the day started, the sentence, and the next one as the window
    // resets.
    let view = m.snapshot()["accounts"][0]["warmup"].clone();
    assert_eq!(
        (
            view["auto"].clone(),
            view["start"].clone(),
            view["rank"].clone(),
            view["skipped"].clone(),
            view["next"].clone()
        ),
        (
            json!(true),
            json!(within.start),
            json!(0),
            json!(false),
            json!(opened)
        )
    );
    assert!(
        view["explain"]
            .as_str()
            .is_some_and(|e| e.contains("开始") || e.contains("开工"))
    );
    // Skipped: no start, the reason instead, and no warning colour.
    m.quota
        .record_reading("a", (0.0, None), (10.0, None), None, None, now() + 2);
    m.warmup.recheck();
    m.quota_tick();
    let view = m.snapshot()["accounts"][0]["warmup"].clone();
    assert_eq!(
        (
            view["skipped"].clone(),
            view["start"].clone(),
            view["rank"].clone()
        ),
        (json!(true), Value::Null, Value::Null)
    );
    assert_eq!(
        view["explain"],
        "本周 7 天额度还没开始计时，暂不自动预热，避免提前起算。"
    );
}

#[test]
fn the_warmup_setting_takes_auto_or_an_hour_and_old_views_keep_the_hour() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a"], false);
    m.configure_warmup("a", true, Some(true), None).unwrap();
    assert!(plan(&m, "a").auto && m.db.accounts[0].warmup.is_some());
    let view = m.snapshot()["accounts"][0]["warmup"].clone();
    assert_eq!(
        (view["auto"].clone(), view["enabled"].clone()),
        (json!(true), json!(true))
    );
    // An hour by hand; a view from before 0.40 sends only the hour.
    m.configure_warmup("a", true, Some(false), Some(8)).unwrap();
    assert_eq!((plan(&m, "a").auto, plan(&m, "a").hour), (false, 8));
    m.configure_warmup("a", true, Some(true), None).unwrap();
    m.configure_warmup("a", true, None, Some(9)).unwrap();
    assert_eq!((plan(&m, "a").auto, plan(&m, "a").hour), (false, 9));
    assert!(m.configure_warmup("a", true, None, None).is_err());
    let view = m.snapshot()["accounts"][0]["warmup"].clone();
    assert_eq!(
        (
            view["auto"].clone(),
            view["start"].clone(),
            view["explain"].clone()
        ),
        (json!(false), Value::Null, Value::Null)
    );
    // Off keeps the mode unless told; automatic switched off stays automatic for next time.
    m.configure_warmup("a", true, Some(true), None).unwrap();
    m.configure_warmup("a", false, None, None).unwrap();
    assert!(m.db.accounts[0].warmup.is_none() && plan(&m, "a").auto);
    let view = m.snapshot()["accounts"][0]["warmup"].clone();
    assert_eq!(
        (
            view["enabled"].clone(),
            view["auto"].clone(),
            view["start"].clone()
        ),
        (json!(false), json!(true), Value::Null)
    );
    m.configure_warmup("a", false, Some(false), None).unwrap();
    assert!(!plan(&m, "a").auto);
}

fn usage_with_window(_: &str, _: Option<&str>, _: Option<&Value>, _: bool) -> Result<(u16, Value)> {
    Ok((
        200,
        json!({"five_hour":{"utilization":3,"resets_at":"2030-01-01T05:00:00Z"},"seven_day":{"utilization":10,"resets_at":"2030-01-03T00:00:00Z"}}),
    ))
}
#[test]
fn use_is_recorded_from_readings_reports_and_switches_at_the_five_hour_line() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a", "b"], true);
    // A queried reading reaches the record through the quota schedule.
    m.quota.claude_transport = Some(usage_with_window);
    m.quota_tick();
    assert!(m.quota.is_running("a"));
    while m.quota.is_running("a") {
        std::thread::sleep(std::time::Duration::from_millis(5));
        m.quota.poll(now());
    }
    m.quota_tick();
    assert!(m.warmup.seen.contains_key("a"));
    // The companion mod's reports count for the account Claude Code uses.
    let report = || crate::claude_mod::Report {
        limited: false,
        windows: vec![],
        model: None,
    };
    m.mod_report(report());
    let slot = now() / habit::SLOT;
    assert!(m.db.activity.slots.get(&slot).is_some_and(|s| s[1] >= 1));
    assert!(m.db.activity.used["a"] + 5 >= now());
    assert!(m.warmup.dirty.get().is_some());
    // Saved within 10 minutes however quiet the rest is.
    m.warmup.dirty.set(Some(now() - 601));
    m.activity_flush();
    assert!(m.warmup.dirty.get().is_none());
    let stored = f
        .platform
        .load_db(&f.root.join("accounts.sqlite3"))
        .unwrap()
        .unwrap();
    assert!(
        stored["activity"]["slots"]
            .as_object()
            .is_some_and(|s| !s.is_empty())
    );
    // The relay switching a off at its five-hour line counts as use; at the week's line it does not.
    m.db.activity.slots.clear();
    m.client_running = |_| false;
    m.configure_strategy(
        Config {
            enabled: Enabled {
                codex: false,
                claude: true,
            },
            accounts: ["a", "b"]
                .iter()
                .map(|id| Rule {
                    id: (*id).into(),
                    order: Order::SwitchOnly,
                    participate: true,
                    below: 5,
                })
                .collect(),
        },
        true,
    )
    .unwrap();
    read(&mut m, "a", (97.0, Some(now() + 3600)), 10.0, now());
    read(&mut m, "b", (0.0, None), 10.0, now());
    m.automation.next_check = 0;
    m.automation_tick();
    assert!(m.db.accounts.iter().find(|a| a.id == "b").unwrap().native);
    let exhausted: u32 = m.db.activity.slots.values().map(|s| s[3]).sum();
    assert_eq!(exhausted, 2);
    m.db.activity.slots.clear();
    m.warmup_exhausted("b", 5.0);
    assert!(m.db.activity.slots.is_empty());
}

#[test]
fn only_accounts_in_use_on_this_mac_teach_the_habit() {
    let f = Fixture::new();
    let mut m = f.manager();
    claudes(&f, &mut m, &["a", "b", "c", "d", "ext"], true);
    m.external.config.rows.insert(
        "ext".into(),
        crate::external::Row {
            source: "synthetic-source".into(),
            account_ref: "ref-ext".into(),
            mode: "switch".into(),
        },
    );
    let t = now();
    // a is Claude Code's; c was 10 minutes ago, d over a quarter of an hour ago; b never was here;
    // ext is an external account, in use just now.
    m.warmup.in_use.insert("c".into(), t - 600);
    m.warmup.in_use.insert("d".into(), t - 3000);
    m.warmup.in_use.insert("ext".into(), t);
    // Each: idle, then a window opened at t - 1700 (by use or another Mac's warm-up), then 5
    // points used between the last two readings.
    let end = t - 1700 + 5 * 3600;
    for id in ["a", "b", "c", "d", "ext"] {
        for (at, five) in [
            (t - 1800, (0.0, None)),
            (t - 1500, (4.0, Some(end))),
            (t - 300, (4.0, Some(end))),
            (t, (9.0, Some(end))),
        ] {
            read(&mut m, id, five, 10.0, at);
            m.warmup_observe(id);
        }
    }
    // Only a's and c's count: one open each where the window started, 5 points each in between.
    let slots = &m.db.activity.slots;
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[&((t - 1700) / habit::SLOT)], [0, 0, 2, 0]);
    assert_eq!(slots[&((t - 150) / habit::SLOT)], [10, 0, 0, 0]);
    // "Used in the last 7 days" comes from the same signals.
    let used: Vec<&str> = m.db.activity.used.keys().map(String::as_str).collect();
    assert_eq!(used, ["a", "c"]);
    // The account in use is noted with each reading, so one switched away from still counts for
    // a quarter of an hour.
    assert!(m.warmup.in_use["a"] >= t);
}
