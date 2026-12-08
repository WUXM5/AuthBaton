//! The Antigravity relay's decisions, pure. The rules are Claude's: each account's line and one of
//! reset first / switch first / reset only / switch only (v0.15.1), one reset per low episode and a
//! switch ends the episode, a card about to expire is used (v0.22.1). Antigravity's quota comes in
//! model groups (Gemini; Claude and GPT), so a group counts the way Fable does (v0.26, v0.41.4):
//! only while it is being used, which here means the account's readings of that group went down
//! within `LATELY`. A group nobody uses never moves the queue.
use super::store::{Account, Latch, Rule};
use super::summary::Summary;
use crate::auto_order::{self, Input, Pace, Rates};
use crate::automation::{Action, decide};
use std::collections::{BTreeMap, HashMap};

/// A group is in use when it went down this recently.
pub const LATELY: u64 = 2 * 3600;
/// A card this close to its expiry is used while it can still give something back.
pub const EXPIRY_LEAD: u64 = 30 * 60;
/// Only a reading this recent picks a target.
pub const FRESH: u64 = 15 * 60;

/// The groups an account used within `LATELY`.
pub fn in_use(used: &BTreeMap<String, u64>, now: u64) -> Vec<String> {
    used.iter()
        .filter(|(_, at)| now.saturating_sub(**at) <= LATELY)
        .map(|(group, _)| group.clone())
        .collect()
}

/// Groups whose windows went down from `before` to `after` (a reset in between does not count).
pub fn went_down(before: &Summary, after: &Summary, before_at: u64) -> Vec<String> {
    after
        .groups
        .iter()
        .filter(|g| {
            before.group(&g.key).is_some_and(|old| {
                g.windows.iter().any(|w| {
                    old.windows.iter().any(|o| {
                        o.id == w.id
                            && o.resets_at.is_none_or(|t| t > before_at)
                            && w.remaining + 0.001 < o.remaining
                    })
                })
            })
        })
        .map(|g| g.key.clone())
        .collect()
}

/// Low: a window that applies, of a group in `groups`, is at or below the line.
pub fn low(summary: &Summary, groups: &[String], below: u8) -> bool {
    groups.iter().any(|key| {
        summary
            .group(key)
            .and_then(|g| g.least())
            .is_some_and(|least| least <= f64::from(below))
    })
}

/// Usable for `groups`: every one of them is there and above the line.
pub fn usable(summary: &Summary, groups: &[String], below: u8) -> bool {
    !groups.is_empty()
        && groups.iter().all(|key| {
            summary
                .group(key)
                .and_then(|g| g.least())
                .is_some_and(|least| least > f64::from(below))
        })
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

/// What the queue does about the signed-in account, whose `groups` are in use.
pub fn act(
    current: &Account,
    summary: &Summary,
    groups: &[String],
    queue: &[Candidate<'_>],
    now: u64,
) -> Action {
    if !current.rule.participate || !low(summary, groups, current.rule.below) {
        return Action::None;
    }
    let reset = current
        .latch
        .is_none()
        .then(|| {
            summary
                .claimable()
                .filter(|card| groups.iter().any(|g| summary.reset_helps(card, g)))
                .map(|card| card.id.clone())
        })
        .flatten();
    decide(
        current.rule.order,
        reset,
        target(&current.id, groups, queue, now),
    )
}

/// The first account in the queue that can take over every group in use.
pub fn target(
    current: &str,
    groups: &[String],
    queue: &[Candidate<'_>],
    now: u64,
) -> Option<String> {
    queue
        .iter()
        .find(|c| {
            c.id != current
                && c.rule.participate
                && c.ready
                && c.checked_at
                    .is_some_and(|at| now.saturating_sub(at) <= FRESH)
                && c.summary.is_some_and(|s| usable(s, groups, c.rule.below))
        })
        .map(|c| c.id.to_string())
}

/// The episode is over once nothing that applies is at or below the line any more.
pub fn recovered(summary: &Summary, below: u8) -> bool {
    let all: Vec<String> = summary.groups.iter().map(|g| g.key.clone()).collect();
    !low(summary, &all, below)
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
/// Claude's is (`crate::auto_order`), from the group each account uses most recently.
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

/// After a switch away the old account keeps `Switched`; after a reset, `Reset`.
pub fn latch_after(action: &Action) -> Option<Latch> {
    match action {
        Action::Reset(_) => Some(Latch::Reset),
        Action::Switch(_) => Some(Latch::Switched),
        Action::None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity::store::Warmup;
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
    fn only_groups_in_use_make_an_account_low() {
        let s = summary(vec![
            group("gemini", Some(80.0), 60.0),
            group("3p", None, 0.0),
        ]);
        let gemini = vec!["gemini".to_string()];
        let both = vec!["gemini".to_string(), "3p".to_string()];
        assert!(!low(&s, &gemini, 2));
        assert!(low(&s, &both, 2));
        assert!(!low(&s, &[], 2));
        let mut used = BTreeMap::new();
        used.insert("gemini".to_string(), 10_000);
        used.insert("3p".to_string(), 10_000 - LATELY - 1);
        assert_eq!(in_use(&used, 10_000), gemini);
    }

    #[test]
    fn a_group_going_down_is_use_and_a_reset_between_is_not() {
        let before = summary(vec![group("gemini", Some(80.0), 60.0)]);
        let after = summary(vec![group("gemini", Some(79.0), 60.0)]);
        assert_eq!(went_down(&before, &after, 100), ["gemini"]);
        assert!(went_down(&after, &before, 100).is_empty());
        // The old reading's window had already reset when read: nothing to compare.
        assert!(went_down(&before, &after, 9_000_001).is_empty());
    }

    #[test]
    fn the_order_picks_reset_or_switch_and_a_latch_stops_a_second_reset() {
        let mut current = account("a", Order::ResetFirst, 5);
        let mut s = summary(vec![group("gemini", Some(3.0), 50.0)]);
        s.resets.push(card("card", &[], None));
        let other = summary(vec![group("gemini", Some(90.0), 80.0)]);
        let groups = vec!["gemini".to_string()];
        let queue = [Candidate {
            id: "b",
            rule: account("b", Order::ResetFirst, 5).rule,
            ready: true,
            summary: Some(&other),
            checked_at: Some(990),
        }];
        assert_eq!(
            act(&current, &s, &groups, &queue, 1000),
            Action::Reset("card".into())
        );
        current.rule.order = Order::SwitchFirst;
        assert_eq!(
            act(&current, &s, &groups, &queue, 1000),
            Action::Switch("b".into())
        );
        current.rule.order = Order::ResetFirst;
        current.latch = Some(Latch::Reset);
        assert_eq!(
            act(&current, &s, &groups, &queue, 1000),
            Action::Switch("b".into())
        );
        current.rule.order = Order::ResetOnly;
        assert_eq!(act(&current, &s, &groups, &queue, 1000), Action::None);
        current.rule.participate = false;
        current.rule.order = Order::SwitchOnly;
        assert_eq!(act(&current, &s, &groups, &queue, 1000), Action::None);
    }

    #[test]
    fn a_target_must_cover_every_group_in_use_with_a_fresh_reading() {
        let groups = vec!["gemini".to_string(), "3p".to_string()];
        let gemini_only = summary(vec![group("gemini", Some(90.0), 90.0)]);
        let both = summary(vec![
            group("gemini", Some(90.0), 90.0),
            group("3p", Some(50.0), 40.0),
        ]);
        let rule = account("x", Order::SwitchOnly, 5).rule;
        let queue = [
            Candidate {
                id: "b",
                rule,
                ready: true,
                summary: Some(&gemini_only),
                checked_at: Some(1000),
            },
            Candidate {
                id: "c",
                rule,
                ready: false,
                summary: Some(&both),
                checked_at: Some(1000),
            },
            Candidate {
                id: "d",
                rule,
                ready: true,
                summary: Some(&both),
                checked_at: Some(1000 - FRESH - 1),
            },
            Candidate {
                id: "e",
                rule,
                ready: true,
                summary: Some(&both),
                checked_at: Some(1000),
            },
        ];
        assert_eq!(target("a", &groups, &queue, 1000).as_deref(), Some("e"));
        assert_eq!(target("e", &groups, &queue, 1000), None);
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
    fn the_episode_ends_when_everything_is_above_the_line() {
        assert!(!recovered(
            &summary(vec![group("gemini", Some(1.0), 50.0)]),
            2
        ));
        assert!(recovered(
            &summary(vec![group("gemini", Some(10.0), 50.0)]),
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
