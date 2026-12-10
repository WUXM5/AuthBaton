//! The Antigravity relay's decisions, pure. The rules are Claude's: each account's line and one of
//! reset first / switch first / reset only / switch only (v0.15.1), one reset per low episode and a
//! switch ends the episode, a card about to expire is used (v0.22.1). Antigravity's quota comes in
//! model groups (Gemini; Claude and GPT). The relay goes by Gemini alone, the plan's own models
//! (12-08): the other groups are shown and never make an account low, pick a target or move the
//! queue.
use super::store::{Account, Rule};
use super::summary::Summary;
use crate::auto_order::{self, Input, Pace, Rates};
use crate::automation::{Action, decide};
use std::collections::HashMap;

/// The group the relay goes by.
pub const MAIN: &str = "gemini";
/// A card this close to its expiry is used while it can still give something back.
pub const EXPIRY_LEAD: u64 = 30 * 60;
/// Only a reading this recent picks a target.
pub const FRESH: u64 = 15 * 60;

/// Low: a Gemini window that applies is at or below the line.
pub fn low(summary: &Summary, below: u8) -> bool {
    summary
        .group(MAIN)
        .and_then(|g| g.least())
        .is_some_and(|least| least <= f64::from(below))
}

/// Usable: Gemini is there and above the line.
pub fn usable(summary: &Summary, below: u8) -> bool {
    summary
        .group(MAIN)
        .and_then(|g| g.least())
        .is_some_and(|least| least > f64::from(below))
}

/// An account the queue could switch to.
pub struct Candidate<'a> {
    pub id: &'a str,
    pub rule: Rule,
    /// Has a saved sign-in Google still accepts.
    pub ready: bool,
    pub summary: Option<&'a Summary>,
    pub checked_at: Option<u64>,
}

/// What the queue does about the signed-in account.
pub fn act(current: &Account, summary: &Summary, queue: &[Candidate<'_>], now: u64) -> Action {
    if !current.rule.participate || !low(summary, current.rule.below) {
        return Action::None;
    }
    let reset = current
        .latch
        .is_none()
        .then(|| summary.claimable_for(MAIN).map(|card| card.id.clone()))
        .flatten();
    decide(current.rule.order, reset, target(&current.id, queue, now))
}

/// Where the queue leads from the signed-in account.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// The first account in the queue whose Gemini is above its line.
    To(String),
    /// Nowhere: each other account that takes part and has a sign-in has a fresh reading, with
    /// Gemini at or below its line.
    Depleted,
    /// Nowhere, and not known to be for that: no such account, or one without a fresh reading.
    Unknown,
}

pub fn next(current: &str, queue: &[Candidate<'_>], now: u64) -> Next {
    let (mut low_ones, mut unread) = (false, false);
    let others = queue
        .iter()
        .filter(|c| c.id != current && c.rule.participate && c.ready);
    for c in others {
        let fresh = c
            .checked_at
            .is_some_and(|at| now.saturating_sub(at) <= FRESH);
        match c.summary.filter(|_| fresh) {
            Some(s) if usable(s, c.rule.below) => return Next::To(c.id.to_string()),
            Some(s) if low(s, c.rule.below) => low_ones = true,
            _ => unread = true,
        }
    }
    if low_ones && !unread {
        Next::Depleted
    } else {
        Next::Unknown
    }
}

/// The first account in the queue whose Gemini is above its line.
pub fn target(current: &str, queue: &[Candidate<'_>], now: u64) -> Option<String> {
    match next(current, queue, now) {
        Next::To(id) => Some(id),
        _ => None,
    }
}

/// The episode is over once Gemini is above the line again.
pub fn recovered(summary: &Summary, below: u8) -> bool {
    !low(summary, below)
}

/// A card on this account to use now because it expires within `EXPIRY_LEAD`.
pub fn expiring(account: &Account, summary: &Summary, now: u64) -> Option<String> {
    if !account.rule.participate || !account.rule.order.resets() {
        return None;
    }
    summary
        .resets
        .iter()
        .filter(|card| {
            card.claimable
                && card.count > 0
                && card
                    .expires_at
                    .is_some_and(|at| at > now && at - now <= EXPIRY_LEAD)
        })
        .find(|card| {
            summary
                .groups
                .iter()
                .any(|g| summary.reset_helps(card, &g.key))
        })
        .map(|card| card.id.clone())
}

/// The queue: the person's order, or, with the automatic order on and no hold, by slack the way
/// Claude's is (`crate::auto_order`), from each account's Gemini readings.
pub fn queue(
    accounts: &[Account],
    readings: &HashMap<String, auto_order::Reading>,
    ready: impl Fn(&str) -> bool,
    rates: &HashMap<String, Rates>,
    automatic: bool,
    now: u64,
) -> Vec<String> {
    let joined: Vec<&Account> = accounts.iter().filter(|a| a.rule.participate).collect();
    if !automatic {
        return joined.iter().map(|a| a.id.clone()).collect();
    }
    let ids: Vec<String> = joined.iter().map(|a| a.id.clone()).collect();
    let paces = auto_order::paces(rates, &ids, now / 86400);
    let inputs: Vec<Input> = joined
        .iter()
        .map(|a| Input {
            id: a.id.clone(),
            floor: f64::from(a.rule.below),
            ready: ready(&a.id),
            reading: readings.get(&a.id).copied(),
            pace: paces.get(&a.id).copied().unwrap_or(Pace { k: 0.3, r: 4.0 }),
            week_cache: None,
        })
        .collect();
    auto_order::rank(&inputs, now)
        .into_iter()
        .map(|s| s.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity::store::{Latch, Warmup};
    use crate::antigravity::summary::{self, Banked, Group, Span, Window};
    use crate::automation::Order;

    fn group(key: &str, five: Option<f64>, week: f64) -> Group {
        let mut windows = vec![Window {
            id: format!("{key}-weekly"),
            span: Span::Week,
            remaining: week,
            resets_at: Some(9_999_999),
            disabled: false,
        }];
        if let Some(five) = five {
            windows.push(Window {
                id: format!("{key}-5h"),
                span: Span::Five,
                remaining: five,
                resets_at: Some(9_000_000),
                disabled: false,
            });
        }
        Group {
            key: key.into(),
            name: key.into(),
            models: vec![],
            windows,
        }
    }
    fn summary(groups: Vec<Group>) -> Summary {
        Summary {
            groups,
            resets: vec![],
        }
    }
    fn account(id: &str, order: Order, below: u8) -> Account {
        Account {
            id: id.into(),
            email: format!("{id}@example.com"),
            name: None,
            added_at: 0,
            rule: Rule {
                participate: true,
                order,
                below,
            },
            warmup: Warmup::default(),
            needs_login: false,
            latch: None,
            cloud: None,
            external: None,
        }
    }
    fn card(id: &str, buckets: &[&str], expires_at: Option<u64>) -> Banked {
        Banked {
            id: id.into(),
            label: "Weekly reset".into(),
            count: 1,
            expires_at,
            claimable: true,
            ineligible: None,
            buckets: buckets.iter().map(|b| b.to_string()).collect(),
        }
    }

    #[test]
    fn only_gemini_makes_an_account_low() {
        // Claude and GPT spent: the account is neither low nor unusable for it.
        let s = summary(vec![
            group("gemini", Some(80.0), 60.0),
            group("3p", None, 0.0),
        ]);
        assert!(!low(&s, 2));
        assert!(usable(&s, 2));
        let spent = summary(vec![
            group("gemini", Some(80.0), 2.0),
            group("3p", Some(90.0), 90.0),
        ]);
        assert!(low(&spent, 2));
        assert!(!usable(&spent, 2));
        // A plan without Gemini is never low and never a target.
        let other = summary(vec![group("3p", Some(90.0), 90.0)]);
        assert!(!low(&other, 2));
        assert!(!usable(&other, 2));
    }

    #[test]
    fn the_order_picks_reset_or_switch_and_a_latch_stops_a_second_reset() {
        let mut current = account("a", Order::ResetFirst, 5);
        let mut s = summary(vec![group("gemini", Some(3.0), 50.0)]);
        s.resets.push(card("card", &[], None));
        let other = summary(vec![group("gemini", Some(90.0), 80.0)]);
        let queue = [Candidate {
            id: "b",
            rule: account("b", Order::ResetFirst, 5).rule,
            ready: true,
            summary: Some(&other),
            checked_at: Some(990),
        }];
        assert_eq!(
            act(&current, &s, &queue, 1000),
            Action::Reset("card".into())
        );
        current.rule.order = Order::SwitchFirst;
        assert_eq!(act(&current, &s, &queue, 1000), Action::Switch("b".into()));
        current.rule.order = Order::ResetFirst;
        current.latch = Some(Latch::Reset);
        assert_eq!(act(&current, &s, &queue, 1000), Action::Switch("b".into()));
        current.rule.order = Order::ResetOnly;
        assert_eq!(act(&current, &s, &queue, 1000), Action::None);
        current.rule.participate = false;
        current.rule.order = Order::SwitchOnly;
        assert_eq!(act(&current, &s, &queue, 1000), Action::None);
    }

    #[test]
    fn the_card_for_a_low_gemini_is_one_that_covers_gemini() {
        let current = account("a", Order::ResetFirst, 5);
        let mut s = summary(vec![
            group("gemini", Some(3.0), 50.0),
            group("3p", Some(10.0), 10.0),
        ]);
        // Expires first, but only fills Claude and GPT.
        s.resets.push(card("third", &["3p-weekly"], Some(2000)));
        assert_eq!(act(&current, &s, &[], 1000), Action::None);
        s.resets.push(card("all", &[], Some(9000)));
        assert_eq!(act(&current, &s, &[], 1000), Action::Reset("all".into()));
    }

    #[test]
    fn a_target_needs_gemini_above_its_line_and_a_fresh_reading() {
        let low_gemini = summary(vec![
            group("gemini", Some(90.0), 4.0),
            group("3p", Some(90.0), 90.0),
        ]);
        // Claude and GPT spent does not keep an account from taking over.
        let good = summary(vec![
            group("gemini", Some(90.0), 90.0),
            group("3p", None, 0.0),
        ]);
        let rule = account("x", Order::SwitchOnly, 5).rule;
        let queue = [
            Candidate {
                id: "b",
                rule,
                ready: true,
                summary: Some(&low_gemini),
                checked_at: Some(1000),
            },
            Candidate {
                id: "c",
                rule,
                ready: false,
                summary: Some(&good),
                checked_at: Some(1000),
            },
            Candidate {
                id: "d",
                rule,
                ready: true,
                summary: Some(&good),
                checked_at: Some(1000 - FRESH - 1),
            },
            Candidate {
                id: "e",
                rule,
                ready: true,
                summary: Some(&good),
                checked_at: Some(1000),
            },
        ];
        assert_eq!(target("a", &queue, 1000).as_deref(), Some("e"));
        assert_eq!(target("e", &queue, 1000), None);
    }

    #[test]
    fn the_queue_is_depleted_only_when_every_other_account_is_read_and_at_its_line() {
        let spent = summary(vec![group("gemini", Some(90.0), 4.0)]);
        let good = summary(vec![group("gemini", Some(90.0), 90.0)]);
        let rule = account("x", Order::SwitchOnly, 5).rule;
        let outside = Rule {
            participate: false,
            ..rule
        };
        let high_line = Rule { below: 95, ..rule };
        let candidate = |id, rule, ready, summary, checked_at| Candidate {
            id,
            rule,
            ready,
            summary,
            checked_at,
        };
        let low = |id| candidate(id, rule, true, Some(&spent), Some(1000));
        // The line is the account's own; one that needs signing in or stays out is not asked.
        let queue = [
            low("b"),
            candidate("c", high_line, true, Some(&good), Some(1000)),
            candidate("d", rule, false, Some(&good), Some(1000)),
            candidate("e", outside, true, Some(&good), Some(1000)),
        ];
        assert_eq!(next("a", &queue, 1000), Next::Depleted);
        assert_eq!(target("a", &queue, 1000), None);
        // A reading too old, none yet, or a plan without Gemini: it may be above its line.
        let other = summary(vec![group("3p", Some(90.0), 90.0)]);
        for unread in [
            candidate("f", rule, true, Some(&spent), Some(1000 - FRESH - 1)),
            candidate("f", rule, true, None, None),
            candidate("f", rule, true, Some(&other), Some(1000)),
        ] {
            assert_eq!(next("a", &[low("b"), unread], 1000), Next::Unknown);
        }
        // Nobody else to ask.
        assert_eq!(next("b", &[low("b")], 1000), Next::Unknown);
        let above = candidate("g", rule, true, Some(&good), Some(1000));
        assert_eq!(next("a", &[low("b"), above], 1000), Next::To("g".into()));
    }

    #[test]
    fn a_card_that_expires_soon_is_used_when_it_gives_something_back() {
        let a = account("a", Order::ResetFirst, 5);
        let mut s = summary(vec![group("gemini", Some(100.0), 70.0)]);
        s.resets.push(card("late", &[], Some(10_000)));
        s.resets
            .push(card("soon", &["gemini-weekly"], Some(1000 + EXPIRY_LEAD)));
        assert_eq!(expiring(&a, &s, 1000).as_deref(), Some("soon"));
        let full = summary(vec![group("gemini", Some(100.0), 100.0)]);
        let mut full = full;
        full.resets = s.resets.clone();
        assert_eq!(expiring(&a, &full, 1000), None);
        let switch_only = account("a", Order::SwitchOnly, 5);
        assert_eq!(expiring(&switch_only, &s, 1000), None);
    }

    #[test]
    fn the_episode_ends_when_gemini_is_above_the_line() {
        assert!(!recovered(
            &summary(vec![group("gemini", Some(1.0), 50.0)]),
            2
        ));
        assert!(recovered(
            &summary(vec![
                group("gemini", Some(10.0), 50.0),
                group("3p", None, 0.0)
            ]),
            2
        ));
        let _ = summary::parse;
    }

    #[test]
    fn the_queue_keeps_the_persons_order_unless_automatic() {
        let mut a = account("a", Order::ResetFirst, 2);
        let b = account("b", Order::ResetFirst, 2);
        let c = account("c", Order::ResetFirst, 2);
        a.rule.participate = false;
        let accounts = vec![a, b, c];
        let q = queue(
            &accounts,
            &HashMap::new(),
            |_| true,
            &HashMap::new(),
            false,
            0,
        );
        assert_eq!(q, ["b", "c"]);
        let q = queue(
            &accounts,
            &HashMap::new(),
            |_| true,
            &HashMap::new(),
            true,
            0,
        );
        assert_eq!(q.len(), 2);
    }
}
