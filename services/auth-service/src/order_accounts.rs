//! The relay queue in auto order (12-01): ranking each tool's accounts by their weeks, the person's
//! 10-hour hold, switching back before the signed-in account is at its line, keeping a card whose
//! window resets soon anyway, and what the queue shows. The arithmetic is in `crate::auto_order`.
use super::*;
use crate::auto_order::{self, Input, Pace, Scored, Window};
use crate::automation::{Config, Order, Reason, Record, Reserve, Rule};
use crate::card_timing;
use crate::claude_capacity::{self, Capacity, Demand, Protection};

struct Plan {
    ranked: Vec<Scored>,
    protection: Option<Protection>,
}

/// A switch back the queue has in view.
pub(super) struct Back {
    pub target: String,
    pub target_label: String,
    /// What it waits for and when that is expected; none when it goes now.
    pub waiting: Option<&'static str>,
    pub at: Option<u64>,
    pub reason: String,
    pub record: String,
    /// The target shares the signed-in account's organization: the prompt cache carries over.
    pub same_org: bool,
    /// The account this leaves as a backup, for a switch that protects one.
    pub reserve: Option<Reserve>,
}

fn organization(account: &Account) -> Option<&str> {
    let owner = account.metadata.as_ref()?.owner.as_str();
    owner.splitn(3, ':').nth(2).filter(|org| !org.is_empty())
}

/// The ids of `a` that `b` has too, in `a`'s order.
fn common(a: &[String], b: &[String]) -> Vec<String> {
    a.iter().filter(|id| b.contains(id)).cloned().collect()
}

impl Accounts {
    /// One tool's participating rules in `config`, in the person's order.
    fn tool_rules<'a>(&self, config: &'a Config, provider: &str) -> Vec<&'a Rule> {
        config
            .accounts
            .iter()
            .filter(|r| {
                r.participate
                    && self
                        .db
                        .accounts
                        .iter()
                        .any(|a| a.id == r.id && a.provider == provider)
            })
            .collect()
    }
    pub(super) fn holding(&self, provider: &str) -> bool {
        self.db
            .automation
            .hold_until
            .get(provider)
            .is_some_and(|t| t > now())
    }
    /// The queue follows the week resets: on for the tool and not held to the person's order. Off or
    /// held, the relay goes by the person's order and never switches back; only off keeps no card.
    pub(super) fn order_active(&self, provider: &str) -> bool {
        self.db.automation.auto_order.on(provider) && !self.holding(provider)
    }
    /// How fast each of one tool's accounts burns its week.
    pub(super) fn order_paces(&self, provider: &str, time: u64) -> HashMap<String, Pace> {
        let ids: Vec<String> = self
            .db
            .accounts
            .iter()
            .filter(|a| a.provider == provider)
            .map(|a| a.id.clone())
            .collect();
        auto_order::paces(&self.db.automation.rates, &ids, time / 86400)
    }
    pub(super) fn order_input(&self, rule: &Rule, pace: Pace, ready: bool, time: u64) -> Input {
        Input {
            id: rule.id.clone(),
            floor: f64::from(rule.below),
            ready,
            reading: self.quota.order_reading(&rule.id, time),
            pace,
            week_cache: self
                .db
                .automation
                .rates
                .get(&rule.id)
                .and_then(|r| r.week_reset),
        }
    }
    /// Start with weekly slack. A standby only adds capacity on a route that can actually use it.
    fn order_plan(&self, provider: &str, fable: bool, allowed: &dyn Fn(&Account) -> bool) -> Plan {
        let time = now();
        let paces = self.order_paces(provider, time);
        // Accounts whose card ends the week for the queue: when it lapses, and the week's own reset.
        let mut cards = HashMap::new();
        let inputs: Vec<Input> = self
            .tool_rules(&self.db.automation.config, provider)
            .into_iter()
            .filter_map(|rule| {
                let account = self.db.accounts.iter().find(|a| a.id == rule.id)?;
                let ready = self.strategy_account_ready(account) && allowed(account);
                let mut input = self.order_input(rule, paces[&rule.id], ready, time);
                if self.db.automation.config.enabled.on(provider)
                    && rule.order.resets()
                    && let Some(card) = self.quota.next_card(&rule.id, time)
                    && let Some(end) =
                        card_timing::deadline(&input, provider == "codex", card, time)
                {
                    cards.insert(rule.id.clone(), (card.lapses_at, input.week_reset(time)));
                    let week = input.reading.as_mut()?.week.as_mut()?;
                    *week = Window {
                        resets_at: Some(end),
                        ..week.at(time)
                    };
                }
                Some(input)
            })
            .collect();
        let mut ranked = auto_order::rank(&inputs, time);
        for score in &mut ranked {
            if let Some((lapses_at, reset)) = cards.get(&score.id) {
                score.card_lapses_at = Some(*lapses_at);
                score.week_resets_at = *reset;
            }
        }
        let protection = if provider == "claude"
            && ranked.len() > 1
            && self.db.automation.config.enabled.claude
            && self.order_active(provider)
        {
            let current = self.signed_in(provider).map(|a| a.id.as_str());
            let pace = self
                .db
                .automation
                .claude_demand
                .as_ref()
                .map_or(0.25, |d| d.pace(time));
            // Counted from the readings the queue is ranked by, where a window past its reset is
            // full again. Leaving such an account out until its next query made the pool look
            // short just as it refilled. Only a move waits for a fresh reading.
            claude_capacity::protect(&mut ranked, current, pace, |score| {
                let input = inputs.iter().find(|i| i.id == score.id)?;
                if fable
                    && self
                        .quota
                        .order_fable(&score.id, time)
                        .is_some_and(|left| left <= input.floor)
                {
                    return None;
                }
                Capacity::new(score, input.floor, input.pace.k)
            })
        } else {
            None
        };
        Plan { ranked, protection }
    }
    /// One tool's participating accounts in the order the relay goes through them now.
    pub(super) fn relay_order(&self, provider: &str) -> Vec<String> {
        let fable = provider == "claude" && self.claude_mod.fable_in_use(now());
        self.relay_order_for(provider, fable, &|_| true)
    }

    pub(super) fn relay_order_for(
        &self,
        provider: &str,
        fable: bool,
        allowed: &dyn Fn(&Account) -> bool,
    ) -> Vec<String> {
        if self.order_active(provider) {
            self.order_plan(provider, fable, allowed)
                .ranked
                .into_iter()
                .map(|s| s.id)
                .collect()
        } else {
            self.tool_rules(&self.db.automation.config, provider)
                .into_iter()
                .map(|r| r.id.clone())
                .collect()
        }
    }
    /// A manual Code login can leave for the relay. Merely removing the current
    /// account (or importing an existing login) must never opt it into switching.
    pub(super) fn manual_code(&self, current: &Account) -> bool {
        current.provider == "claude"
            && current.native
            && self.db.automation.config.enabled.claude
            && self.db.automation.manual_code.as_deref() == Some(&current.id)
            && !self.rule(&current.id).is_some_and(|r| r.participate)
    }

    pub(super) fn manual_code_desktop(&self, current: &Account) -> Option<DesktopIdentity> {
        if self.manual_code(current) {
            self.claude_desktop.desktop_identity()
        } else {
            None
        }
    }

    /// When the Code tab follows the CLI, both must be able to take the same target.
    pub(super) fn code_target_filter(
        &self,
        current: &Account,
        desktop: Option<&DesktopIdentity>,
    ) -> impl Fn(&Account) -> bool + use<> {
        let same_team = self.manual_code(current)
            && self.claude_desktop.code_relay_enabled()
            && self.claude_desktop.running() != Some(false);
        let team = if same_team {
            desktop
                .and_then(|d| d.org_uuid.clone())
                .filter(|org| Some(org.as_str()) == organization(current))
        } else {
            None
        };
        move |target| {
            !same_team
                || team
                    .as_deref()
                    .is_some_and(|org| organization(target) == Some(org))
        }
    }

    /// Same-Team candidates only. A manual source never appears in this list.
    pub(super) fn relay_fallback_order(&self, current: &Account) -> Vec<String> {
        self.relay_fallback_order_for(current, self.manual_code_desktop(current).as_ref())
    }

    pub(super) fn relay_fallback_order_for(
        &self,
        current: &Account,
        desktop: Option<&DesktopIdentity>,
    ) -> Vec<String> {
        if !self.db.automation.config.enabled.claude
            || !(self.rule(&current.id).is_some_and(|r| r.participate) || self.manual_code(current))
        {
            return vec![];
        }
        let can_take = self.code_target_filter(current, desktop);
        let org = organization(current);
        self.relay_candidates_for(current, self.fable_in_use(current), move |target| {
            can_take(target)
                && org.is_some()
                && org == organization(target)
                && self.relay_ready(target)
        })
        .filter_map(|(id, above)| (above == Some(true)).then_some(id))
        .collect()
    }
    /// Why the Code tab has no account to move to from `current`, in the words of a request that
    /// is stopped.
    pub(super) fn no_fallback_note(&self, current: &Account) -> String {
        if !self.db.automation.config.enabled.claude {
            return "Claude 自动接力没开，不会换到别的账号。".into();
        }
        if !(self.rule(&current.id).is_some_and(|r| r.participate) || self.manual_code(current)) {
            return "它没参与自动接力，不会换到别的账号。".into();
        }
        let (fable, time) = (self.fable_in_use(current), now());
        let others: Vec<(&Account, bool)> = self
            .tool_rules(&self.db.automation.config, "claude")
            .into_iter()
            .filter(|r| r.id != current.id)
            .filter_map(|r| {
                let a = self.db.accounts.iter().find(|a| a.id == r.id)?;
                let low = self.above_line(&a.id, f64::from(r.below), fable, time) == Some(false);
                (organization(a) == organization(current)).then_some((a, low))
            })
            .collect();
        match others.as_slice() {
            [] => "接力队列里没有同 Team 的其他账号。".into(),
            [(a, true)] => format!("队列里 {} 的额度已见底。", a.label),
            [(a, false)] => format!("队列里的 {} 现在也不能用。", a.label),
            all if all.iter().all(|(_, low)| *low) => {
                format!("队列里另外 {} 个账号额度都已见底。", all.len())
            }
            all => format!("队列里另外 {} 个账号现在也不能用。", all.len()),
        }
    }
    /// A changed order of one tool's participating accounts: the person dragged the queue.
    pub(super) fn order_moved(&self, old: &Config, new: &Config, provider: &str) -> bool {
        let ids = |config: &Config| -> Vec<String> {
            self.tool_rules(config, provider)
                .into_iter()
                .map(|r| r.id.clone())
                .collect()
        };
        let (old, new) = (ids(old), ids(new));
        common(&old, &new) != common(&new, &old)
    }
    /// The person's own order holds for 10 hours after they dragged a tool's queue or switched it.
    pub(super) fn hold(&mut self, provider: &str) {
        if self.db.automation.auto_order.on(provider) {
            *self.db.automation.hold_until.get_mut(provider) = Some(now() + auto_order::HOLD);
            if provider == "claude" {
                self.db.automation.claude_reserve = None;
            }
        }
    }
    /// The Claude account left as a backup, while its week has slack to wait: going back to it
    /// for that week alone would undo the switch that kept it, and the next one would leave it
    /// again (12-22: six switches between two accounts in five hours).
    fn reserved(&self, s: &Scored) -> bool {
        self.is_reserve(&s.id) && s.slack.is_some_and(|slack| slack > auto_order::URGENT)
    }
    fn is_reserve(&self, id: &str) -> bool {
        self.db
            .automation
            .claude_reserve
            .as_ref()
            .is_some_and(|r| r.id == id && r.until > now())
    }
    /// A switch a person asked for holds the tool's queue as it is once it lands (within 10
    /// minutes), unless it only takes the switch back the queue itself has in view.
    pub fn activate_by_person(&mut self, id: &str, confirmed: bool) -> Result<()> {
        let pending = self.person_switch(id)?;
        self.activate(id, confirmed)?;
        self.remember_code_selection(id)?;
        self.await_person_switch(pending);
        Ok(())
    }

    /// Record a selection only once the login has landed, including delayed external leases.
    pub(super) fn remember_code_selection(&mut self, id: &str) -> Result<()> {
        if self.signed_in("claude").is_some_and(|a| a.id == id) {
            let outside = !self.rule(id).is_some_and(|r| r.participate);
            if !outside && self.db.automation.manual_code.is_none() {
                return Ok(());
            }
            self.db.automation.manual_code = outside.then(|| id.into());
            if outside && self.db.automation.config.enabled.claude {
                self.automation.next_check = 0;
                self.automation.retry_after.remove(id);
                self.quota.request(id, now());
            }
            self.sync_claude_desktop_relay(true);
            self.save()?;
        }
        Ok(())
    }
    pub fn relaunch_by_person(&mut self, id: &str) -> Result<()> {
        let pending = self.person_switch(id)?;
        self.relaunch_desktop_and_activate(id)?;
        self.await_person_switch(pending);
        Ok(())
    }
    /// The tool and target of a person's switch to `id` that would hold its queue, if any.
    fn person_switch(&self, id: &str) -> Result<Option<(String, String)>> {
        let account = &self.db.accounts[self.index(id)?];
        let suggested = self
            .switch_back(&account.provider)
            .is_some_and(|b| b.target == id);
        Ok(
            (!account.native && !suggested && self.db.automation.auto_order.on(&account.provider))
                .then(|| (account.provider.clone(), id.to_string())),
        )
    }
    /// The hold waits for the switch: a desktop switch lands after the call returns, or not at all.
    fn await_person_switch(&mut self, pending: Option<(String, String)>) {
        if let Some((provider, target)) = pending {
            self.automation
                .pending_hold
                .insert(provider, (target, now() + 600));
        }
    }
    /// A drag of one tool's queue, even one that lands on the order the person had set before.
    pub fn hold_after_drag(&mut self, provider: &str) -> Result<()> {
        if !matches!(provider, "codex" | "claude") {
            return Err("自动排序只支持 Codex 和 Claude");
        }
        self.hold(provider);
        self.save()
    }
    /// Puts a tool's hold back as it was before a drag that was undone; 0 (or a past time) is none.
    pub fn restore_hold(&mut self, provider: &str, until: u64) -> Result<()> {
        if !matches!(provider, "codex" | "claude") {
            return Err("自动排序只支持 Codex 和 Claude");
        }
        if until > now() + auto_order::HOLD {
            return Err("保持时间无效");
        }
        *self.db.automation.hold_until.get_mut(provider) = (until > now()).then_some(until);
        self.save()
    }
    /// The queue's switch for one tool (on, off), resuming auto order now, or the one-time notice read.
    pub fn auto_order_command(&mut self, provider: &str, action: &str) -> Result<()> {
        if !matches!(provider, "codex" | "claude") {
            return Err("自动排序只支持 Codex 和 Claude");
        }
        let store = &mut self.db.automation;
        match action {
            "on" => store.auto_order.set(provider, true)?,
            "off" => {
                store.auto_order.set(provider, false)?;
                *store.hold_until.get_mut(provider) = None;
                if provider == "claude" {
                    store.order_notice = false;
                }
            }
            "resume" => *store.hold_until.get_mut(provider) = None,
            "dismiss" => {
                if provider == "claude" {
                    store.order_notice = false;
                }
            }
            _ => return Err("不支持的自动排序操作"),
        }
        self.automation.next_check = 0;
        self.save()
    }
    /// Notices each switch, whoever made it (for the shortest stay and records waiting on it), and
    /// every few seconds how each queue's order moved.
    pub(super) fn order_tick(&mut self) {
        let time = now();
        let signed_in = |provider: &str| self.signed_in(provider).map(|a| a.id.clone());
        let current = auto_order::Tools {
            codex: signed_in("codex"),
            claude: signed_in("claude"),
        };
        let mut changed = false;
        if self.db.automation.manual_code.is_some()
            && self.db.automation.manual_code != current.claude
        {
            self.db.automation.manual_code = None;
            changed = true;
        }
        if self
            .db
            .automation
            .claude_reserve
            .as_ref()
            .is_some_and(|r| current.claude.as_ref() == Some(&r.id))
        {
            self.db.automation.claude_reserve = None;
            changed = true;
        }
        if let Some(seen) = &self.automation.seen {
            for provider in ["codex", "claude"] {
                if current.get(provider).is_some() && seen.get(provider) != current.get(provider) {
                    *self.db.automation.last_switch.get_mut(provider) = Some(time);
                    changed = true;
                }
            }
        }
        for provider in ["codex", "claude"] {
            let Some((target, until)) = self.automation.pending_hold.get(provider).cloned() else {
                continue;
            };
            if current.get(provider).as_deref() == Some(target.as_str()) {
                self.automation.pending_hold.remove(provider);
                self.hold(provider);
                changed = true;
            } else if time >= until {
                self.automation.pending_hold.remove(provider);
            }
        }
        for (record, target, until) in std::mem::take(&mut self.automation.note) {
            if current.get(&record.provider).as_deref() == Some(target.as_str()) {
                let records = &mut self.db.automation.records;
                records.push(record);
                let over = records.len().saturating_sub(crate::automation::RECORDS);
                records.drain(..over);
                changed = true;
            } else if time < until {
                self.automation.note.push((record, target, until));
            }
        }
        self.automation.seen = Some(current);
        if changed {
            let _ = self.save();
        }
        if self.automation.placed_at + 5 > time {
            return;
        }
        self.automation.placed_at = time;
        for provider in ["codex", "claude"] {
            let placed = self.relay_order(provider);
            let Some(before) = self
                .automation
                .placed
                .insert(provider.into(), placed.clone())
            else {
                continue;
            };
            let active = self.order_active(provider);
            if before == placed && active {
                continue;
            }
            let ours: Vec<String> = self
                .db
                .accounts
                .iter()
                .filter(|a| a.provider == provider)
                .map(|a| a.id.clone())
                .collect();
            if before == placed {
                // Off or held: no arrows.
                self.automation.moves.retain(|id, _| !ours.contains(id));
                continue;
            }
            self.automation.moves.retain(|id, _| !ours.contains(id));
            if !active {
                continue;
            }
            // Positions among the accounts in both orders, so one joining or leaving moves no one.
            let (old, new) = (common(&before, &placed), common(&placed, &before));
            for (i, id) in new.iter().enumerate() {
                let j = old.iter().position(|o| o == id).unwrap();
                if i != j {
                    self.automation
                        .moves
                        .insert(id.clone(), if i < j { "up" } else { "down" });
                }
            }
            self.automation.moved_at.insert(provider.into(), time);
        }
    }
    /// A successful reading of one account: its burn since the reading before, and the week reset
    /// it names. Kept whether or not any queue follows the weeks, so turning it on starts informed.
    pub(super) fn order_sample(&mut self, id: &str) {
        let Some(reading) = self.quota.order_reading(id, now()) else {
            return;
        };
        let before = self.automation.samples.insert(id.into(), reading);
        if before.is_some_and(|b| b.checked_at == reading.checked_at) {
            return;
        }
        let rates = self.db.automation.rates.entry(id.into()).or_default();
        let measured = before.is_some_and(|b| rates.record(&b, &reading));
        let mut changed = measured;
        if let Some(at) = reading.week.and_then(|w| w.resets_at)
            && rates.week_reset.is_none_or(|t| t.abs_diff(at) > 60)
        {
            rates.week_reset = Some(at);
            changed = true;
        }
        if self.signed_in("claude").is_some_and(|a| a.id == id) {
            if self.db.automation.claude_demand.is_none() {
                self.db.automation.claude_demand = Some(self.initial_demand(reading.checked_at));
                changed = true;
            }
            // Only the current login's consumption enters the person's total. The per-account
            // rate above still learns from standby readings, including shared accounts.
            if measured
                && let Some(prev) = before
                && self
                    .db
                    .automation
                    .last_switch
                    .claude
                    .is_none_or(|at| at <= prev.checked_at)
                && let (Some(a), Some(b)) = (prev.week, reading.week)
                && let Some(demand) = self.db.automation.claude_demand.as_mut()
            {
                demand.add(reading.checked_at, a.remaining - b.remaining);
            }
        }
        if changed {
            let ids: Vec<String> = self.db.accounts.iter().map(|a| a.id.clone()).collect();
            self.db.automation.rates.retain(|id, _| ids.contains(id));
            let _ = self.save();
        }
    }
    /// On upgrade, the existing local activity slots have five-hour drops but no weekly deltas.
    /// Convert them once with the participating accounts' mean k. Subsequent readings use real deltas.
    fn initial_demand(&self, time: u64) -> Demand {
        let since = self
            .db
            .activity
            .since
            .min(time)
            .max(time.saturating_sub(7 * 86400));
        let mut demand = Demand::new(since);
        let ids: Vec<_> = self
            .tool_rules(&self.db.automation.config, "claude")
            .into_iter()
            .map(|r| r.id.clone())
            .collect();
        if !ids.is_empty() {
            let paces = auto_order::paces(&self.db.automation.rates, &ids, time / 86400);
            let k = ids.iter().map(|id| paces[id].k).sum::<f64>() / ids.len() as f64;
            for (at, five) in self.db.activity.drops(since, time) {
                demand.add(at, f64::from(five) * k);
            }
        }
        demand
    }
    /// At the line with a card to spend under 先重置: the reason to keep the card and switch instead,
    /// because the window it refills resets soon anyway. While auto order is on, held or not: a hold
    /// freezes the order and switching back, not this.
    pub(super) fn card_kept(&self, account: &Account, rule: &Rule) -> Option<String> {
        if rule.order != Order::ResetFirst || !self.db.automation.auto_order.on(&account.provider) {
            return None;
        }
        let time = now();
        let kind = self.quota.automatic_credit_kind(&account.id, time)?;
        let reading = self.quota.order_reading(&account.id, time)?;
        let (window, lead, name, card) = match kind {
            "weekly" => (
                reading.week,
                auto_order::WEEK_CARD_LEAD,
                "周额度",
                "每周重置卡",
            ),
            "full" => (
                reading.week,
                auto_order::WEEK_CARD_LEAD,
                "周额度",
                "完整重置卡",
            ),
            "session" => (
                reading.five,
                auto_order::FIVE_CARD_LEAD,
                "5 小时额度",
                "5 小时重置卡",
            ),
            _ => return None,
        };
        let at = window?
            .resets_at
            .filter(|&t| t > time && t - time <= lead)?;
        // A card that lapses before the window resets would be lost anyway: spend it.
        let credit = self.quota.automatic_credit(&account.id, time)?;
        if self
            .quota
            .credit(&account.id, &credit, time)
            .flatten()
            .and_then(|e| crate::resets::parse_expiry(&e))
            .is_some_and(|expiry| expiry < at)
        {
            return None;
        }
        // Switching Codex instead pauses its running turns: keep the card only while none runs.
        if account.provider == "codex"
            && (self.desktop.turns_running)(&self.sources.codex_home).unwrap_or(true)
        {
            return None;
        }
        let card = if account.provider == "codex" {
            "重置卡"
        } else {
            card
        };
        Some(format!(
            "没用{card}：{}",
            auto_order::when(name, at, time, "自然重置")
        ))
    }
    /// A record written once the tool's signed-in account is the target.
    pub(super) fn note_record(
        &mut self,
        provider: &str,
        reason: Reason,
        about: &str,
        target: &str,
        message: String,
        wait: u64,
    ) {
        let Ok(id) = random_id() else {
            return;
        };
        let label = self
            .db
            .accounts
            .iter()
            .find(|a| a.id == about)
            .map_or_else(String::new, |a| a.label.clone());
        // One record per switch however often a refused batch is tried again.
        self.automation
            .note
            .retain(|(r, t, _)| !(r.provider == provider && t == target));
        let record = Record {
            id,
            provider: provider.into(),
            reason,
            account_id: about.into(),
            account_label: label,
            at: now(),
            message,
        };
        self.automation
            .note
            .push((record, target.into(), now() + wait));
    }
    /// Where the queue would switch a tool's login back to while the signed-in account still has
    /// quota, and what that waits for. None while the relay or the queue is off or held, the account
    /// only resets or is at its line, or no account ahead is pressed and far enough ahead.
    pub(super) fn switch_back(&self, provider: &str) -> Option<Back> {
        self.switch_back_with(provider, None)
    }

    fn switch_back_with(&self, provider: &str, snapshot: Option<(&Plan, bool)>) -> Option<Back> {
        let config = &self.db.automation.config;
        if !config.enabled.on(provider) || !self.order_active(provider) {
            return None;
        }
        let time = now();
        let current = self.signed_in(provider)?;
        let rule = self.rule(&current.id).filter(|r| r.participate)?;
        // An account set to only reset is never switched away from, and one that needs signing in
        // again is left to the person.
        if rule.order == Order::ResetOnly
            || self.db.automation.latches.contains_key(&current.id)
            || !self.strategy_account_ready(current)
        {
            return None;
        }
        let observation = self.quota.automation_observation(&current.id, time);
        // A desktop event can put a credit-enabled account at its line before the
        // next GET. The queue must not undo the decision to leave that login in place.
        if provider == "codex"
            && rule.prefer_credits
            && self
                .strategy_observation(current)
                .is_some_and(|o| o.remaining <= f64::from(rule.below))
        {
            return None;
        }
        if observation
            .as_ref()
            .is_some_and(|o| o.remaining <= f64::from(rule.below))
            || self.fable_low(current)
        {
            return None;
        }
        // Right after a start an account not read yet is not one without quota: the pool is known
        // once each has been asked.
        if provider == "claude"
            && self.tool_rules(config, provider).iter().any(|r| {
                self.quota.unread(&r.id)
                    && self.db.accounts.iter().any(|a| {
                        a.id == r.id && self.strategy_account_ready(a) && self.quota_access_ready(a)
                    })
            })
        {
            return None;
        }
        // Fable used in the last two hours is still the session's model (a quiet ten minutes is a
        // pause): an account ahead whose Fable week is at its line is no place to go back to, the
        // next Fable request would move the login away again.
        let fable = self.fable_lately(current);
        let fresh;
        let plan = match snapshot {
            Some((plan, mode)) if mode == fable => plan,
            _ => {
                fresh = self.order_plan(provider, fable, &|_| true);
                &fresh
            }
        };
        let ranked = &plan.ranked;
        let position = ranked.iter().position(|s| s.id == current.id)?;
        let floor = |id: &str| self.rule(id).map_or(0.0, |r| f64::from(r.below));
        if let Some(protection) = &plan.protection {
            // A protective move is an alternative to the ordinary slack-based switch back.
            // It never starts a new week, follows a different team's login, or acts on idle polls.
            let t = &ranked[protection.target];
            let active = self
                .automation
                .code_activity
                .as_ref()
                .is_some_and(|(id, at)| id == &current.id && *at <= time && time - at <= 300);
            if !active
                || !protection.worth_moving
                || t.id == current.id
                || t.week_left? < floor(&t.id) + auto_order::week_headroom(provider)
                || t.five_left? < floor(&t.id) + auto_order::FIVE_HEADROOM
            {
                return None;
            }
            let account = self.db.accounts.iter().find(|a| a.id == t.id)?;
            if organization(current).is_none() || organization(current) != organization(account) {
                return None;
            }
            let at = self
                .db
                .automation
                .last_switch
                .claude
                .map(|t| t + auto_order::dwell(provider))
                .filter(|&at| at > time);
            let left = &ranked[position];
            let unread = observation.is_none()
                || self.above_line(&t.id, floor(&t.id), false, time) != Some(true);
            let reason = format!(
                "保留备用额度，{} 的周额度还剩 {}",
                account.label,
                auto_order::percent(t.week_left?)
            );
            return Some(Back {
                target: t.id.clone(),
                target_label: account.label.clone(),
                waiting: at.map(|_| "stay").or(unread.then_some("reading")),
                at,
                record: format!("换回 {}，保留当前账号的备用额度", account.label),
                reason,
                same_org: true,
                reserve: Some(Reserve {
                    id: current.id.clone(),
                    until: left.week_resets_at.unwrap_or(time + 7 * 86400),
                }),
            });
        }
        // The first account ahead that can take the login now; one waiting for its five hours to
        // refill is shown until then, when nothing ahead can.
        let mut refilling = None;
        let mut target = None;
        for s in &ranked[..position] {
            let line = floor(&s.id);
            let fable_left = !fable || self.quota.order_fable(&s.id, time).is_none_or(|f| f > line);
            if s.tier != 0 || !fable_left {
                continue;
            }
            if s.cooling {
                if !self.reserved(s) {
                    refilling = refilling.or(Some(s));
                }
                continue;
            }
            if s.five_left.is_none_or(|f| f > line) {
                if self.reserved(s) {
                    return None;
                }
                target = Some(s);
                break;
            }
        }
        let (t, refill) = match (target, refilling) {
            (Some(t), _) => (t, false),
            (None, Some(w)) => (w, true),
            (None, None) => return None,
        };
        let c = &ranked[position];
        if c.tier == 3 {
            return None;
        }
        let account = self.db.accounts.iter().find(|a| a.id == t.id)?;
        let line = floor(&t.id);
        let same_org = organization(current).is_some_and(|o| Some(o) == organization(account));
        let most = if same_org {
            auto_order::SLACK_SAME_ORG
        } else {
            auto_order::SLACK_OTHER_ORG
        };
        // A backup whose week is about to reset is used up, however little it is ahead by.
        if t.slack.is_none_or(|s| s > most)
            || (!self.is_reserve(&t.id)
                && auto_order::lead(c, t) < auto_order::least_lead(provider))
            || t.week_left
                .is_none_or(|w| w < line + auto_order::week_headroom(provider))
        {
            return None;
        }
        let week = format!(
            "{}，还剩 {}",
            t.week_due(time),
            auto_order::percent(t.week_left.unwrap_or(0.0))
        );
        let room = t.slack_text();
        let (waiting, at) = if refill
            || t.five_left
                .is_some_and(|f| f < line + auto_order::FIVE_HEADROOM)
        {
            match t.refill_at {
                Some(at) => (Some("refill"), Some(at)),
                None => return None,
            }
        } else if let Some(stay) = self
            .db
            .automation
            .last_switch
            .get(provider)
            .map(|t| t + auto_order::dwell(provider))
            .filter(|&t| t > time)
        {
            (Some("stay"), Some(stay))
        } else if observation.is_none()
            || self.above_line(&t.id, floor(&t.id), false, time) != Some(true)
        {
            (Some("reading"), None)
        } else if provider == "codex" && self.strategy_switch_blocker(current).is_some() {
            (Some("codex_blocked"), None)
        } else if provider == "codex" && self.automation.codex_busy {
            (Some("codex_tasks"), None)
        } else {
            (None, None)
        };
        Some(Back {
            target: t.id.clone(),
            target_label: account.label.clone(),
            waiting,
            at,
            reason: format!("{} 的{week}，{room}", account.label),
            record: format!("换回 {}：{week}", account.label),
            same_org,
            reserve: None,
        })
    }
    /// Switches a tool's login back when its queue says so now; true when one was started. A Codex
    /// switch back goes only while no Codex turn runs and pauses nothing: the desktop's own check
    /// refuses while tasks run, and the next look tries again.
    pub(super) fn switch_back_tick(&mut self) -> bool {
        for provider in ["claude", "codex"] {
            if self
                .automation
                .back_after
                .get(provider)
                .is_some_and(|t| *t > now())
            {
                continue;
            }
            if provider == "codex" {
                if self.db.automation.run.is_some() || self.desktop.job.is_some() {
                    continue;
                }
                // The rollouts are read in full: at most once a minute while a switch back waits
                // for a turn to end, and again right before one goes if the last look is older
                // than 10 seconds.
                let since = now().saturating_sub(self.automation.codex_checked_at);
                let look = match self.switch_back(provider).map(|b| b.waiting) {
                    Some(None) => since >= 10,
                    Some(Some("codex_tasks")) => since >= 60,
                    _ => false,
                };
                if look {
                    self.automation.codex_busy =
                        (self.desktop.turns_running)(&self.sources.codex_home).unwrap_or(true);
                    self.automation.codex_checked_at = now();
                }
            }
            let Some(back) = self.switch_back(provider) else {
                continue;
            };
            if back.waiting.is_some() {
                continue;
            }
            self.automation
                .back_after
                .insert(provider.into(), now() + 120);
            let Some(current) = self.signed_in(provider).map(|a| a.id.clone()) else {
                continue;
            };
            let result = if provider == "claude" {
                self.activate_native(&back.target)
            } else {
                self.activate(&back.target, true)
            };
            match result {
                Ok(()) => {
                    if back.reserve.is_some() {
                        self.db.automation.claude_reserve = back.reserve.clone();
                    }
                    self.note_record(
                        provider,
                        Reason::SwitchBack,
                        &back.target,
                        &back.target,
                        back.record.clone(),
                        600,
                    );
                    self.automation.message = if provider == "claude" {
                        format!("{}；运行中的 Claude Code 约 30 秒内改用新账号", back.record)
                    } else {
                        format!("{}：正在切换 Codex 桌面，不暂停任务", back.record)
                    };
                    self.automation
                        .account_messages
                        .insert(current, self.automation.message.clone());
                    self.db.automation.last_message = self.automation.message.clone();
                    self.db.automation.last_at = Some(now());
                    let _ = self.save();
                    return true;
                }
                Err(message) => {
                    self.automation
                        .account_messages
                        .insert(current, format!("没换回 {}：{message}", back.target_label));
                }
            }
        }
        false
    }
    /// One tool's queue as the page shows it: the order the relay follows now, each account's place and
    /// why, the hold, a switch back in view, accounts pressed while held, and the one-time notice.
    pub(super) fn queue_snapshot(&self, provider: &str) -> Value {
        let fable = provider == "claude" && self.claude_mod.fable_in_use(now());
        let plan = self.order_plan(provider, fable, &|_| true);
        let Plan { ranked, protection } = &plan;
        let order: Vec<String> = if self.order_active(provider) {
            ranked.iter().map(|s| s.id.clone()).collect()
        } else {
            self.relay_order(provider)
        };
        let current = self.signed_in(provider).map(|a| a.id.as_str());
        let accounts: Vec<Value> = order
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let s = ranked.iter().find(|s| s.id == *id)?;
                let mut reason = s.reason(now());
                if let Some(p) = protection && ranked[p.target].id == *id {
                    reason = format!("保留备用额度，优先用周余量多的账号。{} 个账号合计约 {:.1} 个五小时窗口，富余时间超过动态门槛 {:.1} 小时。{reason}", p.count, p.windows, p.threshold);
                } else if Some(id.as_str()) != current && self.reserved(s) {
                    reason = format!("留作备用，富余时间不到 {:.0} 小时或在用账号见底时再用。{reason}", auto_order::URGENT);
                }
                Some(json!({"id":id,"position":index+1,"tier":s.tier,
                    "slack_hours":s.slack.map(|v|(v*10.0).round()/10.0),"week_resets_at":s.week_resets_at,
                    "card_lapses_at":s.card_lapses_at,
                    "reason":reason,"move":self.automation.moves.get(id),
                    "cooling":s.cooling,"refill_at":s.refill_at}))
            })
            .collect();
        let held = self.holding(provider);
        let urgent: Vec<&str> = ranked
            .iter()
            .filter(|s| {
                held && s.tier == 0
                    && Some(s.id.as_str()) != current
                    && s.slack.is_some_and(|v| v <= auto_order::URGENT)
            })
            .map(|s| s.id.as_str())
            .collect();
        let back = self
            .switch_back_with(provider, Some((&plan, fable)))
            .map(|b| json!({"target":b.target,"waiting":b.waiting,"at":b.at,"reason":b.reason,"same_org":b.same_org}));
        json!({"on":self.db.automation.auto_order.on(provider),
            "hold_until":self.db.automation.hold_until.get(provider).filter(|_|held),
            "notice":provider=="claude" && self.db.automation.order_notice,
            "accounts":accounts,"switch_back":back,"urgent":urgent,
            "moved_at":self.automation.moved_at.get(provider)})
    }
}
