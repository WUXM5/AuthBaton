//! Claude Code capacity protection. Amounts are weekly percentage points above each
//! account's own line. A rate here is per elapsed hour, unlike Pace::r (active hours).
use crate::auto_order::Scored;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const STEP: u64 = 300;
const DAY: u64 = 86400 / STEP;
const WEEK: u64 = 7 * DAY;
const EPS: f64 = 1e-8;

/// One sparse, bounded series for this Mac. Cumulative totals permit two window
/// lookups without scanning a week on every queue read. No account identities.
#[derive(Default, Serialize, Deserialize, Debug)]
pub struct Demand {
    since: u64,
    totals: VecDeque<(u64, f64)>,
}

impl Demand {
    pub fn new(since: u64) -> Self {
        Self {
            since,
            totals: VecDeque::new(),
        }
    }

    pub fn add(&mut self, time: u64, amount: f64) {
        if amount <= 0.0 || !amount.is_finite() {
            return;
        }
        let slot = time / STEP;
        if let Some((last, total)) = self.totals.back_mut() {
            if *last == slot {
                *total += amount;
                return;
            }
            if *last > slot {
                return;
            }
        }
        let previous = self.totals.back().map_or(0., |&(_, v)| v);
        self.totals.push_back((slot, previous + amount));
        // Keep one predecessor to subtract at the seven-day boundary.
        while self.totals.get(1).is_some_and(|(s, _)| *s + WEEK <= slot) {
            self.totals.pop_front();
        }
    }

    pub fn pace(&self, time: u64) -> f64 {
        let slot = time / STEP;
        let end = self.totals.partition_point(|&(s, _)| s <= slot);
        if end == 0 {
            return 0.25;
        }
        let elapsed = slot.saturating_sub(self.since / STEP) + 1;
        let rate = |span: u64| {
            let start = self.totals.partition_point(|&(s, _)| s + span <= slot);
            let base = if start == 0 {
                0.
            } else {
                self.totals[start - 1].1
            };
            (self.totals[end - 1].1 - base) * 12.0 / elapsed.min(span) as f64
        };
        (0.65 * rate(WEEK) + 0.35 * rate(DAY)).max(0.25)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Capacity {
    week: f64,
    full: f64,
    available: f64,
}

impl Capacity {
    pub fn new(score: &Scored, line: f64, k: f64) -> Option<Self> {
        let week = score.week_left? - line;
        let five = score.five_left? - line;
        (week > 0. && five > 0.).then_some(Self {
            week,
            full: k * (100. - line),
            available: week.min(k * five),
        })
    }

    fn worth_moving_to(self, target: Self) -> bool {
        self.week < self.full
            && target.week >= target.full
            && target.available >= self.available + 0.20 * target.full
    }
}

#[derive(Debug)]
pub struct Protection {
    pub target: usize,
    pub count: usize,
    pub windows: f64,
    pub threshold: f64,
    pub worth_moving: bool,
}

/// Start with the normal slack order. Only the highest eligible running week
/// decides urgency. Unopened weeks can provide backup but are never promoted.
pub fn protect(
    ranked: &mut [Scored],
    current: Option<&str>,
    pace: f64,
    mut capacity: impl FnMut(&Scored) -> Option<Capacity>,
) -> Option<Protection> {
    let mut count = 0;
    let mut windows = 0.;
    let mut total = 0.;
    let mut first = None;
    let mut best = None;
    let mut source = None;
    for (index, score) in ranked.iter().enumerate() {
        if score.tier == 3 || score.cooling {
            continue;
        }
        let Some(c) = capacity(score) else { continue };
        count += 1;
        windows += c.available / c.full;
        if windows >= 2. {
            return None;
        }
        total += c.available;
        if Some(score.id.as_str()) == current {
            source = Some(c);
        }
        if score.tier == 0 {
            first.get_or_insert((index, c.available));
            if best.is_none_or(|(_, prev): (usize, Capacity)| c.week > prev.week + EPS) {
                best = Some((index, c));
            }
        } else if first.is_none() {
            return None;
        }
    }
    let (target, available) = first?;
    let (winner, chosen) = best?;
    let threshold = ((total - available) / pace).clamp(6., 72.);
    if count < 2 || ranked[target].slack? <= threshold {
        return None;
    }
    // Preserve the normal relative order of all other accounts.
    ranked[target..=winner].rotate_right(1);
    Some(Protection {
        target,
        count,
        windows,
        threshold,
        worth_moving: source.is_some_and(|s| s.worth_moving_to(chosen)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auto_order::{Input, Pace, Reading, Window, rank};

    const NOW: u64 = 2_000_100;
    fn account(id: &str, five: f64, week: f64, hours: u64) -> Input {
        Input {
            id: id.into(),
            ready: true,
            floor: 0.,
            reading: Some(Reading {
                checked_at: NOW,
                five: Some(Window {
                    remaining: five,
                    resets_at: Some(NOW + 7200),
                }),
                week: Some(Window {
                    remaining: week,
                    resets_at: Some(NOW + hours * 3600),
                }),
            }),
            pace: Pace { k: 0.15, r: 5. },
            week_cache: None,
        }
    }
    fn decision(inputs: &[Input], pace: f64) -> (Vec<Scored>, Option<Protection>) {
        let mut scores = rank(inputs, NOW);
        let p = protect(&mut scores, Some("a"), pace, |s| {
            let i = inputs.iter().find(|i| i.id == s.id).unwrap();
            Capacity::new(s, i.floor, i.pace.k)
        });
        (scores, p)
    }
    #[test]
    fn rolling_demand_retains_one_week_and_does_not_turn_into_an_active_hour_rate() {
        let mut d = Demand::new(NOW);
        assert_eq!(d.pace(NOW), 0.25);
        for i in 0..WEEK * 3 {
            let at = NOW + i * STEP;
            d.add(at, 0.04);
            d.add(at + 1, 0.06);
            assert!(d.totals.len() <= WEEK as usize + 1);
        }
        let t = NOW + 3 * WEEK * STEP;
        assert!((d.pace(t - STEP) - 1.2).abs() < 1e-7);
        for i in 0..DAY {
            d.add(t + i * STEP, 0.20);
        }
        let end = t + (DAY - 1) * STEP;
        let expected = 0.65 * (6. * 1.2 + 2.4) / 7. + 0.35 * 2.4;
        assert!((d.pace(end) - expected).abs() < 1e-7);
        let encoded = serde_json::to_vec(&d).unwrap();
        let mut restored: Demand = serde_json::from_slice(&encoded).unwrap();
        assert!((restored.pace(end) - expected).abs() < 1e-7);
        assert_eq!(restored.pace(end + 7 * 86400), 0.25);
        restored.add(end + 8 * 86400, 24.);
        assert!((restored.pace(end + 8 * 86400) - (0.65 / 7. + 0.35)).abs() < 1e-7);
    }

    #[test]
    fn dynamic_threshold_uses_only_the_other_accounts_and_respects_both_clamps() {
        let mut inputs = [account("a", 99., 8., 104), account("b", 100., 42., 132)];
        for (rate, gate) in [(3.53, 6.), (1., 15.), (0.25, 60.)] {
            let (s, p) = decision(&inputs, rate);
            let p = p.unwrap();
            assert_eq!(s[p.target].id, "b");
            assert!((p.windows - 23. / 15.).abs() < EPS);
            assert_eq!(p.count, 2);
            assert_eq!(p.threshold, gate);
            assert!(p.worth_moving);
        }
        inputs[1].pace.k = 0.25;
        assert_eq!(decision(&inputs, 0.25).1.unwrap().threshold, 72.);
        inputs[1].floor = 10.;
        assert_eq!(decision(&inputs, 1.).1.unwrap().threshold, 22.5);
    }

    #[test]
    fn scarcity_and_slack_thresholds_are_strict_and_the_head_can_change_with_pace() {
        let a = account("a", 99., 8., 19); // need 4 h, slack 15 h
        let b = account("b", 100., 42., 132);
        let mut inputs = [a, b];
        assert!(decision(&inputs, 1.).1.is_none());
        assert!(decision(&inputs, 2.).1.is_some());
        inputs[0] = account("a", 100., 15., 84);
        assert!(decision(&inputs, 2.).1.is_none()); // exactly two full windows
        inputs[0] = account("a", 99., 8., 104);
        inputs[1]
            .reading
            .as_mut()
            .unwrap()
            .week
            .as_mut()
            .unwrap()
            .resets_at = None;
        inputs[1]
            .reading
            .as_mut()
            .unwrap()
            .week
            .as_mut()
            .unwrap()
            .remaining = 100.;
        let (s, p) = decision(&inputs, 2.);
        assert_eq!(s[0].id, "a"); // don't open a new week to protect the old one
        assert!(!p.unwrap().worth_moving);
        inputs[1].ready = false;
        assert!(decision(&inputs, 2.).1.is_none());
    }

    #[test]
    fn available_points_use_both_floors_and_moving_requires_a_real_advantage() {
        let c = Capacity {
            week: 8.,
            full: 15.,
            available: 8.,
        };
        let mut t = Capacity {
            week: 42.,
            full: 15.,
            available: 11.,
        };
        assert!(c.worth_moving_to(t));
        t.available = 10.99;
        assert!(!c.worth_moving_to(t));
        t.available = 11.;
        t.week = 14.99;
        assert!(!c.worth_moving_to(t));
        let s = rank(&[account("a", 60., 15., 100)], NOW);
        let cap = Capacity::new(&s[0], 5., 0.15).unwrap();
        assert_eq!((cap.full, cap.available, cap.week), (14.25, 8.25, 10.));
        assert!(Capacity::new(&s[0], 15., 0.15).is_none());
    }
}
