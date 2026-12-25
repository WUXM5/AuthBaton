//! When a reset card that is about to lapse is worth using up quota for, and when to spend it
//! (12-25). Using a card refills the week, so what the account still has then is wiped out: the
//! card is as much a deadline for that quota as the week's own reset. A Claude card leaves the
//! week's reset where it was; a Codex card starts a new week, putting the next reset seven days
//! off. Amounts are week percent. No credentials.
use crate::auto_order::Input;

const WEEK: u64 = 7 * 24 * 3600;
/// A card is spent this long before it lapses, whatever is left of the quota.
pub const LEAD: u64 = 30 * 60;
/// What a card must add, beyond the quota it wipes out, to change the queue for it or to put off
/// a Codex week's reset.
const WORTH: f64 = 5.0;

/// The card the rules would spend next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub lapses_at: u64,
    /// Which windows it refills.
    pub five: bool,
    pub week: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spend {
    /// Nothing calls for it before the account's line does.
    Wait,
    /// It lapses within `LEAD`.
    Lapsing,
    /// The account is at its line and a card that lapses soon does no better by waiting.
    Early,
    /// It lapses within `LEAD`, but using it costs more than it gives back.
    Lose,
}

fn hours(from: u64, to: u64) -> f64 {
    to.saturating_sub(from) as f64 / 3600.0
}
/// The account's week as it stands now: what is left above its line, and its reset.
struct Week {
    left: f64,
    reset: u64,
}
fn week(input: &Input, codex: bool, now: u64) -> Option<Week> {
    let remaining = input.reading?.week?.at(now).remaining;
    let reset = input
        .week_reset(now)
        // A Codex week starts with its first use.
        .or((codex && remaining >= 99.5).then_some(now + WEEK))?;
    Some(Week {
        left: (remaining - input.floor).max(0.0),
        reset,
    })
}
/// Week percent a card spent `at` adds over leaving it, with `left` wiped out. On Claude, what can
/// still be used before the week resets anyway; on Codex, the share of the week it brings forward.
fn gain(input: &Input, codex: bool, reset: u64, at: u64, left: f64) -> f64 {
    let all = 100.0 - input.floor;
    if codex {
        all * hours(at, reset) / hours(0, WEEK) - left
    } else {
        all.min(input.pace.hourly(input.floor) * hours(at, reset)) - left
    }
}
/// The five-hour window is at the account's line and refills only once the card has lapsed.
fn five_is_out(input: &Input, card: Card, now: u64) -> bool {
    input
        .reading
        .and_then(|r| r.five)
        .map(|w| w.at(now))
        .is_some_and(|w| {
            w.remaining <= input.floor && w.resets_at.is_some_and(|t| t >= card.lapses_at)
        })
}

/// When the card ends the account's week for the queue: the moment it would be spent, while that
/// comes before the week's reset and the card then adds enough.
pub fn deadline(input: &Input, codex: bool, card: Card, now: u64) -> Option<u64> {
    let end = card.lapses_at.saturating_sub(LEAD);
    let Week { left, reset } = week(input, codex, now)?;
    if !card.week || end <= now || reset <= end || left <= 0.0 || five_is_out(input, card, now) {
        return None;
    }
    let after = (left - input.pace.hourly(input.floor) * hours(now, end)).max(0.0);
    (gain(input, codex, reset, end, after) > WORTH).then_some(end)
}

/// Whether to spend the card now, before the account's line calls for one.
pub fn spend(input: &Input, codex: bool, card: Card, now: u64) -> Spend {
    let week = week(input, codex, now);
    // A Codex card puts off a week that is about to reset, and wipes out what is left of it.
    let loses = codex
        && week
            .as_ref()
            .is_some_and(|w| gain(input, true, w.reset, now, w.left) <= WORTH);
    if card.lapses_at <= now + LEAD {
        return if loses { Spend::Lose } else { Spend::Lapsing };
    }
    let week_is_out = card.week
        && week.is_some_and(|w| {
            w.left <= 0.0
                && (w.reset >= card.lapses_at
                    // The week resets once more before the card lapses, but too late to use up
                    // more of it than the card gives back now. With a whole week to go after that
                    // reset the card can wait.
                    || card.lapses_at <= w.reset + WEEK
                        && gain(input, codex, w.reset, now, 0.0)
                            >= (100.0 - input.floor).min(
                                input.pace.hourly(input.floor) * hours(w.reset, card.lapses_at),
                            ))
        });
    if !loses && (week_is_out || card.five && five_is_out(input, card, now)) {
        Spend::Early
    } else {
        Spend::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auto_order::{Pace, Reading, Window};
    const NOW: u64 = 1_000_000;
    const H: u64 = 3600;
    /// A full five-hour window uses 15% of the week: 2% an hour over days.
    fn input(week: (f64, u64), five: (f64, u64)) -> Input {
        let window = |(remaining, hours): (f64, u64)| {
            Some(Window {
                remaining,
                resets_at: (hours > 0).then_some(NOW + hours * H),
            })
        };
        Input {
            id: "a".into(),
            floor: 0.0,
            ready: true,
            reading: Some(Reading {
                checked_at: NOW,
                five: window(five),
                week: window(week),
            }),
            pace: Pace { k: 0.15, r: 7.5 },
            week_cache: None,
        }
    }
    fn card(hours: u64) -> Card {
        Card {
            lapses_at: NOW + hours * H,
            five: true,
            week: true,
        }
    }
    const FULL: (f64, u64) = (100.0, 0);

    #[test]
    fn a_card_is_the_weeks_deadline_while_it_comes_first_and_adds_enough() {
        let end = |hours: u64| Some(NOW + hours * H - LEAD);
        // Claude: 60% left with five days to go, the card lapses tomorrow.
        assert_eq!(
            deadline(&input((60.0, 120), FULL), false, card(24), NOW),
            end(24)
        );
        // The week resets before the card lapses: the week's own reset is the deadline.
        assert_eq!(
            deadline(&input((60.0, 20), FULL), false, card(24), NOW),
            None
        );
        // Ten hours between the two use up 20%, less than the 60 - 48 = 12% wiped out leaves: 8%
        // is still worth it; four hours, 8% against 12%, are not.
        assert_eq!(
            deadline(&input((60.0, 34), FULL), false, card(24), NOW),
            end(24)
        );
        assert_eq!(
            deadline(&input((60.0, 28), FULL), false, card(24), NOW),
            None
        );
        // Codex: a week that resets a day after the card gives back 14%; with 60% left, 12% of it
        // still there, that is not worth a reset put off by six days. Three days are.
        assert_eq!(
            deadline(&input((60.0, 48), FULL), true, card(24), NOW),
            None
        );
        assert_eq!(
            deadline(&input((60.0, 96), FULL), true, card(24), NOW),
            end(24)
        );
        // A Codex week not started yet starts now; a Claude one without a time is unknown.
        assert_eq!(deadline(&input(FULL, FULL), true, card(60), NOW), end(60));
        assert_eq!(deadline(&input(FULL, FULL), false, card(60), NOW), None);
        // Nothing left to use up, a card spent any moment, and one that only refills five hours.
        assert_eq!(
            deadline(&input((0.0, 120), FULL), false, card(24), NOW),
            None
        );
        let mut soon = card(24);
        soon.lapses_at = NOW + LEAD;
        assert_eq!(deadline(&input((60.0, 120), FULL), false, soon, NOW), None);
        let session = Card {
            week: false,
            ..card(24)
        };
        assert_eq!(
            deadline(&input((60.0, 120), FULL), false, session, NOW),
            None
        );
    }

    #[test]
    fn a_card_that_lapses_soon_is_spent_once_the_account_has_nothing_more_to_use_before_it() {
        let claude = |week, five, card| spend(&input(week, five), false, card, NOW);
        assert_eq!(claude((40.0, 120), FULL, card(24)), Spend::Wait);
        assert_eq!(claude((0.0, 120), FULL, card(24)), Spend::Early);
        // The week resets first and leaves 40 hours to use it again: 80% against 20 hours now.
        assert_eq!(claude((0.0, 20), FULL, card(60)), Spend::Wait);
        // Ten hours, 20%, against 60 hours now.
        assert_eq!(claude((0.0, 60), FULL, card(70)), Spend::Early);
        // A whole week still comes before the card lapses.
        assert_eq!(claude((0.0, 100), FULL, card(24 * 30)), Spend::Wait);
        // The five hours are out until after the card; one that refills only the week waits.
        assert_eq!(claude((40.0, 120), (0.0, 4), card(3)), Spend::Early);
        assert_eq!(claude((40.0, 120), (0.0, 2), card(3)), Spend::Wait);
        let weekly = Card {
            five: false,
            ..card(3)
        };
        assert_eq!(claude((40.0, 120), (0.0, 4), weekly), Spend::Wait);
        // Within the last half hour it goes whatever is left.
        assert_eq!(claude((90.0, 120), FULL, card(0)), Spend::Lapsing);
    }

    #[test]
    fn a_codex_card_is_not_spent_at_a_loss() {
        let codex = |week, five, hours| spend(&input(week, five), true, card(hours), NOW);
        // 50% left: half a week must still be ahead, and 5% more (92.4 hours).
        assert_eq!(codex((50.0, 92), FULL, 0), Spend::Lose);
        assert_eq!(codex((50.0, 93), FULL, 0), Spend::Lapsing);
        // Used up: 8.4 hours.
        assert_eq!(codex((0.0, 8), FULL, 6), Spend::Wait);
        assert_eq!(codex((0.0, 9), FULL, 6), Spend::Early);
        // Out of five hours alone does not justify wiping out most of a week.
        assert_eq!(codex((80.0, 72), (0.0, 4), 3), Spend::Wait);
        // Without a week to go by it is spent as before.
        let mut unknown = input((50.0, 92), FULL);
        unknown.reading.as_mut().unwrap().week = None;
        assert_eq!(spend(&unknown, true, card(0), NOW), Spend::Lapsing);
    }
}
