//! 按周额度富余时间自动排序（12-01，docs/auto-order-onboarding-impl-contract-20261201.md）。每个工具的接力队列
//! 按「离周重置的时间减去预计用到见底线的时间」（富余时间）排；消耗速度从额度读数累计，不含凭据。
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Share of a day a person can run five-hour windows: about 16 waking hours of 24.
const AWAKE: f64 = 2.0 / 3.0;
/// How long a person's own order holds after a drag or a switch they made: two five-hour windows.
pub const HOLD: u64 = 10 * 3600;
/// Readings further apart than this say nothing about a burn rate.
const GAP: u64 = 15 * 60;
const K_DAYS: u64 = 14;
const R_DAYS: u64 = 7;
/// Share of the week one full five-hour window uses, before an account has readings of its own.
const K_DEFAULT: f64 = 0.15;
const K_PRIOR: f64 = 100.0;
/// Week percent an hour of work uses, before any readings.
const R_DEFAULT: f64 = 5.0;
const R_GLOBAL_PRIOR: f64 = 2.0;
const R_PRIOR: f64 = 4.0;
/// While the person's order holds, an account with less slack than this is named.
pub const URGENT: f64 = 6.0;
/// A switch back needs the target ahead of the current account by this many hours of slack: a Codex
/// switch rebuilds the desktop's window, so it asks for more.
pub fn least_lead(provider: &str) -> f64 {
    if provider == "codex" { 12.0 } else { 6.0 }
}
/// Most slack a switch-back target may have: within one organization the cache carries over.
pub const SLACK_SAME_ORG: f64 = 48.0;
pub const SLACK_OTHER_ORG: f64 = 24.0;
/// A switch-back target keeps this much five-hour quota above its line.
pub const FIVE_HEADROOM: f64 = 20.0;
/// A card is kept, and the login moved instead, when the window it refills resets this soon anyway.
pub const WEEK_CARD_LEAD: u64 = 24 * 3600;
pub const FIVE_CARD_LEAD: u64 = 30 * 60;

/// Week percent above its line a switch-back target keeps.
pub fn week_headroom(provider: &str) -> f64 {
    if provider == "codex" { 5.0 } else { 3.0 }
}
/// Shortest stay on an account after any switch before a switch back.
pub fn dwell(provider: &str) -> u64 {
    if provider == "codex" { 3600 } else { 1800 }
}

/// One value for each tool's queue.
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Tools<T> {
    pub codex: T,
    pub claude: T,
}
impl<T> Tools<T> {
    pub fn get(&self, provider: &str) -> &T {
        if provider == "codex" {
            &self.codex
        } else {
            &self.claude
        }
    }
    pub fn get_mut(&mut self, provider: &str) -> &mut T {
        if provider == "codex" {
            &mut self.codex
        } else {
            &mut self.claude
        }
    }
}

/// Remaining percent of one core window and when it resets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub remaining: f64,
    pub resets_at: Option<u64>,
}
impl Window {
    /// The window as it stands now: one whose reset time has passed is full again, whatever the
    /// reading said.
    pub fn at(self, now: u64) -> Window {
        if self.resets_at.is_some_and(|t| t <= now) {
            Window {
                remaining: 100.0,
                resets_at: None,
            }
        } else {
            self
        }
    }
}
/// A successful quota reading of the five-hour and seven-day windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub checked_at: u64,
    pub five: Option<Window>,
    pub week: Option<Window>,
}

/// What one day of readings added up to for an account.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Day {
    pub day: u64,
    /// Five-hour percent used, and week percent used over the same spans.
    pub five: f64,
    pub week_with_five: f64,
    /// Hours the account was in use, and week percent used then.
    pub hours: f64,
    pub week: f64,
}
/// An account's burn, kept for 14 days, and the last week reset its readings named.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Rates {
    pub days: Vec<Day>,
    pub week_reset: Option<u64>,
}
impl Rates {
    /// Adds the burn between two readings; false when they say nothing about it: too far apart, a
    /// window reset between them, or quota rose (a card).
    pub fn record(&mut self, before: &Reading, after: &Reading) -> bool {
        let gap = after.checked_at.saturating_sub(before.checked_at);
        if gap == 0 || gap > GAP {
            return false;
        }
        let used = |a: Option<Window>, b: Option<Window>| -> Option<Option<f64>> {
            match (a, b) {
                (Some(a), Some(b)) => {
                    if a.resets_at.is_some_and(|t| t <= after.checked_at) {
                        return None;
                    }
                    let d = a.remaining - b.remaining;
                    (d >= 0.0).then_some(Some(d))
                }
                _ => Some(None),
            }
        };
        let (Some(five), Some(week)) =
            (used(before.five, after.five), used(before.week, after.week))
        else {
            return false;
        };
        let (five, week) = (five.unwrap_or(0.0), week.unwrap_or(0.0));
        if five <= 0.0 && week <= 0.0 {
            return false;
        }
        let today = after.checked_at / 86400;
        if self.days.last().is_none_or(|d| d.day != today) {
            self.days.push(Day {
                day: today,
                ..Day::default()
            });
        }
        let day = self.days.last_mut().unwrap();
        if five > 0.0 {
            day.five += five;
            day.week_with_five += week;
        }
        day.hours += gap as f64 / 3600.0;
        day.week += week;
        self.days.retain(|d| d.day + K_DAYS > today);
        true
    }
    fn sums(&self, today: u64, days: u64) -> Day {
        let mut sum = Day::default();
        for d in self
            .days
            .iter()
            .filter(|d| d.day + days > today && d.day <= today)
        {
            sum.five += d.five;
            sum.week_with_five += d.week_with_five;
            sum.hours += d.hours;
            sum.week += d.week;
        }
        sum
    }
}

/// How fast an account burns its week: k is week percent per five-hour percent, r week percent per
/// hour of work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    pub k: f64,
    pub r: f64,
}
impl Pace {
    /// Week percent above its line an account can use in one five-hour window.
    fn window(self, floor: f64) -> f64 {
        (self.k * (100.0 - floor)).min(5.0 * self.r).max(1.0)
    }
    /// The same per hour of the clock, over days: a person is awake for part of them.
    pub fn hourly(self, floor: f64) -> f64 {
        self.window(floor) / 5.0 * AWAKE
    }
}
/// Paces of one tool's accounts: each account's own readings, smoothed toward the defaults and, for r,
/// toward the tool's average while the account has little use of its own.
pub fn paces(rates: &HashMap<String, Rates>, ids: &[String], today: u64) -> HashMap<String, Pace> {
    let sums: Vec<(Day, Day)> = ids
        .iter()
        .map(|id| {
            rates
                .get(id)
                .map(|r| (r.sums(today, K_DAYS), r.sums(today, R_DAYS)))
                .unwrap_or_default()
        })
        .collect();
    let (hours, week) = sums
        .iter()
        .fold((0.0, 0.0), |(h, w), (_, s)| (h + s.hours, w + s.week));
    let global = (week + R_GLOBAL_PRIOR * R_DEFAULT) / (hours + R_GLOBAL_PRIOR);
    ids.iter()
        .zip(sums)
        .map(|(id, (k, r))| {
            let pace = Pace {
                k: ((k.week_with_five + K_PRIOR * K_DEFAULT) / (k.five + K_PRIOR)).clamp(0.05, 1.0),
                r: ((r.week + R_PRIOR * global) / (r.hours + R_PRIOR)).clamp(0.5, 50.0),
            };
            (id.clone(), pace)
        })
        .collect()
}

/// One account to place in a queue, in the person's order.
pub struct Input {
    pub id: String,
    pub floor: f64,
    /// Ready to be switched to (signed in, and for an external row switchable here).
    pub ready: bool,
    pub reading: Option<Reading>,
    pub pace: Pace,
    /// The week reset an earlier reading named, for a reading that lacks one.
    pub week_cache: Option<u64>,
}
impl Input {
    /// When the week resets, from the reading or else the time an earlier one named.
    pub fn week_reset(&self, now: u64) -> Option<u64> {
        let week = self.reading?.week?.at(now);
        week.resets_at.or_else(|| {
            self.week_cache
                .filter(|&t| t > now && week.remaining < 99.5)
        })
    }
}
/// Why an account sits where it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Slack,
    NoWeekReset,
    NoReading,
    Unopened,
    SignIn,
    WeekSpent,
    FiveAfterWeek,
}
#[derive(Clone, Debug)]
pub struct Scored {
    pub id: String,
    /// 0 week running with quota left; 1 used without a week reset time (or no reading); 2 week not
    /// started; 3 not usable before its week resets.
    pub tier: u8,
    pub why: Why,
    /// Hours of slack, the hours using the rest of the week takes, and hours to the week reset.
    pub slack: Option<f64>,
    pub need: Option<f64>,
    pub t7d: Option<f64>,
    pub week_resets_at: Option<u64>,
    pub week_left: Option<f64>,
    pub five_left: Option<f64>,
    /// When the five-hour window resets; a cooling account waits for it in its place.
    pub refill_at: Option<u64>,
    pub cooling: bool,
    /// When a card on the account lapses, while that comes before its week resets and the queue
    /// goes by it: `slack` and `t7d` are then up to the card, `week_resets_at` is still the week's.
    pub card_lapses_at: Option<u64>,
}
fn hours(from: u64, to: u64) -> f64 {
    to.saturating_sub(from) as f64 / 3600.0
}
fn centi(v: f64) -> i64 {
    (v * 100.0).round() as i64
}
/// The queue: tier, then slack, week reset, more week left, the person's order.
pub fn rank(inputs: &[Input], now: u64) -> Vec<Scored> {
    let mut keyed: Vec<_> = inputs
        .iter()
        .enumerate()
        .map(|(base, input)| {
            let s = score(input, now);
            let key = match s.tier {
                0 => (
                    0,
                    centi(s.slack.unwrap_or(0.0)),
                    centi(s.t7d.unwrap_or(0.0)),
                    -centi(s.week_left.unwrap_or(0.0) - input.floor),
                    base,
                ),
                3 => (3, s.t7d.map_or(i64::MAX, centi), 0, 0, base),
                tier => (tier, 0, 0, 0, base),
            };
            (key, s)
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, s)| s).collect()
}
fn score(input: &Input, now: u64) -> Scored {
    let mut s = Scored {
        id: input.id.clone(),
        tier: 1,
        why: Why::NoReading,
        slack: None,
        need: None,
        t7d: None,
        week_resets_at: None,
        week_left: None,
        five_left: None,
        refill_at: None,
        cooling: false,
        card_lapses_at: None,
    };
    let Some(reading) = input.reading else {
        if !input.ready {
            (s.tier, s.why) = (3, Why::SignIn);
        }
        return s;
    };
    let five = reading.five.map(|w| w.at(now));
    let week = reading.week.map(|w| w.at(now));
    let week_at = input.week_reset(now);
    s.week_left = week.map(|w| w.remaining);
    s.five_left = five.map(|w| w.remaining);
    s.week_resets_at = week_at;
    s.t7d = week_at.map(|t| hours(now, t));
    s.refill_at = five.and_then(|w| w.resets_at);
    let floor = input.floor;
    let u7d = s.week_left.map(|r| (r - floor).max(0.0));
    let u5h = s.five_left.map(|r| (r - floor).max(0.0));
    let t5h = s.refill_at.map(|t| hours(now, t));
    if !input.ready {
        (s.tier, s.why) = (3, Why::SignIn);
        return s;
    }
    if u7d == Some(0.0) {
        (s.tier, s.why) = (3, Why::WeekSpent);
        return s;
    }
    if let (Some(t7), Some(0.0), Some(t5)) = (s.t7d, u5h, t5h)
        && t5 >= t7
    {
        (s.tier, s.why) = (3, Why::FiveAfterWeek);
        return s;
    }
    let (Some(t7d), Some(u7d)) = (s.t7d, u7d) else {
        (s.tier, s.why) = if s.week_left.is_some_and(|r| r >= 99.5) {
            (2, Why::Unopened)
        } else {
            (1, Why::NoWeekReset)
        };
        return s;
    };
    let Pace { k, r } = input.pace;
    let w_eff = input.pace.window(floor);
    let (w_now, blocked) = match (u5h, t5h) {
        (Some(u5h), Some(t5h)) => {
            let w_now = u7d.min(k * u5h).min(r * t5h);
            (w_now, (t5h - w_now / w_eff * 5.0).max(0.0))
        }
        _ => (u7d.min(w_eff), 0.0),
    };
    let next = ((u7d - w_now) / w_eff).clamp(0.0, 1.0);
    let need = (u7d / w_eff * 5.0 + blocked * next) / AWAKE;
    (s.tier, s.why) = (0, Why::Slack);
    s.need = Some(need);
    s.slack = Some((t7d - need).max(0.0));
    s.cooling = u5h == Some(0.0) && t5h.is_some();
    s
}

/// How far the target leads the current account: hours of slack, or of week reset when neither has
/// slack; an account without a running week trails by a whole week.
pub fn lead(current: &Scored, target: &Scored) -> f64 {
    let t = target.slack.unwrap_or(0.0);
    if current.tier != 0 {
        return 168.0 - t;
    }
    let c = current.slack.unwrap_or(0.0);
    if t < 0.005 && c < 0.005 {
        current.t7d.unwrap_or(0.0) - target.t7d.unwrap_or(0.0)
    } else {
        c - t
    }
}

/// Local calendar day (days since 1970-01-01, counted in local dates), weekday (0 is Sunday), month,
/// day of month, hour and minute of a moment.
fn local(t: u64) -> (i64, usize, i32, i32, i32, i32) {
    let secs = t as libc::time_t;
    // SAFETY: localtime_r and timegm only read and write the structs given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        let mut midnight = tm;
        (midnight.tm_hour, midnight.tm_min, midnight.tm_sec) = (0, 0, 0);
        let day = libc::timegm(&mut midnight).div_euclid(86400);
        (
            day,
            tm.tm_wday as usize % 7,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
        )
    }
}
/// When something happens, as the page writes it (When.due, 11-26): under an hour the minutes to
/// go, from an hour on the local clock with the day only when it is not today (明天, 周四 this week
/// from Monday, 下周一, else 12月8日). Both round up, so the time shown has always passed by then.
pub fn due(at: u64, now: u64) -> String {
    let minutes = at.saturating_sub(now).div_ceil(60).max(1);
    if minutes < 60 {
        return format!("{minutes} 分钟后");
    }
    clock(at, now)
}
/// A moment on the local clock, the minute rounded up, with the day only when it is not today
/// (明天, 周四 this week from Monday, 下周一, else 12月8日).
pub fn clock(at: u64, now: u64) -> String {
    let (day, weekday, month, date, hour, minute) = local(at.div_ceil(60) * 60);
    let (today, today_weekday, ..) = local(now);
    let time = format!("{hour:02}:{minute:02}");
    let monday = today - (today_weekday as i64 + 6) % 7;
    let name = ["日", "一", "二", "三", "四", "五", "六"][weekday];
    if day == today {
        time
    } else if day == today + 1 {
        format!("明天 {time}")
    } else if day < monday + 7 {
        format!("周{name} {time}")
    } else if day < monday + 14 {
        format!("下周{name} {time}")
    } else {
        format!("{month}月{date}日 {time}")
    }
}
/// "明天 14:00 重置", "14:00 重置", "52 分钟后重置"; after a name, "周额度明天 14:00 重置".
pub fn when(name: &str, at: u64, now: u64, verb: &str) -> String {
    let due = due(at, now);
    let gap = if name.is_empty() || !due.starts_with(|c: char| c.is_ascii_digit()) {
        ""
    } else {
        " "
    };
    if due.ends_with("分钟后") {
        format!("{name}{gap}{due}{verb}")
    } else {
        format!("{name}{gap}{due} {verb}")
    }
}
/// "N 分钟" under an hour, "N 小时" under two days, else "N 天"; minutes and hours round up.
pub fn span(seconds: u64) -> String {
    if seconds < 3600 {
        format!("{} 分钟", seconds.div_ceil(60).max(1))
    } else if seconds < 48 * 3600 {
        format!("{} 小时", seconds.div_ceil(3600))
    } else {
        format!("{} 天", (seconds as f64 / 86400.0).round())
    }
}
fn span_hours(h: f64) -> String {
    span((h * 3600.0).round().max(0.0) as u64)
}
pub fn percent(v: f64) -> String {
    format!("{}%", v.round())
}
impl Scored {
    /// Keep queue hints and pending early switches consistent for sub-hour slack.
    pub fn slack_text(&self) -> String {
        match self.slack {
            Some(h) if h >= 1.0 => format!("富余约 {}", span_hours(h)),
            Some(h) if h > 0.0 => "富余不足 1 小时".into(),
            Some(_) => "没有富余时间".into(),
            None => "富余时间未知".into(),
        }
    }
    /// One sentence on why the account sits where it does, for the queue's hover.
    pub fn reason(&self, now: u64) -> String {
        match self.why {
            Why::Slack => {
                let mut week = format!(
                    "周额度还剩 {}，{}，按历史消耗速度预计 {}后到见底线，{}",
                    percent(self.week_left.unwrap_or(0.0)),
                    // Only a card can place a week that has not started.
                    self.week_resets_at
                        .map_or("还没开始计时".into(), |at| when("", at, now, "重置")),
                    span_hours(self.need.unwrap_or(0.0)),
                    self.slack_text(),
                );
                if let Some(at) = self.card_lapses_at {
                    week = format!(
                        "{}，按它到期的时间排。{week}",
                        when("重置卡", at, now, "到期")
                    );
                }
                if self.cooling {
                    format!("5 小时额度见底，等待回满。{week}")
                } else {
                    week
                }
            }
            Why::NoWeekReset => "用过但还没拿到周额度重置时间，排在已开始计时的账号后面".into(),
            Why::NoReading => "还没有额度读数，排在已开始计时的账号后面".into(),
            Why::Unopened => "周额度还没开始计时，留到最后用，免得提前开始算 7 天".into(),
            Why::SignIn => "登录需要处理，不会换到它".into(),
            Why::WeekSpent => match self.week_resets_at {
                Some(at) => format!("周额度见底，{}", when("", at, now, "重置")),
                None => "周额度见底".into(),
            },
            Why::FiveAfterWeek => "5 小时额度见底，周额度重置前不会回满".into(),
        }
    }
    /// "周额度明天 14:00 重置", as the record and the hover write the week reset, or
    /// "重置卡明天 14:00 到期" where the queue goes by the card.
    pub fn week_due(&self, now: u64) -> String {
        if let Some(at) = self.card_lapses_at {
            return when("重置卡", at, now, "到期");
        }
        when("周额度", self.week_resets_at.unwrap_or(now), now, "重置")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: u64 = 1_000_000;
    const H: u64 = 3600;
    // 底稿第 9 节的四个号：一个满 5 小时窗口用 15% 周额度，干活时每小时 7.5%。
    const PACE: Pace = Pace {
        k: 15.0 / 97.0,
        r: 7.5,
    };
    fn input(id: &str, week_left: f64, week_in: Option<u64>) -> Input {
        Input {
            id: id.into(),
            floor: 3.0,
            ready: true,
            reading: Some(Reading {
                checked_at: NOW,
                five: Some(Window {
                    remaining: 100.0,
                    resets_at: None,
                }),
                week: Some(Window {
                    remaining: week_left,
                    resets_at: week_in.map(|h| NOW + h * H),
                }),
            }),
            pace: PACE,
            week_cache: None,
        }
    }
    #[test]
    fn the_worked_example_ranks_by_slack_not_by_week_reset() {
        let ranked = rank(
            &[
                input("a", 88.0, Some(120)),
                input("b", 18.0, Some(16)),
                input("c", 63.0, Some(26)),
                input("d", 100.0, None),
            ],
            NOW,
        );
        let ids: Vec<_> = ranked.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["c", "b", "a", "d"]);
        let slack: Vec<_> = ranked
            .iter()
            .map(|s| s.slack.map(|v| (v * 10.0).round() / 10.0))
            .collect();
        assert_eq!(slack, [Some(0.0), Some(8.5), Some(77.5), None]);
        assert_eq!((ranked[3].tier, ranked[3].why), (2, Why::Unopened));
        assert!(
            ranked[0].reason(NOW).contains("没有富余时间"),
            "{}",
            ranked[0].reason(NOW)
        );
        assert!(
            ranked[2].reason(NOW).contains("富余约 3 天"),
            "{}",
            ranked[2].reason(NOW)
        );
        assert!(
            ranked[1].reason(NOW).contains("富余约 9 小时"),
            "{}",
            ranked[1].reason(NOW)
        );
    }
    #[test]
    fn reasons_distinguish_positive_subhour_slack_from_zero() {
        let mut s = score(&input("b", 18.0, Some(16)), NOW);
        s.slack = Some(0.0);
        assert_eq!(s.slack_text(), "没有富余时间");
        s.slack = Some(0.5);
        assert!(s.reason(NOW).contains("富余不足 1 小时"));
        assert!(s.reason(NOW).contains("后到见底线"));
        s.slack = Some(1.0);
        assert_eq!(s.slack_text(), "富余约 1 小时");
        s.slack = None;
        assert_eq!(s.slack_text(), "富余时间未知");
    }
    #[test]
    fn tiers_put_unusable_accounts_last_and_cooling_ones_in_place() {
        let mut cooling = input("cool", 48.0, Some(21));
        cooling.reading.as_mut().unwrap().five = Some(Window {
            remaining: 3.0,
            resets_at: Some(NOW + 3 * H),
        });
        let mut late = input("late", 48.0, Some(2));
        late.reading.as_mut().unwrap().five = Some(Window {
            remaining: 1.0,
            resets_at: Some(NOW + 3 * H),
        });
        let spent = input("spent", 3.0, Some(10));
        let mut signed_out = input("out", 90.0, Some(10));
        signed_out.ready = false;
        let unknown = input("unknown", 60.0, None);
        let mut cached = input("cached", 60.0, None);
        cached.week_cache = Some(NOW + 30 * H);
        let mut none = input("none", 0.0, None);
        none.reading = None;
        let ranked = rank(
            &[
                signed_out,
                spent,
                late,
                unknown,
                none,
                cached,
                cooling,
                input("far", 90.0, Some(150)),
            ],
            NOW,
        );
        let got: Vec<_> = ranked
            .iter()
            .map(|s| (s.id.as_str(), s.tier, s.cooling))
            .collect();
        // The cooling account keeps its place: its week is the tightest even counting the wait.
        assert_eq!(
            got,
            [
                ("cool", 0, true),
                ("cached", 0, false),
                ("far", 0, false),
                ("unknown", 1, false),
                ("none", 1, false),
                ("late", 3, false),
                ("out", 3, false),
                ("spent", 3, false),
            ]
        );
        assert_eq!(ranked[5].why, Why::FiveAfterWeek);
        assert_eq!(ranked[6].why, Why::SignIn);
        assert_eq!(ranked[7].why, Why::WeekSpent);
        assert_eq!(ranked[0].refill_at, Some(NOW + 3 * H));
        assert!(
            ranked[0]
                .reason(NOW)
                .starts_with("5 小时额度见底，等待回满。")
        );
    }
    #[test]
    fn lead_uses_week_reset_when_both_have_no_slack_and_full_lead_from_lower_tiers() {
        let ranked = rank(
            &[
                input("c", 63.0, Some(26)),
                input("b", 18.0, Some(16)),
                input("d", 100.0, None),
            ],
            NOW,
        );
        let (c, b, d) = (&ranked[0], &ranked[1], &ranked[2]);
        assert!((lead(b, c) - 8.5).abs() < 0.01);
        assert!((lead(d, c) - 168.0).abs() < 0.01);
        let tight = rank(
            &[input("x", 63.0, Some(26)), input("y", 90.0, Some(20))],
            NOW,
        );
        assert_eq!(tight[0].id, "y");
        assert!((lead(&tight[1], &tight[0]) - 6.0).abs() < 0.01);
    }
    #[test]
    fn burn_is_kept_per_day_and_turns_into_each_accounts_pace() {
        let reading = |at: u64, five: f64, week: f64| Reading {
            checked_at: at,
            five: Some(Window {
                remaining: five,
                resets_at: Some(NOW + 5 * H),
            }),
            week: Some(Window {
                remaining: week,
                resets_at: Some(NOW + 100 * H),
            }),
        };
        let mut rates = Rates::default();
        assert!(rates.record(&reading(NOW, 90.0, 60.0), &reading(NOW + 600, 70.0, 57.0)));
        // Too far apart, quota rising (a card), or a window resetting between: nothing is learned.
        assert!(!rates.record(
            &reading(NOW, 90.0, 60.0),
            &reading(NOW + GAP + 1, 70.0, 57.0)
        ));
        assert!(!rates.record(&reading(NOW, 70.0, 57.0), &reading(NOW + 600, 100.0, 57.0)));
        assert!(!rates.record(
            &reading(NOW + 5 * H - 60, 70.0, 57.0),
            &reading(NOW + 5 * H + 60, 60.0, 56.0)
        ));
        assert!(!rates.record(&reading(NOW, 70.0, 57.0), &reading(NOW + 300, 70.0, 57.0)));
        assert_eq!(rates.days.len(), 1);
        let day = &rates.days[0];
        assert_eq!((day.five, day.week_with_five, day.week), (20.0, 3.0, 3.0));
        assert!((day.hours - 600.0 / 3600.0).abs() < 1e-9);
        let all = HashMap::from([("a".to_string(), rates.clone())]);
        let ids = ["a".to_string(), "b".to_string()];
        let paces = paces(&all, &ids, NOW / 86400);
        // k: (3 + 15) / (20 + 100); r for b falls back on the tool's average.
        assert!((paces["a"].k - 0.15).abs() < 1e-9);
        let global = (3.0 + 2.0 * R_DEFAULT) / (600.0 / 3600.0 + 2.0);
        assert!((paces["b"].r - global).abs() < 1e-9);
        assert!(paces["a"].r > paces["b"].r);
        // Days older than the window fall away.
        let later = super::paces(&all, &ids, NOW / 86400 + K_DAYS);
        assert!((later["a"].k - K_DEFAULT).abs() < 1e-9);
        assert_eq!(
            serde_json::from_value::<Rates>(serde_json::to_value(&rates).unwrap()).unwrap(),
            rates
        );
    }
    /// A local moment: the given date at the given hour and minute.
    fn at(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> u64 {
        // SAFETY: mktime reads and normalises the struct given.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            (tm.tm_year, tm.tm_mon, tm.tm_mday) = (year - 1900, month - 1, day);
            (tm.tm_hour, tm.tm_min, tm.tm_isdst) = (hour, minute, -1);
            libc::mktime(&mut tm) as u64
        }
    }
    #[test]
    fn reset_times_are_written_as_the_page_writes_them_in_local_time() {
        // Monday 30 November 2026, 10:00 here.
        let now = at(2026, 11, 30, 10, 0);
        assert_eq!(due(now + 1, now), "1 分钟后");
        assert_eq!(due(now + 52 * 60, now), "52 分钟后");
        // From an hour on the clock, rounded up to the minute.
        assert_eq!(due(now + 3600, now), "11:00");
        assert_eq!(due(now + 3600 + 1, now), "11:01");
        assert_eq!(due(at(2026, 11, 30, 23, 59), now), "23:59");
        assert_eq!(due(at(2026, 12, 1, 14, 0), now), "明天 14:00");
        assert_eq!(due(at(2026, 12, 3, 8, 30), now), "周四 08:30");
        assert_eq!(due(at(2026, 12, 6, 23, 0), now), "周日 23:00");
        assert_eq!(due(at(2026, 12, 7, 8, 0), now), "下周一 08:00");
        assert_eq!(due(at(2026, 12, 13, 8, 0), now), "下周日 08:00");
        assert_eq!(due(at(2026, 12, 14, 8, 0), now), "12月14日 08:00");
        // On a Sunday, Monday is tomorrow before it is next week.
        assert_eq!(
            due(at(2026, 12, 7, 9, 0), at(2026, 12, 6, 9, 0)),
            "明天 09:00"
        );
        assert_eq!(
            when("周额度", at(2026, 12, 1, 14, 0), now, "重置"),
            "周额度明天 14:00 重置"
        );
        assert_eq!(
            when("周额度", now + 5 * 3600, now, "重置"),
            "周额度 15:00 重置"
        );
        assert_eq!(
            when("5 小时额度", now + 20 * 60, now, "自然重置"),
            "5 小时额度 20 分钟后自然重置"
        );
        assert_eq!(when("", now + 20 * 60, now, "重置"), "20 分钟后重置");
    }
    #[test]
    fn spans_round_up_minutes_and_hours() {
        assert_eq!(span(1), "1 分钟");
        assert_eq!(span(3599), "60 分钟");
        assert_eq!(span(3601), "2 小时");
        assert_eq!(span(21 * 3600), "21 小时");
        assert_eq!(span(120 * 3600), "5 天");
    }
}
