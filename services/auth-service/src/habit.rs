//! Automatic Claude warm-up (v0.40): when the person uses Claude, learned from what this Mac sees,
//! and where each account's warm-ups go in a day. The rules are the 12-01 spec
//! (`experiments/design-20261201-warmup-changelog/warmup-spec.md`) as the implementation contract
//! settles them. Use is kept in 10-minute slots of unix time; days, weekdays and clock times are
//! worked out in the local time zone when read, the day running from 04:00. AuthBaton's own
//! warm-ups never count as use: with only warm-ups and no person, every slot stays empty.
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;

/// Slot length. Claude counts a five-hour window from its first request rounded down to it.
pub const SLOT: u64 = 600;
const WINDOW: u64 = 5 * 3600;
/// Use is kept this long; the weekend habit looks back as far.
const KEEP: u64 = 56 * 86400;
/// AuthBaton's own warm-ups are remembered this long, to tell the windows they opened.
const SENT_KEEP: u64 = 2 * 86400;
/// The day starts at 04:00 local (minutes after midnight), so late work belongs to the day before.
/// Moving it for shift work is not done.
const CUT: i32 = 240;
const DROP: usize = 0;
const TURNS: usize = 1;
const OPENS: usize = 2;
const EXHAUSTED: usize = 3;
/// Companion-mod reports counted per slot at most.
const TURNS_MAX: u32 = 5;
/// Days without use, every account, after which automatic warm-ups pause until the next use.
pub const IDLE_DAYS: i64 = 3;

/// Real use as this Mac saw it. One for the person, whatever account they used.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Activity {
    /// When recording began: days before it are unknown, not idle.
    #[serde(default)]
    pub since: u64,
    /// Slots (unix time / `SLOT`) with any use: points the five-hour quota fell, companion-mod
    /// reports, windows the person opened, and relay switches at the five-hour line (2 each).
    #[serde(default)]
    slots: BTreeMap<u64, [u32; 4]>,
    /// Claude and Antigravity share one estimate. Only completed local days feed it.
    #[serde(skip)]
    learned: Cell<Option<Learned>>,
    /// Each account's last real use.
    #[serde(default)]
    pub used: BTreeMap<String, u64>,
    /// AuthBaton's warm-ups, automatic and by hand: the account and when the attempt started.
    #[serde(default)]
    pub sent: Vec<(String, u64)>,
    /// The UTC offset last seen, in seconds east.
    #[serde(default)]
    pub offset: Option<i64>,
    /// When that offset last moved by two hours or more: older days count less.
    #[serde(default)]
    moved: Option<u64>,
}

#[derive(Clone, Copy)]
struct Learned {
    day: i64,
    offset: i64,
    since: u64,
    habits: Habits,
}
/// One successful reading of an account's five-hour window.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub at: u64,
    pub resets_at: Option<u64>,
    /// Remaining percent.
    pub remaining: f64,
}
impl Seen {
    /// The running window's reset time; one already past when read means the window had ended.
    fn window(&self) -> Option<u64> {
        self.resets_at.filter(|r| *r > self.at)
    }
}
impl Activity {
    /// Only local five-hour consumption, with known warm-ups already removed.
    pub fn drops(&self, since: u64, until: u64) -> impl Iterator<Item = (u64, u32)> + '_ {
        self.slots
            .range(since / SLOT..=until / SLOT)
            .filter(|(_, data)| data[DROP] > 0)
            .map(|(&slot, data)| (slot * SLOT, data[DROP]))
    }

    pub fn habits(&self, time: u64) -> Habits {
        let offset = offset(time);
        let day = local_day(time, offset).0;
        if let Some(entry) = self.learned.get()
            && entry.day == day
            && entry.offset == offset
            && entry.since == self.since
        {
            return entry.habits;
        }
        let habits = learn(self, day);
        self.learned.set(Some(Learned {
            day,
            offset,
            since: self.since,
            habits,
        }));
        habits
    }

    fn add(&mut self, time: u64, kind: usize, amount: u32) {
        let index = time / SLOT;
        let slot = self.slots.entry(index).or_default();
        let previous = slot[kind];
        slot[kind] = slot[kind].saturating_add(amount);
        if kind == TURNS {
            slot[kind] = slot[kind].min(TURNS_MAX);
        }
        // A late window reading can belong to yesterday, even just after the 04:00 cut.
        // Use the same slot timestamp as days(), including in fractional-hour time zones.
        if slot[kind] != previous
            && self
                .learned
                .get()
                .is_some_and(|h| day_of(index * SLOT).0 < h.day)
        {
            self.learned.set(None);
        }
    }

    #[cfg(test)]
    pub fn slots(&self) -> &BTreeMap<u64, [u32; 4]> {
        &self.slots
    }
    #[cfg(test)]
    pub fn clear_slots(&mut self) {
        self.slots.clear();
        self.learned.set(None);
    }
    fn used_by(&mut self, id: &str, time: u64) {
        let last = self.used.entry(id.into()).or_default();
        *last = (*last).max(time);
    }
    /// A companion-mod report (a turn ended, or the minute's model report) of a session on `id`.
    pub fn turn(&mut self, id: Option<&str>, time: u64) {
        self.add(time, TURNS, 1);
        if let Some(id) = id {
            self.used_by(id, time);
        }
    }
    /// The relay switched `id` away at its five-hour line: only real use empties a window.
    pub fn exhausted(&mut self, id: &str, time: u64) {
        self.add(time, EXHAUSTED, 2);
        self.used_by(id, time);
    }
    /// AuthBaton sends a warm-up for `id` now.
    pub fn warmed(&mut self, id: &str, time: u64) {
        self.sent.push((id.into(), time));
    }
    /// Two successive readings of one account: a window that opened between them unless one of
    /// our warm-ups opened it, or quota that fell within one window. True when use was recorded.
    pub fn reading(&mut self, id: &str, before: &Seen, after: &Seen) -> bool {
        let Some(end) = after.window() else {
            return false;
        };
        match before.window() {
            Some(old) if old.abs_diff(end) <= 60 => {
                let drop = before.remaining - after.remaining;
                if after.at <= before.at || after.at - before.at > 900 || drop <= 0.0 {
                    return false;
                }
                // A warm-up can take a point of a window (Haiku, rounded), shown up to 10 minutes
                // after it.
                let warmed = self
                    .sent
                    .iter()
                    .any(|(a, t)| a == id && *t <= after.at && after.at - t <= 600);
                if drop <= 1.0 && warmed {
                    return false;
                }
                let middle = before.at + (after.at - before.at) / 2;
                self.add(middle, DROP, drop.round().max(1.0) as u32);
                self.used_by(id, middle);
                true
            }
            _ => {
                let start = end.saturating_sub(WINDOW);
                let ours = self
                    .sent
                    .iter()
                    .any(|(a, t)| a == id && *t + 120 >= start && *t <= start + 720);
                if ours {
                    return false;
                }
                self.add(start, OPENS, 1);
                self.used_by(id, start);
                true
            }
        }
    }
    /// Drops what is too old to matter and accounts no longer here; true when anything went.
    pub fn prune(&mut self, time: u64, ids: &[String]) -> bool {
        let before = (self.slots.len(), self.sent.len(), self.used.len());
        let cutoff = time.saturating_sub(KEEP) / SLOT;
        if self
            .slots
            .first_key_value()
            .is_some_and(|(&first, _)| first < cutoff)
        {
            self.slots = self.slots.split_off(&cutoff);
            self.learned.set(None);
        }
        self.sent.retain(|(_, t)| *t + SENT_KEEP > time);
        self.used.retain(|id, _| ids.contains(id));
        before != (self.slots.len(), self.sent.len(), self.used.len())
    }
    /// The local UTC offset now; true when it changed.
    pub fn zone(&mut self, offset: i64, time: u64) -> bool {
        if self.offset == Some(offset) {
            return false;
        }
        if self.offset.is_some_and(|o| o.abs_diff(offset) >= 7200) {
            self.moved = Some(time);
        }
        self.offset = Some(offset);
        self.learned.set(None);
        true
    }
    /// Whole days without any use since the last (or since recording began), today not counted.
    pub fn idle_days(&self, time: u64) -> i64 {
        let last = self
            .slots
            .keys()
            .next_back()
            .map_or(0, |s| s * SLOT)
            .max(self.since);
        day_of(time).0 - day_of(last).0 - 1
    }
    /// The finished days of the last 56 before `today` with any use, oldest first.
    fn days(&self, today: i64) -> Vec<Day> {
        // The day recording began is partial: its first use is when recording began (an update
        // late in the evening), not when work did (12-02).
        let (began, minute) = day_of(self.since);
        let first = if minute == 0 { began } else { began + 1 };
        let mut days: BTreeMap<i64, [[u32; 4]; 144]> = BTreeMap::new();
        for (slot, counts) in &self.slots {
            let (day, minute) = day_of(slot * SLOT);
            if day >= today || day < today - 56 || day < first {
                continue;
            }
            let cell =
                &mut days.entry(day).or_insert_with(|| [[0; 4]; 144])[(minute / 10) as usize];
            for (c, n) in cell.iter_mut().zip(counts) {
                *c = c.saturating_add(*n);
            }
        }
        days.into_iter()
            .filter_map(|(day, cells)| Day::of(day, &cells))
            .collect()
    }
}

/// One finished day with use.
struct Day {
    day: i64,
    /// Minutes after the cut: when steady work began, and when the last use ended.
    start: i32,
    end: i32,
    /// 0.5 when no steady start was found and the first use stands in.
    sure: f64,
    active: [bool; 144],
}
impl Day {
    fn of(day: i64, cells: &[[u32; 4]; 144]) -> Option<Self> {
        let busy = |k: usize| cells[k].iter().any(|c| *c > 0);
        let first = (0..144).find(|&k| busy(k))?;
        let last = (0..144).rev().find(|&k| busy(k))?;
        // A start is steady when the hour from it has two slots with use, 3 points of quota or
        // 3 reports: one question early in the morning is not the start of work.
        let steady = (first..144).filter(|&k| busy(k)).find(|&k| {
            let hour = k..(k + 6).min(144);
            hour.clone().filter(|&j| busy(j)).count() >= 2
                || hour.clone().map(|j| cells[j][DROP]).sum::<u32>() >= 3
                || hour.map(|j| cells[j][TURNS]).sum::<u32>() >= 3
        });
        Some(Self {
            day,
            start: steady.unwrap_or(first) as i32 * 10,
            end: (last as i32 + 1) * 10,
            sure: if steady.is_some() { 1.0 } else { 0.5 },
            active: std::array::from_fn(busy),
        })
    }
}

/// When the person usually works on one kind of day, in minutes after the 04:00 cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Habit {
    pub start: i32,
    pub end: i32,
    /// A quiet stretch at midday, start and end.
    pub lunch: Option<(i32, i32)>,
    /// Days with use it was learned from; under 3 it leans on the defaults.
    pub samples: usize,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Habits {
    pub weekday: Habit,
    pub weekend: Habit,
}
impl Habits {
    pub fn of(&self, day: i64) -> &Habit {
        if weekend(day) {
            &self.weekend
        } else {
            &self.weekday
        }
    }
}
/// The habits the days before `today` show.
pub fn learn(activity: &Activity, today: i64) -> Habits {
    let days = activity.days(today);
    let moved = activity.moved.map(|t| day_of(t).0);
    let weekday = habit(&days, false, today, moved, None);
    let weekend = habit(&days, true, today, moved, Some(&weekday));
    Habits { weekday, weekend }
}
fn habit(
    days: &[Day],
    on_weekend: bool,
    today: i64,
    moved: Option<i64>,
    weekday: Option<&Habit>,
) -> Habit {
    // Weekdays from the last 28 days (at most 20), weekends from the last 56 (at most 16).
    let (back, most, half_life) = if on_weekend {
        (56, 16, 3.0)
    } else {
        (28, 20, 5.0)
    };
    let active: Vec<&Day> = days
        .iter()
        .rev()
        .filter(|d| weekend(d.day) == on_weekend && d.day >= today - back)
        .take(most)
        .collect();
    // Defaults: weekdays 10:00–22:30; weekends an hour after the weekday start (by 12:00), or
    // 11:00 with nothing learned yet.
    let prior = match weekday {
        None => (360, 1110),
        Some(w) if w.samples > 0 => ((w.start + 60).min(480), 1110),
        Some(_) => (420, 1110),
    };
    let n = active.len();
    if n == 0 {
        return Habit {
            start: prior.0,
            end: prior.1,
            lunch: None,
            samples: 0,
        };
    }
    // Newer days weigh more, by place among days with use rather than by date, so a holiday
    // does not wipe the habit out.
    let mut weights: Vec<f64> = active
        .iter()
        .enumerate()
        .map(|(r, d)| d.sure * 0.5f64.powf(r as f64 / half_life))
        .collect();
    let mut faded = vec![false; n];
    // Three days in a row an hour or more off the older habit: the older days count less.
    if n >= 6 {
        let before = quantile(&active[3..], &weights[3..], |d| d.start, 0.35);
        let earlier = active[..3].iter().all(|d| d.start + 60 <= before);
        let later = active[..3].iter().all(|d| d.start >= before + 60);
        if earlier || later {
            faded[3..].iter_mut().for_each(|f| *f = true);
        }
    }
    // So do days before the time zone moved by two hours or more.
    if let Some(moved) = moved {
        for (f, d) in faded.iter_mut().zip(&active) {
            *f |= d.day < moved;
        }
    }
    for (w, f) in weights.iter_mut().zip(&faded) {
        if *f {
            *w *= 0.15;
        }
    }
    let start = floor10(quantile(&active, &weights, |d| d.start, 0.35));
    let end = ceil10(quantile(&active, &weights, |d| d.end, 0.80));
    // Few days lean on the defaults.
    let alpha = match (n, on_weekend) {
        (1, _) => 0.5,
        (2, false) => 0.75,
        _ => 1.0,
    };
    let blend =
        |learned: i32, prior: i32| alpha * f64::from(learned) + (1.0 - alpha) * f64::from(prior);
    let start = floor10(blend(start, prior.0).floor() as i32);
    let end = ceil10(blend(end, prior.1).ceil() as i32);
    let lunch = if n >= 3 {
        lunch(&active, &weights, start, end)
    } else {
        None
    };
    Habit {
        start,
        end,
        lunch,
        samples: n,
    }
}
/// The smallest value whose share of the weight below and at it reaches `q`.
fn quantile(days: &[&Day], weights: &[f64], value: impl Fn(&Day) -> i32, q: f64) -> i32 {
    let mut pairs: Vec<(i32, f64)> = days
        .iter()
        .zip(weights)
        .map(|(d, w)| (value(d), *w))
        .collect();
    pairs.sort_by_key(|p| p.0);
    let total: f64 = pairs.iter().map(|p| p.1).sum();
    let mut sum = 0.0;
    for (v, w) in &pairs {
        sum += w;
        if sum >= q * total - 1e-9 {
            return *v;
        }
    }
    pairs.last().map_or(0, |p| p.0)
}
/// A midday stretch the days are mostly quiet in (a slot counts as used on a day when it or a
/// slot beside it was): 40 to 150 minutes of slots used on at most a quarter of the days, between
/// an hour after the start and six hours after it (and an hour before the end), with use on at
/// least 45% before it and in the two hours after it. The longest wins, then the one nearest
/// two and a half hours after the start. It is reported a slot wider on each side: the quiet
/// slots beside it read as used only through their used neighbour.
fn lunch(days: &[&Day], weights: &[f64], start: i32, end: i32) -> Option<(i32, i32)> {
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return None;
    }
    let p: Vec<f64> = (0..144usize)
        .map(|k| {
            days.iter()
                .zip(weights)
                .filter(|(d, _)| (k.saturating_sub(1)..=(k + 1).min(143)).any(|j| d.active[j]))
                .map(|(_, w)| w)
                .sum::<f64>()
                / total
        })
        .collect();
    let slot = |minute: i32| (minute / 10).clamp(0, 144) as usize;
    let (low, high) = (slot(start + 60), slot((end - 60).min(start + 360)));
    let mean = |a: usize, b: usize| (a < b).then(|| p[a..b].iter().sum::<f64>() / (b - a) as f64);
    let near = slot(start + 150) as i64;
    let mut best: Option<(usize, usize)> = None;
    let mut k = low;
    while k < high {
        if p[k] > 0.25 {
            k += 1;
            continue;
        }
        let from = k;
        while k < high && p[k] <= 0.25 {
            k += 1;
        }
        let quiet = (4..=15).contains(&(k - from))
            && mean(slot(start), from).is_some_and(|m| m >= 0.45)
            && mean(k, (k + 12).min(144)).is_some_and(|m| m >= 0.45);
        let better = best.is_none_or(|(f, t)| {
            k - from > t - f
                || (k - from == t - f && (from as i64 - near).abs() < (f as i64 - near).abs())
        });
        if quiet && better {
            best = Some((from, k));
        }
    }
    best.map(|(from, to)| ((from as i32 - 1) * 10, (to as i32 + 1) * 10))
}

/// Where one day's warm-ups start for `n` accounts in order, in minutes after the cut (before it
/// when negative), and what the first one was moved to meet.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub starts: Vec<i32>,
    pub snap: Snap,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Snap {
    #[default]
    None,
    /// The first account's window refills as lunch starts.
    LunchStart,
    /// It refills as lunch ends.
    LunchEnd,
}
/// The first account leads the start of work by 3 hours, 20 minutes more for each other account
/// (4 hours at most), moved to refill as lunch starts or ends when that is close; the others
/// follow 20–50 minutes apart, the last at least 80 minutes before the start and every one at
/// least an hour before it.
pub fn layout(habit: &Habit, n: usize) -> Layout {
    if n == 0 {
        return Layout {
            starts: vec![],
            snap: Snap::None,
        };
    }
    let s = habit.start;
    let lead = (180 + (n as i32 - 1) * 20).min(240);
    let refill = floor10(s - lead) + 300;
    let (refill, snap) = match habit.lunch {
        Some((b0, _)) if (s + 90..=s + 180).contains(&b0) && (b0 - refill).abs() <= 45 => {
            (b0, Snap::LunchStart)
        }
        Some((b0, b1)) if (s + 90..=s + 210).contains(&b1) && refill > b0 && refill <= b1 + 30 => {
            (b1, Snap::LunchEnd)
        }
        _ => (refill, Snap::None),
    };
    let first = floor10(refill - 300);
    let step = if n <= 1 {
        0
    } else {
        floor10((s - first - 80).max(0) / (n as i32 - 1)).clamp(20, 50)
    };
    Layout {
        starts: (0..n as i32)
            .map(|i| (first + i * step).min(s - 60))
            .collect(),
        snap,
    }
}
/// The last moment of day `day` a warm-up for a place may go: 30 minutes before the usual end of
/// work, so its window ends 10 minutes before the place's start the next day, and within 19 h
/// 10 min of the day's start.
pub fn stop(day: i64, habit: &Habit, start: i32, next: i32) -> u64 {
    at(day, habit.end - 30)
        .min(at(day + 1, next - 310))
        .min(at(day, start + 1150))
}

/// One layout per kind of day, shared by every rank in this queue. Claude and
/// Antigravity use the same placement rules, including spans fixed by prior use.
pub struct Schedule<'a> {
    habits: &'a Habits,
    time: u64,
    today: i64,
    weekday: Layout,
    weekend: Layout,
}

impl<'a> Schedule<'a> {
    pub fn new(habits: &'a Habits, time: u64, count: usize) -> Self {
        Self {
            habits,
            time,
            today: day_of(time).0,
            weekday: layout(&habits.weekday, count),
            weekend: layout(&habits.weekend, count),
        }
    }

    fn layout(&self, day: i64) -> &Layout {
        if weekend(day) {
            &self.weekend
        } else {
            &self.weekday
        }
    }

    pub fn place(&self, rank: usize, fixed: Option<&Span>, queued: bool, alone: bool) -> Auto {
        let spans: Vec<Span> = (self.today - 1..=self.today + 1)
            .map(|day| {
                if let Some(span) = fixed.filter(|f| f.day == day) {
                    return span.clone();
                }
                let layout = self.layout(day);
                let start = layout.starts[rank];
                let next = self.layout(day + 1).starts[rank];
                Span {
                    day,
                    start: at(day, start),
                    stop: stop(day, self.habits.of(day), start, next),
                    rank,
                    count: layout.starts.len(),
                    step: if rank == 0 {
                        0
                    } else {
                        start - layout.starts[rank - 1]
                    },
                    snap: if rank == 0 { layout.snap } else { Snap::None },
                    alone,
                    queued,
                }
            })
            .collect();
        let explain = spans
            .iter()
            .find(|s| s.stop >= self.time)
            .map(|s| explain(s, self.habits.of(s.day), self.time))
            .unwrap_or_default();
        Auto {
            spans,
            skipped: false,
            explain,
        }
    }
}

/// The automatic span of one day for one account. Kept with the plan once the day's first window
/// starts, so the day is not reordered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub day: i64,
    pub start: u64,
    pub stop: u64,
    /// Place in the warm-up order, from 0.
    pub rank: usize,
    /// Accounts in that order.
    pub count: usize,
    /// Minutes after the account before it.
    pub step: i32,
    pub snap: Snap,
    /// Placed on its own: in use only in Claude 桌面, outside the order.
    pub alone: bool,
    /// Its place is the relay queue's.
    pub queued: bool,
}
/// What automatic warm-up makes of one account at the last look.
#[derive(Clone, Debug, Default)]
pub struct Auto {
    /// Yesterday's, today's and tomorrow's spans; none when skipped.
    pub spans: Vec<Span>,
    pub skipped: bool,
    pub explain: String,
}
impl Auto {
    pub fn skip(explain: String) -> Self {
        Self {
            spans: vec![],
            skipped: true,
            explain,
        }
    }
    /// The span `time` is in.
    pub fn current(&self, time: u64) -> Option<&Span> {
        self.spans
            .iter()
            .find(|s| s.start <= time && time <= s.stop)
    }
    /// The span shown: the current one, else the next.
    pub fn shown(&self, time: u64) -> Option<&Span> {
        self.spans.iter().find(|s| s.stop >= time)
    }
    /// When the next warm-up is expected: as the running window resets if that is within a span,
    /// otherwise at the next span's start. None while one is due now.
    pub fn next(&self, time: u64, resets_at: Option<u64>) -> Option<u64> {
        let after = resets_at.filter(|e| *e > time).unwrap_or(time);
        let span = self.spans.iter().find(|s| s.stop >= after)?;
        if span.start <= after {
            (after > time).then_some(after)
        } else {
            Some(span.start)
        }
    }
}
/// The sentence under the account's start: why its warm-ups start when they do.
pub fn explain(span: &Span, habit: &Habit, time: u64) -> String {
    let start = crate::auto_order::clock(span.start, time);
    if habit.samples < 3 {
        return format!(
            "还在学习作息（已记录 {} 天），暂按默认 {} 开工推算，{start} 开始。",
            habit.samples,
            hm(habit.start)
        );
    }
    let kind = if weekend(span.day) {
        "周末"
    } else {
        "工作日"
    };
    let place = if span.alone {
        String::new()
    } else if span.queued {
        format!("排接力第 {} 位，", span.rank + 1)
    } else if span.count >= 2 {
        format!("排第 {} 位，", span.rank + 1)
    } else {
        String::new()
    };
    let work = hm(habit.start);
    if span.rank > 0 {
        return format!(
            "{kind}多在 {work} 开工，{place}比 #{} 错开 {} 分钟，避免同时见底。",
            span.rank, span.step
        );
    }
    match (span.snap, habit.lunch) {
        (Snap::LunchStart, Some((b0, _))) => format!(
            "{kind}多在 {work} 开工、{} 午休，{place}{start} 预热正好午休时回满。",
            hm(b0)
        ),
        (Snap::LunchEnd, Some((_, b1))) => format!(
            "{kind}多在 {work} 开工、{} 午休结束，{place}{start} 预热正好午休回来时回满。",
            hm(b1)
        ),
        _ => format!(
            "{kind}多在 {work} 开工，{place}{start} 预热后 {} 首次回满。",
            // On the start's day, so a start tomorrow does not say it twice.
            crate::auto_order::clock(span.start + WINDOW, span.start)
        ),
    }
}
/// A clock time of minutes after the cut.
pub fn hm(minute: i32) -> String {
    let m = (CUT + minute).rem_euclid(1440);
    format!("{:02}:{:02}", m / 60, m % 60)
}

fn floor10(minutes: i32) -> i32 {
    minutes.div_euclid(10) * 10
}
fn ceil10(minutes: i32) -> i32 {
    -floor10(-minutes)
}
fn localtime(time: i64) -> libc::tm {
    let t = time as libc::time_t;
    // SAFETY: localtime_r only writes the struct given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}
/// The day a moment belongs to (days since 1970-01-01 of its local date, the day starting at
/// 04:00) and its minute after that cut, both read off the local clock: on a day the clocks change,
/// 05:00 is still an hour after the cut.
pub fn day_of(time: u64) -> (i64, i32) {
    local_day(time, offset(time))
}
// The offset at this instant already gives the local wall clock. Reconstructing
// midnight with timegm for every slot used to dominate the service loop.
fn local_day(time: u64, offset: i64) -> (i64, i32) {
    let local = time as i64 + offset - i64::from(CUT) * 60;
    (
        local.div_euclid(86400),
        (local.rem_euclid(86400) / 60) as i32,
    )
}
/// The moment `minute` minutes after the cut of `day` (counting on past the day, or back
/// before it when negative), on the local clock.
pub fn at(day: i64, minute: i32) -> u64 {
    let t = (day * 86400) as libc::time_t;
    // SAFETY: gmtime_r writes the struct given; mktime reads and normalises it.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&t, &mut tm);
        (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (CUT / 60, CUT % 60 + minute, 0, -1);
        libc::mktime(&mut tm).max(0) as u64
    }
}
pub fn weekend(day: i64) -> bool {
    // 1970-01-01 was a Thursday.
    matches!((day + 4).rem_euclid(7), 0 | 6)
}
/// The local UTC offset at a moment, in seconds east.
pub fn offset(time: u64) -> i64 {
    localtime(time as i64).tm_gmtoff
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minutes after the cut of a clock time.
    fn m(clock: &str) -> i32 {
        let (h, min) = clock.split_once(':').unwrap();
        (h.parse::<i32>().unwrap() * 60 + min.parse::<i32>().unwrap() - CUT).rem_euclid(1440)
    }
    fn usual(start: &str, end: &str, lunch: Option<(&str, &str)>) -> Habit {
        Habit {
            start: m(start),
            end: m(end),
            lunch: lunch.map(|(a, b)| (m(a), m(b))),
            samples: 10,
        }
    }
    fn clocks(layout: &Layout) -> Vec<String> {
        layout.starts.iter().map(|s| hm(*s)).collect()
    }
    /// A day of the given weekday (0 is Sunday) in 2024.
    fn weekday(name: i64) -> i64 {
        (19_750..).find(|d| (d + 4) % 7 == name).unwrap()
    }
    /// Use on `day` from `from` to `to` (clock times), one report a slot.
    fn work(activity: &mut Activity, day: i64, from: &str, to: &str) {
        let (from, to) = (m(from), m(to));
        let to = if to <= from { to + 1440 } else { to };
        for minute in (from..to).step_by(10) {
            activity.turn(None, at(day, minute));
        }
    }

    #[test]
    fn the_examples_place_one_to_four_accounts_from_an_eleven_oclock_start() {
        let habit = usual("11:00", "22:30", None);
        assert_eq!(clocks(&layout(&habit, 1)), ["08:00"]);
        assert_eq!(clocks(&layout(&habit, 2)), ["07:40", "08:30"]);
        assert_eq!(clocks(&layout(&habit, 3)), ["07:20", "08:10", "09:00"]);
        assert_eq!(
            clocks(&layout(&habit, 4)),
            ["07:00", "07:50", "08:40", "09:30"]
        );
        assert_eq!(layout(&habit, 3).snap, Snap::None);
    }

    #[test]
    fn a_workday_with_lunch_and_a_weekend_day_go_as_the_spec_works_them_out() {
        let workday = usual("10:30", "23:30", Some(("12:30", "13:30")));
        let placed = layout(&workday, 3);
        assert_eq!(clocks(&placed), ["07:30", "08:20", "09:10"]);
        // The first window refills as lunch starts.
        assert_eq!(placed.snap, Snap::LunchStart);
        let monday = weekday(1);
        for start in &placed.starts {
            assert_eq!(
                day_of(stop(monday, &workday, *start, *start)),
                (monday, m("23:00"))
            );
        }
        let weekend = usual("14:00", "23:30", None);
        let placed = layout(&weekend, 3);
        assert_eq!(clocks(&placed), ["10:20", "11:10", "12:00"]);
        let saturday = weekday(6);
        for start in &placed.starts {
            assert_eq!(
                day_of(stop(saturday, &weekend, *start, *start)),
                (saturday, m("23:00"))
            );
        }
        // Lunch starting too soon after work starts, with the first refill inside it: the window
        // refills as lunch ends instead.
        let early = usual("10:00", "22:00", Some(("11:00", "12:30")));
        let placed = layout(&early, 1);
        assert_eq!(
            (clocks(&placed), placed.snap),
            (vec!["07:30".to_string()], Snap::LunchEnd)
        );
        // Neither close: the first refill stays 3 hours after the lead.
        let far = usual("10:00", "22:00", Some(("15:00", "16:00")));
        assert_eq!(
            layout(&far, 1),
            Layout {
                starts: vec![m("07:00")],
                snap: Snap::None
            }
        );
    }

    #[test]
    fn the_last_window_of_a_day_ends_before_the_next_days_first_start() {
        let sunday = weekday(0);
        let monday = sunday + 1;
        let workday = usual("10:30", "23:30", Some(("12:30", "13:30")));
        let monday_starts = layout(&workday, 3).starts;
        // A Sunday that goes on to 03:30: its stop is what keeps Monday clear.
        for end in ["23:30", "03:30"] {
            let sunday_habit = usual("14:00", end, None);
            let sunday_starts = layout(&sunday_habit, 3).starts;
            for (i, start) in sunday_starts.iter().enumerate() {
                let last = stop(sunday, &sunday_habit, *start, monday_starts[i]);
                // The last window starts by the stop, rounded down, and lasts five hours.
                let ends = last / SLOT * SLOT + WINDOW;
                assert!(ends + 600 <= at(monday, monday_starts[i]), "{end} #{i}");
                if end == "23:30" {
                    assert_eq!(day_of(last), (sunday, m("23:00")));
                }
            }
        }
        // Nor does a day's chain go past 19 hours 10 minutes from its start.
        let long = usual("06:00", "03:50", None);
        let start = layout(&long, 1).starts[0];
        assert_eq!(
            stop(monday, &long, start, start + 1440),
            at(monday, start + 1150)
        );
    }

    #[test]
    fn learning_finds_the_start_end_and_lunch_of_workdays_from_their_slots() {
        let mut activity = Activity::default();
        let today = weekday(1) + 28;
        for day in today - 28..today {
            if weekend(day) {
                continue;
            }
            work(&mut activity, day, "10:30", "12:30");
            work(&mut activity, day, "13:30", "23:30");
            // One early question is not the start of work.
            activity.turn(None, at(day, m("07:00")));
        }
        let habits = learn(&activity, today);
        assert_eq!(
            habits.weekday,
            Habit {
                start: m("10:30"),
                end: m("23:30"),
                lunch: Some((m("12:30"), m("13:30"))),
                samples: 20,
            }
        );
        assert_eq!(
            clocks(&layout(&habits.weekday, 3)),
            ["07:30", "08:20", "09:10"]
        );
        // Nothing on weekends yet: an hour after the weekday start, by 12:00.
        assert_eq!(
            habits.weekend,
            Habit {
                start: m("11:30"),
                end: m("22:30"),
                lunch: None,
                samples: 0,
            }
        );
        assert!(std::ptr::eq(habits.of(today), &habits.weekday));
        assert!(std::ptr::eq(habits.of(weekday(6)), &habits.weekend));
        // A day of a single question starts there, and counts half.
        let mut single = Activity::default();
        single.turn(None, at(today - 7, m("09:00")));
        let day = &single.days(today)[0];
        assert_eq!(
            (day.start, day.end, day.sure),
            (m("09:00"), m("09:10"), 0.5)
        );
    }

    #[test]
    fn three_days_an_hour_off_move_the_habit_at_once_and_two_do_not() {
        let learn_with = |recent: usize| {
            let mut activity = Activity::default();
            let today = weekday(1) + 28;
            let days: Vec<i64> = (today - 28..today).filter(|d| !weekend(*d)).collect();
            for (i, day) in days.iter().enumerate() {
                let start = if i + recent >= days.len() {
                    "13:00"
                } else {
                    "10:30"
                };
                work(&mut activity, *day, start, "20:00");
            }
            learn(&activity, today).weekday.start
        };
        assert_eq!(hm(learn_with(2)), "10:30");
        assert_eq!(hm(learn_with(3)), "13:00");
    }

    #[test]
    fn days_before_the_time_zone_moved_two_hours_count_less() {
        let mut activity = Activity::default();
        assert!(activity.zone(8 * 3600, 1000));
        assert!(!activity.zone(8 * 3600, 2000));
        assert!(activity.zone(9 * 3600, 3000) && activity.moved.is_none());
        let today = weekday(1) + 28;
        let days: Vec<i64> = (today - 20..today).filter(|d| !weekend(*d)).collect();
        for (i, day) in days.iter().enumerate() {
            let start = if i + 2 >= days.len() {
                "13:00"
            } else {
                "10:30"
            };
            work(&mut activity, *day, start, "20:00");
        }
        assert_eq!(hm(learn(&activity, today).weekday.start), "10:30");
        assert!(activity.zone(7 * 3600, at(days[days.len() - 2], 0)));
        assert!(activity.moved.is_some());
        assert_eq!(hm(learn(&activity, today).weekday.start), "13:00");
    }

    #[test]
    fn the_day_recording_began_is_not_learned() {
        let today = weekday(3) + 28;
        let mut activity = Activity {
            since: at(today - 2, m("23:23")),
            ..Default::default()
        };
        // Updated late on Monday evening and used until midnight: not a Monday that began at 23:20.
        work(&mut activity, today - 2, "23:20", "23:59");
        let habits = learn(&activity, today);
        assert_eq!((hm(habits.weekday.start), habits.weekday.samples), ("10:00".into(), 0));
        // Tuesday was recorded whole.
        work(&mut activity, today - 1, "10:30", "20:00");
        let habits = learn(&activity, today);
        assert_eq!((hm(habits.weekday.start), habits.weekday.samples), ("10:10".into(), 1));
    }
    #[test]
    fn a_few_days_lean_on_the_defaults() {
        let start = |days: usize, weekend_days: bool| {
            let mut activity = Activity::default();
            let today = weekday(1) + 28;
            let picked: Vec<i64> = (today - 28..today)
                .rev()
                .filter(|d| weekend(*d) == weekend_days)
                .take(days)
                .collect();
            for day in picked {
                work(&mut activity, day, "12:00", "18:00");
            }
            let habits = learn(&activity, today);
            let habit = if weekend_days {
                habits.weekend
            } else {
                habits.weekday
            };
            (hm(habit.start), habit.samples)
        };
        assert_eq!(start(0, false), ("10:00".into(), 0));
        assert_eq!(start(1, false), ("11:00".into(), 1));
        assert_eq!(start(2, false), ("11:30".into(), 2));
        assert_eq!(start(3, false), ("12:00".into(), 3));
        // Weekends: 11:00 with nothing learned, then half way, then all learned from two days.
        assert_eq!(start(0, true), ("11:00".into(), 0));
        assert_eq!(start(1, true), ("11:30".into(), 1));
        assert_eq!(start(2, true), ("12:00".into(), 2));
        let empty = learn(&Activity::default(), weekday(1));
        assert_eq!(
            (hm(empty.weekday.end), empty.weekday.lunch),
            ("22:30".into(), None)
        );
    }

    fn seen(at: u64, resets_at: Option<u64>, remaining: f64) -> Seen {
        Seen {
            at,
            resets_at,
            remaining,
        }
    }

    #[test]
    fn learning_reuses_finished_days_and_follows_the_four_am_cut() {
        let day = weekday(2);
        let mut a = Activity {
            since: at(day - 8, 0),
            ..Default::default()
        };
        work(&mut a, day - 1, "10:00", "20:00");
        let first = a.habits(at(day, 0));
        assert_eq!(first.weekday.samples, 1);
        work(&mut a, day, "09:00", "19:00");
        a.warmed("a", at(day, 30));
        a.exhausted("a", at(day, 600));
        assert!(
            a.learned.get().is_some(),
            "today's activity cannot affect finished days"
        );
        let cut = at(day + 1, 0);
        assert_eq!(a.habits(cut - 1), first);
        assert_eq!(a.habits(cut), learn(&a, day + 1));
        assert_eq!(a.habits(cut).weekday.samples, 2);
        assert_eq!(a.habits(cut - 1), first, "clock moved back across the cut");
        let saved = serde_json::to_value(&a).unwrap();
        assert!(saved.get("learned").is_none());
        let restored: Activity = serde_json::from_value(saved).unwrap();
        assert!(restored.learned.get().is_none());
        assert_eq!(restored.habits(cut), a.habits(cut));
    }

    #[test]
    fn late_readings_pruning_and_zone_changes_invalidate_learning() {
        let day = weekday(2);
        let time = at(day, 1);
        let mut a = Activity {
            since: at(day - 60, 0),
            ..Default::default()
        };
        a.zone(offset(time), time);
        assert_eq!(a.habits(time).weekday.samples, 0);
        // A reading arriving just after the cut describes an opening before it.
        let reset = at(day - 1, m("23:30")) + WINDOW;
        assert!(a.reading(
            "a",
            &seen(time - 10, None, 100.0),
            &seen(time, Some(reset), 99.0)
        ));
        assert_eq!(a.habits(time).weekday.samples, 1);
        assert_eq!(a.habits(time), learn(&a, day));
        a.turn(None, at(day - 56, 10));
        a.habits(time);
        assert!(a.prune(at(day, 70), &["a".into()]));
        assert!(a.learned.get().is_none());
        assert_eq!(a.habits(time), learn(&a, day));
        assert!(a.zone(offset(time) + 7200, time));
        assert!(a.learned.get().is_none());
        assert_eq!(a.habits(time), learn(&a, day));
    }

    #[test]
    fn with_only_warmups_and_no_person_every_slot_stays_empty() {
        let mut activity = Activity::default();
        let mut time = at(weekday(1), m("07:31"));
        let mut before = seen(time - 300, None, 100.0);
        let mut window: Option<u64> = None;
        let mut remaining = 100.0;
        // Two days of warm-ups: each time a window ends the next warm-up starts one, read every 5
        // minutes; the usage endpoint shows a new window a little late and its point later still.
        for _ in 0..(2 * 288) {
            if window.is_none_or(|end| time >= end + 60) {
                activity.warmed("a", time);
                window = Some(time / SLOT * SLOT + WINDOW);
                remaining = 100.0;
            }
            let end = window.filter(|end| *end > time);
            let shown = if time < window.unwrap() - WINDOW + 120 {
                None
            } else {
                end
            };
            if shown.is_some() && time >= window.unwrap() - WINDOW + 400 {
                remaining = 99.0;
            }
            let after = seen(time, shown.or(window), remaining);
            activity.reading("a", &before, &after);
            before = after;
            time += 300;
        }
        assert!(activity.slots.is_empty() && activity.used.is_empty());
        assert!(!activity.sent.is_empty());
    }

    #[test]
    fn windows_the_person_opens_and_quota_they_use_are_recorded() {
        let mut activity = Activity::default();
        let t = at(weekday(1), m("10:00"));
        // Opened between two readings: counted where it started.
        assert!(activity.reading(
            "a",
            &seen(t, None, 100.0),
            &seen(t + 300, Some(t + WINDOW - 120), 97.0)
        ));
        assert_eq!(activity.slots[&((t - 120) / SLOT)], [0, 0, 1, 0]);
        assert_eq!(activity.used["a"], t - 120);
        // A new window right after the last one ended counts too.
        assert!(activity.reading(
            "a",
            &seen(t, Some(t - 10), 0.0),
            &seen(t + 300, Some(t + WINDOW), 100.0)
        ));
        // One a warm-up of ours opened does not, nor does a reading that shows no window.
        activity.warmed("b", t + 30);
        assert!(!activity.reading(
            "b",
            &seen(t, None, 100.0),
            &seen(t + 300, Some(t + WINDOW), 100.0)
        ));
        assert!(!activity.reading(
            "b",
            &seen(t, Some(t + 60), 100.0),
            &seen(t + 300, None, 100.0)
        ));
        // Quota falling within a window, readings at most 15 minutes apart: at their middle,
        // weighted by the points.
        let end = t + 3 * 3600;
        assert!(activity.reading(
            "c",
            &seen(t + 600, Some(end), 80.0),
            &seen(t + 1200, Some(end), 75.0)
        ));
        assert_eq!(activity.slots[&((t + 900) / SLOT)][DROP], 5);
        assert!(!activity.reading(
            "c",
            &seen(t, Some(end), 80.0),
            &seen(t + 901, Some(end), 70.0)
        ));
        assert!(!activity.reading(
            "c",
            &seen(t, Some(end), 80.0),
            &seen(t + 300, Some(end), 80.0)
        ));
        // A point within 10 minutes of a warm-up is the warm-up's; two points are the person's.
        activity.warmed("c", t + 7200);
        assert!(!activity.reading(
            "c",
            &seen(t + 7000, Some(end), 60.0),
            &seen(t + 7500, Some(end), 59.0)
        ));
        assert!(activity.reading(
            "c",
            &seen(t + 7000, Some(end), 59.0),
            &seen(t + 7500, Some(end), 57.0)
        ));
        assert!(activity.reading(
            "c",
            &seen(t + 7800, Some(end), 57.0),
            &seen(t + 8100, Some(end), 56.0)
        ));
        assert_eq!(activity.used["c"], t + 7950);
    }

    #[test]
    fn reports_count_at_most_five_a_slot_and_a_line_switch_counts_two() {
        let mut activity = Activity::default();
        let t = at(weekday(2), m("15:00"));
        for _ in 0..7 {
            activity.turn(Some("a"), t);
        }
        activity.turn(None, t + 60);
        assert_eq!(activity.slots[&(t / SLOT)][TURNS], 5);
        assert_eq!(activity.used["a"], t);
        activity.exhausted("b", t + 900);
        assert_eq!(activity.slots[&((t + 900) / SLOT)], [0, 0, 0, 2]);
        assert_eq!(activity.used["b"], t + 900);
    }

    #[test]
    fn idle_days_count_whole_days_without_use_and_old_records_go() {
        let monday = weekday(1);
        let mut activity = Activity {
            since: at(monday - 30, 0),
            ..Default::default()
        };
        activity.turn(Some("a"), at(monday, m("23:00")));
        // Tuesday, Wednesday and Thursday without use: from Friday it pauses.
        assert_eq!(activity.idle_days(at(monday + 1, m("09:00"))), 0);
        assert_eq!(activity.idle_days(at(monday + 3, m("23:59"))), 2);
        assert_eq!(activity.idle_days(at(monday + 4, m("05:00"))), 3);
        // Work past midnight belongs to the day before: Friday 02:00 is Thursday's.
        activity.turn(None, at(monday + 3, m("02:00")));
        assert_eq!(activity.idle_days(at(monday + 4, m("05:00"))), 0);
        // Days before recording began are not idle.
        let fresh = Activity {
            since: at(monday + 3, m("12:00")),
            ..Default::default()
        };
        assert!(fresh.idle_days(at(monday + 4, m("12:00"))) < IDLE_DAYS);
        activity.warmed("a", at(monday, 0));
        activity.used.insert("gone".into(), at(monday, 0));
        assert!(activity.prune(at(monday + 57, m("05:00")), &["a".into()]));
        assert_eq!(activity.slots.len(), 1);
        assert!(activity.sent.is_empty() && !activity.used.contains_key("gone"));
        assert!(!activity.prune(at(monday + 57, m("05:00")), &["a".into()]));
    }

    #[test]
    fn the_sentence_says_why_the_start_is_when_it_is() {
        let monday = weekday(1);
        let workday = usual("10:30", "23:30", Some(("12:30", "13:30")));
        let placed = layout(&workday, 3);
        let span = |rank: usize| Span {
            day: monday,
            start: at(monday, placed.starts[rank]),
            stop: at(monday, m("23:00")),
            rank,
            count: 3,
            step: if rank == 0 { 0 } else { 50 },
            snap: if rank == 0 { placed.snap } else { Snap::None },
            alone: false,
            queued: true,
        };
        let now = at(monday, m("06:00"));
        assert_eq!(
            explain(&span(0), &workday, now),
            "工作日多在 10:30 开工、12:30 午休，排接力第 1 位，07:30 预热正好午休时回满。"
        );
        assert_eq!(
            explain(&span(1), &workday, now),
            "工作日多在 10:30 开工，排接力第 2 位，比 #1 错开 50 分钟，避免同时见底。"
        );
        // Seen the evening before, the start is tomorrow's.
        let alone = Span {
            snap: Snap::None,
            alone: true,
            count: 1,
            ..span(0)
        };
        let plain = usual("10:30", "23:30", None);
        assert_eq!(
            explain(&alone, &plain, at(monday - 1, m("20:00"))),
            "工作日多在 10:30 开工，明天 07:30 预热后 12:30 首次回满。"
        );
        let few = Habit {
            samples: 1,
            ..plain
        };
        assert_eq!(
            explain(&alone, &few, now),
            "还在学习作息（已记录 1 天），暂按默认 10:30 开工推算，07:30 开始。"
        );
    }

    /// Days since 1970-01-01 of a date.
    fn date(year: i32, month: i32, day: i32) -> i64 {
        // SAFETY: timegm only reads and normalises the struct given.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            (tm.tm_year, tm.tm_mon, tm.tm_mday) = (year - 1900, month - 1, day);
            libc::timegm(&mut tm).div_euclid(86400)
        }
    }
    /// Runs `test` of this binary again in a child process with `TZ` set, so the zone never
    /// reaches the other tests of this process.
    fn in_zone(zone: &str, test: &str) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--ignored", "--test-threads=1"])
            .env("TZ", zone)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && text.contains("1 passed"),
            "{text}"
        );
    }
    #[test]
    fn days_follow_the_wall_clock_when_los_angeles_changes_its_clocks() {
        for test in ["spring_forward", "fall_back"] {
            in_zone(
                "America/Los_Angeles",
                &format!("habit::tests::{test}_in_los_angeles"),
            );
        }
    }
    #[test]
    #[ignore = "run in a child process with TZ=America/Los_Angeles"]
    fn spring_forward_in_los_angeles() {
        // Sunday 8 March 2026: 02:00 PST becomes 03:00 PDT.
        let day = date(2026, 3, 8);
        assert_eq!(offset(at(day - 1, m("14:00"))), -8 * 3600);
        let five = at(day, m("05:00"));
        assert_eq!(offset(five), -7 * 3600);
        assert_eq!(day_of(five), (day, 60));
        // 03:30 that night is half an hour before Saturday's day ends.
        assert_eq!(day_of(at(day - 1, m("03:30"))), (day - 1, m("03:30")));
        for minute in (0..1440).step_by(10) {
            assert_eq!(day_of(at(day, minute)), (day, minute));
            // The hour the clocks skip does not exist.
            if !(m("02:00")..m("03:00")).contains(&minute) {
                assert_eq!(day_of(at(day - 1, minute)), (day - 1, minute));
            }
        }
    }
    #[test]
    #[ignore = "run in a child process with TZ=America/Los_Angeles"]
    fn fall_back_in_los_angeles() {
        // Sunday 1 November 2026: 02:00 PDT becomes 01:00 PST.
        let day = date(2026, 11, 1);
        let four = at(day, 0);
        assert_eq!(offset(four), -8 * 3600);
        assert_eq!(day_of(four), (day, 0));
        // 01:30 comes twice that night (08:30 and 09:30 UTC); both are Saturday's.
        for utc in [8, 9] {
            let half_past_one = day as u64 * 86400 + utc * 3600 + 1800;
            assert_eq!(day_of(half_past_one), (day - 1, m("01:30")));
        }
        for minute in (0..1440).step_by(10) {
            assert_eq!(day_of(at(day, minute)), (day, minute));
            assert_eq!(day_of(at(day - 1, minute)), (day - 1, minute));
        }
    }
    #[test]
    fn days_and_clock_times_run_from_four_in_the_morning() {
        let monday = weekday(1);
        assert!(!weekend(monday) && weekend(monday - 1) && weekend(monday + 5));
        assert_eq!(day_of(at(monday, 0)), (monday, 0));
        assert_eq!(day_of(at(monday, m("03:59"))), (monday, m("03:59")));
        assert_eq!(day_of(at(monday, -1)), (monday - 1, 1439));
        assert_eq!(
            (hm(0), hm(-60), hm(1200)),
            ("04:00".into(), "03:00".into(), "00:00".into())
        );
        assert_eq!(
            (floor10(-15), ceil10(-15), floor10(15), ceil10(15)),
            (-20, -10, 10, 20)
        );
    }
}
