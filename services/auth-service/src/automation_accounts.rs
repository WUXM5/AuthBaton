use super::*;
use crate::automation::{self, Action, Job as AutoJob, Latch, LatchKind, Phase, Run, Task};
use crate::card_timing::{self, Spend};

/// Seconds a relay switch waits for the desktop poll to confirm the target (two polls and a retry).
const SWITCH_WAIT: u64 = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CreditHold {
    Available,
    Verifying,
}

pub(super) enum BatchPurpose {
    Relay(Option<String>),
    Handoff,
    Stop { owner: String, approved: Vec<Task> },
}

impl Accounts {
    pub fn configure_strategy(
        &mut self,
        config: automation::Config,
        confirmed: bool,
    ) -> Result<()> {
        config.validate()?;
        if config.enabled.any() && !confirmed {
            return Err("请确认允许按规则暂停桌面任务、切换账号及用掉已开启账号的重置卡");
        }
        self.ensure_idle()?;
        for rule in &config.accounts {
            let account = &self.db.accounts[self.index(&rule.id)?];
            if !matches!(account.provider.as_str(), "codex" | "claude") {
                return Err("自动额度策略只支持 Codex 和 Claude 账号");
            }
            if rule.prefer_credits && account.provider != "codex" {
                return Err("只有 Codex 账号能设置积分优先");
            }
            self.external_rule_allowed(&rule.id)?;
        }
        // A drag holds that tool's queue to the person's order for 10 hours.
        let dragged: Vec<&str> = ["codex", "claude"]
            .into_iter()
            .filter(|p| self.order_moved(&self.db.automation.config, &config, p))
            .collect();
        for provider in dragged {
            self.hold(provider);
        }
        self.db.automation.config = config;
        if self
            .db
            .automation
            .manual_code
            .as_deref()
            .is_some_and(|id| self.rule(id).is_some_and(|r| r.participate))
        {
            self.db.automation.manual_code = None;
        }
        self.db.automation.last_message =
            "策略已保存；逐账号独立检查主额度，重置不依赖桌面连接".into();
        self.automation.message.clear();
        self.automation.account_messages.clear();
        self.automation.retry_after.clear();
        self.automation.next_check = 0;
        self.sync_claude_desktop_relay(true);
        self.save()
    }
    /// Turns one tool's relay off. A run only ever moves Codex 桌面, so only Codex's stops it.
    pub fn stop_strategy(&mut self, provider: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err("请确认停止自动策略；已经暂停的会话可能需要在桌面手动继续");
        }
        self.db.automation.config.enabled.set(provider, false)?;
        let run = self.db.automation.run.as_mut().filter(|_| provider == "codex");
        self.db.automation.last_message = if let Some(run) = run {
            run.cancel_requested = true;
            "正在停止自动流程；不会发送新的暂停或接续指令".into()
        } else {
            format!(
                "{} 的自动接力已关闭；规则保留",
                if provider == "codex" { "Codex" } else { "Claude" }
            )
        };
        self.automation.message.clear();
        self.sync_claude_desktop_relay(true);
        self.save()
    }
    pub fn forget_strategy(&mut self, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err("请先在桌面核对会话，再确认清除此自动流程记录");
        }
        if self.automation.job.is_some()
            || self.desktop.job.is_some()
            || self.job.is_some()
            || self.reset_job.is_some()
        {
            return Err("请等待当前操作结束后再核对清理");
        }
        let run = self
            .db
            .automation
            .run
            .as_ref()
            .ok_or("没有待核对的自动流程")?;
        if run.phase != Phase::Attention {
            return Err("请先停止自动流程");
        }
        self.db.automation.retired_batch = Some(run.id.clone());
        self.release_unused_switch_latch();
        self.db.automation.run = None;
        self.db.automation.config.enabled.codex = false;
        self.db.automation.last_message =
            "已按确认清除自动流程记录；会话请自行核对，认证切换恢复记录仍保留".into();
        self.automation.message.clear();
        self.save()
    }
    /// The rule set for an account, whether or not it takes part.
    pub(super) fn rule(&self, id: &str) -> Option<&automation::Rule> {
        self.db
            .automation
            .config
            .accounts
            .iter()
            .find(|r| r.id == id)
    }
    /// The account a tool is signed in with: the one its default login is.
    pub(super) fn signed_in(&self, provider: &str) -> Option<&Account> {
        self.db
            .accounts
            .iter()
            .find(|a| a.provider == provider && a.native)
    }
    pub(super) fn strategy_snapshot(&self) -> Value {
        let store = &self.db.automation;
        // On and idle, there is nothing to add to "watching N accounts". What the strategy last did stays
        // for ten minutes, as the desktop's last switch does; after that it is no longer news.
        let stale = store.config.enabled.any()
            && store.run.is_none()
            && store
                .last_at
                .is_none_or(|at| now().saturating_sub(at) >= 600);
        let message = if !self.automation.message.is_empty() {
            self.automation.message.as_str()
        } else if stale {
            ""
        } else {
            store.last_message.as_str()
        };
        json!({"config":store.config,"phase":store.run.as_ref().map(|r|r.phase),
            "busy":self.automation.job.is_some(),
            "message":message,
            "last_at":store.last_at,
            "next_claude":self.next_target("claude"),
            "manual_code":self.signed_in("claude").filter(|a| self.manual_code(a)).map(|a| &a.id),
            "next_codex":self.next_target("codex"),
            "depleted_claude":self.relay_depleted("claude"),
            "depleted_codex":self.relay_depleted("codex"),
            "queue":{"claude":self.queue_snapshot("claude"),"codex":self.queue_snapshot("codex")},
            "account_states":store.config.accounts.iter().filter_map(|r|self.automation.account_messages.get(&r.id).map(|message|json!({"id":r.id,"message":message}))).collect::<Vec<_>>(),
            "run":store.run.as_ref().map(|r|json!({"id":r.id,"source":r.source,"target":r.target,"created_at":r.created_at,
                "tasks":r.tasks.iter().map(|t|json!({"thread_id":t.thread_id,"state":t.state})).collect::<Vec<_>>() }))})
    }
    pub(super) fn observe_strategy_usage(&mut self, value: &Value) {
        if let Some(owner) = value["owner"].as_str()
            && let Some(account) = self.db.accounts.iter().find(|a| {
                a.provider == "codex"
                    && a.native
                    && a.metadata.as_ref().is_some_and(|m| m.owner == owner)
            })
            && let Some(data) = value.get("creditObservation")
            && let Ok(credits) = serde_json::from_value(data.clone())
        {
            self.quota.observe_credits(&account.id, &credits, now());
        }
        let v = &value["usageObservation"];
        if let (Some(owner), Ok(observation)) = (
            v["owner"].as_str(),
            serde_json::from_value::<automation::Observation>(v.clone()),
        ) && value["owner"] == owner
            && observation.fresh(now())
        {
            if self
                .automation
                .observation
                .as_ref()
                .is_some_and(|(old, prior)| old == owner && *prior == observation)
            {
                return;
            }
            self.automation.observation = Some((owner.into(), observation));
            if self.signed_in("codex").is_some_and(|a| {
                a.metadata.as_ref().is_some_and(|m| m.owner == owner)
                    && !self.db.automation.latches.contains_key(&a.id)
                    && self.quota_wakes_strategy(a)
            }) {
                self.automation.next_check = 0;
            }
            return;
        }
        if self
            .automation
            .observation
            .as_ref()
            .is_some_and(|(owner, _)| value["owner"] != *owner)
        {
            self.automation.observation = None;
        }
    }
    /// The reading an account is judged by, in use or as a place to switch to. While an episode is
    /// latched only a newly completed access-only GET can release it, so nothing else counts.
    pub(super) fn rule_reading(&self, id: &str, time: u64) -> Option<automation::Observation> {
        if self.db.automation.latches.contains_key(id) {
            self.quota.queried_observation(id, time)
        } else {
            self.quota.automation_observation(id, time)
        }
    }
    pub(super) fn strategy_observation(
        &self,
        account: &Account,
    ) -> Option<automation::Observation> {
        let http = self.rule_reading(&account.id, now());
        if self.db.automation.latches.contains_key(&account.id) {
            return http;
        }
        let event = self
            .automation
            .observation
            .as_ref()
            .filter(|(owner, o)| {
                account.native
                    && account.metadata.as_ref().is_some_and(|m| m.owner == *owner)
                    && o.fresh(now())
            })
            .map(|(_, o)| o.clone());
        match (http, event) {
            (Some(a), Some(b)) => Some(if a.checked_at > b.checked_at { a } else { b }),
            (a, b) => a.or(b),
        }
    }
    /// Only bring forward a routine scan. All eligibility, credit, retry and
    /// episode checks still run in the ordinary strategy path.
    pub(super) fn quota_wakes_strategy(&self, account: &Account) -> bool {
        if self.automation.check_deferred || self.automation.next_check <= now() {
            return false;
        }
        let Some(line) = self.quota_line(account) else {
            return false;
        };
        // A switch-only standby can be a destination, never the source.
        if !account.native && !self.rule(&account.id).is_some_and(|r| r.order.resets()) {
            return false;
        }
        let Some(observation) = self.strategy_observation(account) else {
            return false;
        };
        if self.manual_code(account) {
            return self.manual_code_exhausted(account, &observation);
        }
        observation.remaining <= line || self.fable_low(account)
    }
    pub(super) fn strategy_account_ready(&self, a: &Account) -> bool {
        if !matches!(a.provider.as_str(), "codex" | "claude") || a.pending_profile.is_some() {
            return false;
        }
        // An external row is ready while it may be switched to, its source connected and its
        // account ready there; the access for a switch is leased when it happens. Whose account
        // it is must be known: a directory entry may name no ids, and the row then has an owner
        // only while access leased for it is held.
        if self.is_external(&a.id) {
            return a.metadata.is_some() && self.external_switchable(&a.id).is_ok();
        }
        match self.cloud.config.bindings.get(&a.id) {
            None => {
                matches!(a.state.as_str(), "saved" | "healthy" | "delegated")
                    && a.metadata
                        .as_ref()
                        .and_then(|m| m.expires_at)
                        .is_some_and(|t| t > now() + 60)
            }
            // A cloud row is ready while the cloud renews it and its access, leased or as the
            // directory last listed it, has time left.
            Some(b) if b.phase == crate::cloud::CLOUD_MANAGED => {
                let Some(cloud_id) = b.cloud_id.as_deref() else {
                    return false;
                };
                let directory = self.cloud.account(cloud_id);
                let leased = self
                    .cloud
                    .lease(cloud_id)
                    .and_then(|l| l["expires_at"].as_u64());
                directory.is_some_and(|d| d["state"] == "ready")
                    && leased
                        .max(directory.and_then(|d| d["expires_at"].as_u64()))
                        .is_some_and(|t| t > now() + 60)
            }
            Some(_) => false,
        }
    }
    pub(super) fn strategy_switch_blocker(&self, account: &Account) -> Option<&'static str> {
        if !account.native {
            return Some("不是当前账号，换号只对当前账号生效");
        }
        // Claude switches the default login in place; running sessions are never paused.
        if account.provider == "claude" {
            return None;
        }
        if !self.db.desktop.enabled {
            return Some("热切换关着，换不了号");
        }
        if !self.desktop.connected {
            return Some("Codex 桌面没连上，换不了号");
        }
        if account.metadata.as_ref().map(|m| &m.owner) != self.desktop.owner.as_ref() {
            return Some("桌面与默认账号尚未确认一致，暂不换号");
        }
        if self.desktop.has_other_clients() {
            return Some("检测到 VS Code 的 Codex 插件或独立 Codex CLI，桌面暂不换号");
        }
        None
    }
    /// This affects only leaving a login. Never make a standby account a candidate on
    /// the strength of its paid balance or let it influence the weekly burn rate.
    fn credit_hold(&self, current: &Account, rule: &automation::Rule) -> Option<CreditHold> {
        if current.provider != "codex"
            || !current.native
            || !rule.prefer_credits
            || !rule.participate
            || !rule.order.switches()
        {
            return None;
        }
        match self.quota.codex_credits(&current.id, now()) {
            Some(credits) if credits.state == crate::quota::CreditState::Available => {
                Some(CreditHold::Available)
            }
            None if self.quota.needs_credit_check(&current.id) => Some(CreditHold::Verifying),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn strategy_action(
        &self,
        current: &Account,
        observation: &automation::Observation,
    ) -> Action {
        self.strategy_decision(current, observation).0
    }
    /// What the rules do for `current` now, and with a switch, why a card was kept instead (the
    /// queue's weekly card protection, for the record).
    fn strategy_decision(
        &self,
        current: &Account,
        observation: &automation::Observation,
    ) -> (Action, Option<String>) {
        if self.manual_code(current) {
            // Ignore the account's saved order, floor, cards and prior relay episode.
            let action = if self.manual_code_exhausted(current, observation) {
                self.relay_target(current, self.fable_in_use(current))
                    .map_or(Action::None, Action::Switch)
            } else {
                Action::None
            };
            return (action, None);
        }
        let Some(rule) = self.rule(&current.id).filter(|r| r.participate) else {
            return (Action::None, None);
        };
        let latch = self.db.automation.latches.get(&current.id);
        let depleted = observation.remaining <= f64::from(rule.below);
        if !(depleted || self.fable_low(current))
            || latch.is_some_and(|l| l.kind == LatchKind::Switch)
        {
            return (Action::None, None);
        }
        // A model response can put the account at its line while its cards are being read again:
        // the answer comes first, or a card about to be named would be passed over.
        if depleted
            && rule.order == automation::Order::ResetFirst
            && latch.is_none()
            && self.quota.cards_awaited(&current.id, now())
        {
            return (Action::None, None);
        }
        // A reset is spent once per episode; switching stays open as the fallback when a
        // newer observation after that reset is still depleted. The Fable line alone never
        // spends a card: it only moves the default login.
        let mut reset = (depleted && rule.order.resets() && latch.is_none())
            .then(|| self.quota.automatic_credit(&current.id, now()))
            .flatten();
        if self.credit_hold(current, rule).is_some() {
            // SwitchFirst must not fall through to a card just because the login is staying.
            // Expiring cards are handled independently before this decision.
            let action = match (rule.order, reset) {
                (automation::Order::ResetFirst, Some(card)) => Action::Reset(card),
                _ => Action::None,
            };
            return (action, None);
        }
        let fable = self.fable_in_use(current);
        let target = (rule.order.switches() && self.strategy_switch_blocker(current).is_none())
            .then(|| self.relay_target(current, fable))
            .flatten();
        // A card whose window resets soon anyway is kept while another account can take over.
        let kept = (reset.is_some() && target.is_some())
            .then(|| self.card_kept(current, rule))
            .flatten();
        if kept.is_some() {
            reset = None;
        }
        (automation::decide(rule.order, reset, target), kept)
    }
    /// The accounts the rules could move the default login to from `current`, in relay order (the
    /// queue's order while it follows the weeks, else the person's): each that takes part, is not
    /// `current` and is ready, with whether it is above its own line, or none while it has no
    /// fresh reading. The one walk the switch, the page's next account and its word that the
    /// queue is depleted go by.
    pub(super) fn relay_candidates<'a>(
        &'a self,
        current: &'a Account,
        fable: bool,
    ) -> impl Iterator<Item = (String, Option<bool>)> + 'a {
        let desktop = self.manual_code_desktop(current);
        self.relay_candidates_for(
            current,
            fable,
            self.code_target_filter(current, desktop.as_ref()),
        )
    }

    pub(super) fn above_line(&self, id: &str, line: f64, fable: bool, time: u64) -> Option<bool> {
        let usage = self.rule_reading(id, time)?;
        // Left at its line in this episode: only a query sent since tells that it is back.
        let back = self
            .db
            .automation
            .latches
            .get(id)
            .is_none_or(|latch| usage.checked_at >= latch.created_at);
        Some(
            back && usage.remaining > line
                && (!fable
                    || self
                        .quota
                        .order_fable(id, time)
                        .is_none_or(|remaining| remaining > line)),
        )
    }

    pub(super) fn relay_candidates_for<'a>(
        &'a self,
        current: &'a Account,
        fable: bool,
        can_take_code: impl Fn(&Account) -> bool + 'a,
    ) -> impl Iterator<Item = (String, Option<bool>)> + 'a {
        self.relay_order_for(&current.provider, fable, &can_take_code)
            .into_iter()
            .filter(|id| *id != current.id)
            .filter_map(move |id| {
                let r = self.rule(&id)?;
                let account = self.db.accounts.iter().find(|a| a.id == r.id)?;
                if !can_take_code(account) || !self.strategy_account_ready(account) {
                    return None;
                }
                Some((
                    id,
                    self.above_line(&account.id, f64::from(r.below), fable, now()),
                ))
            })
    }
    /// Where the rules would move the default login from `current`: the first candidate above its
    /// own line.
    fn relay_target(&self, current: &Account, fable: bool) -> Option<String> {
        self.relay_candidates(current, fable)
            .find_map(|(id, above)| (above == Some(true)).then_some(id))
    }
    /// The signed-in account of `provider` while a switch could leave it at its line: none while
    /// the rules are off, it does not switch by rule, or a switch is blocked (Codex 桌面 not
    /// connected).
    fn relay_source(&self, provider: &str) -> Option<&Account> {
        let config = &self.db.automation.config;
        let current = self.signed_in(provider)?;
        if self.manual_code(current) {
            return Some(current);
        }
        let rule = self.rule(&current.id).filter(|r| r.participate)?;
        (config.enabled.on(provider)
            && rule.order.switches()
            && self.credit_hold(current, rule).is_none()
            && self.strategy_switch_blocker(current).is_none())
        .then_some(current)
    }
    /// The account of `provider` a switch would go to if the signed-in one reached its line now.
    /// Each page's 在用 marks it.
    pub(super) fn next_target(&self, provider: &str) -> Option<String> {
        let current = self.relay_source(provider)?;
        self.relay_target(current, self.fable_in_use(current))
    }
    /// A switch from the signed-in account of `provider` has nowhere to go because the queue is
    /// depleted: it has candidates, and a fresh reading puts each at or under its own line. One
    /// that cannot be read now is not known to be there, so nothing is said.
    fn relay_depleted(&self, provider: &str) -> bool {
        self.relay_source(provider).is_some_and(|current| {
            let mut candidates = self
                .relay_candidates(current, self.fable_in_use(current))
                .peekable();
            candidates.peek().is_some() && candidates.all(|(_, above)| above == Some(false))
        })
    }
    /// A Claude Code session on this account's default login sent a Fable request lately.
    pub(super) fn fable_in_use(&self, account: &Account) -> bool {
        account.provider == "claude" && account.native && self.claude_mod.fable_in_use(now())
    }
    /// A Claude Code session on this account's default login used Fable within the last two hours:
    /// what a switch back goes by, where `fable_in_use` decides a switch at the line.
    pub(super) fn fable_lately(&self, account: &Account) -> bool {
        account.provider == "claude" && account.native && self.claude_mod.fable_lately(now())
    }
    /// The current Claude account's Fable week is at or under the account's line while Fable is
    /// in use. Outside use its Fable week counts for nothing, as other model limits do.
    pub(super) fn fable_low(&self, account: &Account) -> bool {
        let Some(rule) = self.rule(&account.id).filter(|r| r.participate) else {
            return false;
        };
        self.fable_in_use(account)
            && self
                .quota
                .fable_remaining(&account.id, now())
                .is_some_and(|f| f <= f64::from(rule.below))
    }
    /// A card that is about to lapse, and what to do about it under any rule, 只换号 too: within
    /// 30 minutes, or once the account is at its line and waiting would do no better, it is spent
    /// whatever the line or episode, since it is lost otherwise. Only once the account has used some
    /// quota: resetting untouched windows restores nothing.
    fn card_due(
        &self,
        account: &Account,
        observation: &automation::Observation,
    ) -> Option<(String, Spend)> {
        let rule = self.rule(&account.id).filter(|r| r.participate)?;
        if observation.remaining >= 100. {
            return None;
        }
        let time = now();
        let credit = self.quota.automatic_credit(&account.id, time)?;
        let card = self.quota.next_card(&account.id, time)?;
        let pace = self.order_paces(&account.provider, time)[&account.id];
        let input = self.order_input(rule, pace, true, time);
        match card_timing::spend(&input, account.provider == "codex", card, time) {
            Spend::Wait => None,
            // One card an episode, unless the next is about to be lost.
            Spend::Early if self.spent_this_episode(&account.id) => None,
            due => Some((credit, due)),
        }
    }
    fn spent_this_episode(&self, id: &str) -> bool {
        self.db.automation.latches.get(id).is_some_and(|latch| {
            self.db.reset_attempts.iter().any(|a| {
                a.account_id == id
                    && a.created_at >= latch.since
                    && !matches!(
                        a.outcome,
                        crate::resets::Outcome::NotSent | crate::resets::Outcome::NoCredit
                    )
            })
        })
    }
    /// When the account's present low-quota episode began; now, if it begins here.
    fn episode_since(&self, id: &str) -> u64 {
        self.db
            .automation
            .latches
            .get(id)
            .map_or_else(now, |latch| latch.since)
    }
    fn manual_code_exhausted(
        &self,
        current: &Account,
        observation: &automation::Observation,
    ) -> bool {
        observation.remaining == 0.0
            || (self.fable_in_use(current)
                && self.quota.fable_remaining(&current.id, now()) == Some(0.0))
    }

    /// Plain-language state of an account the strategy leaves alone on this check.
    fn strategy_waiting(&self, account: &Account, observation: &automation::Observation) -> String {
        if self.manual_code(account) {
            return if self.manual_code_exhausted(account, observation) {
                "额度已用完，队列里有可用账号时自动换回"
            } else {
                "手动换上，额度用完后换回接力队列"
            }
            .into();
        }
        let rule = self.rule(&account.id).unwrap();
        let depleted = observation.remaining <= f64::from(rule.below);
        if !depleted && !self.fable_low(account) {
            return format!("额度充足，高于见底线 {}%", rule.below);
        }
        if let Some(hold) = self.credit_hold(account, rule) {
            return match hold {
                CreditHold::Verifying => "正在确认积分余额，暂不换号",
                CreditHold::Available if observation.remaining > 0.0 => {
                    "还有积分，套餐用完后继续用这个账号"
                }
                CreditHold::Available => "套餐已用完，还有积分，继续用这个账号",
            }
            .into();
        }
        let mut reasons = vec![];
        if rule.order.resets() && depleted {
            reasons.push(if self.db.automation.latches.contains_key(&account.id) {
                "这一轮已重置过"
            } else {
                "没有可用的重置卡"
            });
        }
        if rule.order.switches() && account.native {
            reasons.push(self.strategy_switch_blocker(account).unwrap_or(
                if self.fable_in_use(account) {
                    "没有主额度和 Fable 额度都高于各自见底线的候选账号"
                } else {
                    "没有额度高于各自见底线的候选账号"
                },
            ));
        }
        if !depleted && !rule.order.switches() {
            reasons.push("这个账号只重置，Fable 额度不用重置卡");
        }
        if reasons.is_empty() {
            return "已见底；不是在用账号，在用时才换号".into();
        }
        let head = if depleted {
            "已见底"
        } else {
            "Fable 额度到了见底线（Claude Code 正在用 Fable）"
        };
        format!("{head}，暂不处理：{}", reasons.join("；"))
    }
    pub(super) fn automation_tick(&mut self) {
        self.order_tick();
        if self
            .automation
            .job
            .as_ref()
            .is_some_and(|j| j.handle.is_finished())
        {
            let job = self.automation.job.take().unwrap();
            let result = job
                .handle
                .join()
                .unwrap_or(Err("自动操作中断，请核对桌面会话"));
            if let Err(message) = self.finish_automation(job.stage, result) {
                self.automation_attention(message);
            }
        }
        if self.storage_fault.get() || self.automation.job.is_some() || self.desktop.job.is_some() {
            return;
        }
        if self.db.automation.run.is_some() {
            if let Err(message) = self.advance_automation() {
                self.automation_attention(message);
            }
            // A Codex run waiting for the person to check holds back only Codex; Claude's relay,
            // switched on and off on its own, goes on.
            let waiting = self
                .db
                .automation
                .run
                .as_ref()
                .is_some_and(|r| r.phase == Phase::Attention);
            if !waiting || self.automation.job.is_some() {
                return;
            }
        }
        if !self.db.automation.config.enabled.any() || now() < self.automation.next_check {
            return;
        }
        if self.ensure_idle().is_err() || self.desktop.refresh.is_some() {
            return;
        }
        if self.claude_logs.catching_up(now()) {
            return;
        }
        self.automation.check_deferred = false;
        self.automation.next_check = now() + 5;
        let enabled = self.db.automation.config.enabled;
        let run = self.db.automation.run.is_some();
        let mut ids: Vec<_> = self
            .db
            .automation
            .config
            .accounts
            .iter()
            .filter(|r| {
                r.participate
                    && self.db.accounts.iter().any(|a| {
                        a.id == r.id
                            && enabled.on(&a.provider)
                            && !(run && a.provider == "codex")
                    })
            })
            .map(|r| r.id.clone())
            .collect();
        // This is the work list, not the relay queue. The temporary source may
        // have no rule at all. Keep it out of ranking and all destination lists.
        if let Some(current) = self.signed_in("claude").filter(|a| self.manual_code(a)) {
            ids.insert(0, current.id.clone());
        }
        self.automation
            .account_messages
            .retain(|id, _| ids.contains(id));
        self.automation.message.clear();
        for id in ids {
            let Some(account) = self.db.accounts.iter().find(|a| a.id == id).cloned() else {
                continue;
            };
            if self
                .automation
                .retry_after
                .get(&id)
                .is_some_and(|t| *t > now())
            {
                continue;
            }
            let waiting = if !self.strategy_account_ready(&account) {
                Some("等待有效认证，尚未发起额度操作")
            } else if self
                .db
                .reset_attempts
                .iter()
                .any(|a| a.account_id == id && a.outcome.unresolved())
            {
                Some("上次重置结果待确认；其他账号仍可处理")
            } else {
                None
            };
            if let Some(message) = waiting {
                self.automation.account_messages.insert(id, message.into());
                continue;
            }
            let Some(observation) = self.strategy_observation(&account) else {
                self.automation
                    .account_messages
                    .insert(id, "等待最新额度或重置后重新查询".into());
                continue;
            };
            let due = self.card_due(&account, &observation);
            let expiring = due.as_ref().filter(|(_, spend)| *spend != Spend::Lose);
            if !self.manual_code(&account)
                && let Some(latch) = self.db.automation.latches.get(&id)
            {
                let newer = observation.checked_at >= latch.created_at;
                if newer && observation.remaining > f64::from(latch.threshold) {
                    self.db.automation.latches.remove(&id);
                    if self.save().is_err() {
                        return;
                    }
                } else if latch.kind == LatchKind::Switch && expiring.is_none() {
                    let message = format!(
                        "这一轮见底已换走；额度回到 {}% 以上后重新开始",
                        latch.threshold
                    );
                    self.automation.account_messages.insert(id, message);
                    continue;
                } else if latch.kind == LatchKind::Reset && !newer {
                    self.automation
                        .account_messages
                        .insert(id, "已重置，等待新额度".into());
                    continue;
                }
            }
            let (action, kept) = match expiring {
                Some((credit, _)) => (Action::Reset(credit.clone()), None),
                None => self.strategy_decision(&account, &observation),
            };
            let resetting = matches!(action, Action::Reset(_));
            let result = match action {
                Action::None => {
                    if self.rule(&id).is_some_and(|rule| {
                        observation.remaining <= f64::from(rule.below)
                            && self.credit_hold(&account, rule) == Some(CreditHold::Verifying)
                    }) {
                        self.quota.verify_credits(&id, now());
                    }
                    let message = if due.is_some() {
                        "重置卡快到期，这次不用：用了会把周重置推迟到 7 天后，反而少了额度".into()
                    } else {
                        self.strategy_waiting(&account, &observation)
                    };
                    self.automation.account_messages.insert(id, message);
                    continue;
                }
                Action::Reset(credit) => self.start_strategy_reset(
                    &account,
                    &credit,
                    observation.remaining,
                    expiring.map(|(_, spend)| *spend),
                ),
                Action::Switch(target) if self.manual_code(&account) => {
                    self.return_to_code_queue(&account, &target)
                }
                Action::Switch(target) if account.provider == "claude" => {
                    self.switch_claude(&account, &target, observation.remaining, kept)
                }
                Action::Switch(target) => {
                    self.prepare_automation(&account, &target, BatchPurpose::Relay(kept))
                }
            };
            match result {
                Ok(()) => {
                    self.automation
                        .account_messages
                        .insert(id, self.automation.message.clone());
                    return; // One irreversible action at a time across all accounts.
                }
                Err(message) => {
                    self.automation
                        .account_messages
                        .insert(id.clone(), message.into());
                    let retry = if resetting {
                        self.reset_retry_after(&id)
                    } else {
                        now() + 60
                    };
                    self.automation.retry_after.insert(id, retry);
                    if self.storage_fault.get() || self.db.automation.run.is_some() {
                        return;
                    }
                }
            }
        }
        // Nothing at a line acted on this look: the queue may switch a login back.
        self.switch_back_tick();
    }
    /// When `id` may try an automatic reset again. Each attempt in a row that spent nothing
    /// doubles the wait, up to about an hour, so a claim the server keeps refusing is not
    /// resent, and logged, every minute.
    pub(super) fn reset_retry_after(&self, id: &str) -> u64 {
        let unspent = self
            .db
            .reset_attempts
            .iter()
            .rev()
            .filter(|a| a.account_id == id)
            .take_while(|a| {
                matches!(
                    a.outcome,
                    crate::resets::Outcome::NotSent | crate::resets::Outcome::NoCredit
                )
            })
            .count() as u32;
        now() + (60 << unspent.saturating_sub(1).min(6))
    }
    fn start_strategy_reset(
        &mut self,
        account: &Account,
        credit: &str,
        remaining: f64,
        due: Option<Spend>,
    ) -> Result<()> {
        let request_id = random_id()?;
        let started_at = now();
        let threshold = self.rule(&account.id).unwrap().below;
        // A lapsing card spent inside an episode leaves that episode's latch as it is.
        let latched = self.db.automation.latches.contains_key(&account.id);
        if !latched {
            self.db.automation.latches.insert(
                account.id.clone(),
                Latch {
                    request_id: request_id.clone(),
                    created_at: started_at,
                    since: started_at,
                    threshold,
                    kind: LatchKind::Reset,
                },
            );
            self.save()?; // Episode admission precedes the durable POST intent.
        }
        let trigger = crate::resets::Trigger {
            remaining_percent: remaining,
            threshold_percent: threshold,
            expiring: due == Some(Spend::Lapsing),
            early: due == Some(Spend::Early),
        };
        if let Err(message) = self.reset_quota_with_trigger(
            &account.id,
            credit,
            &request_id,
            true,
            Some(trigger.clone()),
        ) {
            // A failure before POST admission is logged as NotSent, never as an unknown grant.
            if !self
                .db
                .reset_attempts
                .iter()
                .any(|a| a.request_id == request_id)
            {
                self.db.reset_attempts.push(crate::resets::Attempt {
                    account_id: account.id.clone(),
                    owner: account.metadata.as_ref().unwrap().owner.clone(),
                    request_id: request_id.clone(),
                    credit_id: credit.into(),
                    expires_at: None,
                    created_at: started_at,
                    outcome: crate::resets::Outcome::NotSent,
                    executions: vec![crate::resets::Execution {
                        source: crate::resets::Source::Automatic,
                        account_label: account.label.clone(),
                        started_at,
                        finished_at: Some(now()),
                        outcome: crate::resets::Outcome::NotSent,
                        trigger: Some(trigger),
                        detail: Some(message.into()),
                    }],
                });
                if !latched {
                    self.db.automation.latches.remove(&account.id);
                }
                self.save()?;
            }
            return Err(message);
        }
        self.automation.message = match due {
            Some(Spend::Lapsing) => {
                format!("{}：重置卡 30 分钟内到期，已自动使用", account.label)
            }
            Some(_) => format!("{}：已见底，重置卡快到期，已自动使用", account.label),
            None => format!("{}：已按确认规则提交自动重置", account.label),
        };
        Ok(())
    }
    /// A one-way handoff. A failed switch leaves the selection intact for the next check.
    pub(super) fn return_to_code_queue(
        &mut self,
        current: &Account,
        target_id: &str,
    ) -> Result<()> {
        self.transfer_guard(target_id, true)?;
        self.activate_native(target_id)?;
        self.db.automation.manual_code = None;
        let target = &self.db.accounts[self.index(target_id)?].label;
        let message = format!("{} 额度已用完，已换回 {target}", current.label);
        self.note_record(
            "claude",
            automation::Reason::SwitchBack,
            &current.id,
            target_id,
            message.clone(),
            60,
        );
        self.automation.message = message.clone();
        self.db.automation.last_message = message;
        self.db.automation.last_at = Some(now());
        self.save()
    }

    /// Claude has no batch to pause or resume: the switch is one locked write of the default
    /// login, after which running sessions move to the target within 30 s.
    /// What an account whose rule is to switch at its line has left, when that is at or under it.
    /// One that uses its cards first still may, in place, after the login has moved on.
    pub(super) fn left_at_line(&self, account: &Account) -> Option<f64> {
        use automation::Order::{SwitchFirst, SwitchOnly};
        let rule = self
            .rule(&account.id)
            .filter(|r| r.participate && matches!(r.order, SwitchFirst | SwitchOnly))?;
        self.strategy_observation(account)
            .map(|o| o.remaining)
            .filter(|&left| left <= f64::from(rule.below))
    }
    pub(super) fn switch_claude(
        &mut self,
        current: &Account,
        target_id: &str,
        remaining: f64,
        kept: Option<String>,
    ) -> Result<()> {
        let threshold = self.rule(&current.id).unwrap().below;
        let since = self.episode_since(&current.id);
        // Same episode rule as a desktop switch: the source must not spend a reset right after.
        let earlier = self.db.automation.latches.insert(
            current.id.clone(),
            Latch {
                request_id: random_id()?,
                created_at: now(),
                since,
                threshold,
                kind: LatchKind::Switch,
            },
        );
        self.save()?;
        if let Err(message) = self.activate_native(target_id) {
            if self.db.switch.is_none() {
                // Nothing moved: the episode is as it was, a reset already spent in it included.
                match earlier {
                    Some(latch) => self.db.automation.latches.insert(current.id.clone(), latch),
                    None => self.db.automation.latches.remove(&current.id),
                };
                self.save()?;
            }
            return Err(message);
        }
        // Only real use empties a five-hour window: what the warm-up habit learns from.
        self.warmup_exhausted(&current.id, f64::from(threshold));
        let target = self.db.accounts[self.index(target_id)?].label.clone();
        let why = if remaining > f64::from(threshold) {
            "的 Fable 额度到了见底线"
        } else {
            " 已见底"
        };
        let kept_note = kept.as_deref().map_or(String::new(), |k| format!("，{k}"));
        self.automation.message = format!(
            "{}{why}{kept_note}，已换到 {target}；运行中的 Claude Code 约 30 秒内改用新账号",
            current.label
        );
        if let Some(kept) = kept {
            let message = format!("{kept}，换到 {target}");
            self.note_record(
                "claude",
                automation::Reason::CardKept,
                &current.id,
                target_id,
                message,
                600,
            );
        }
        self.db.automation.last_message = self.automation.message.clone();
        self.db.automation.last_at = Some(now());
        self.save()
    }
    pub(super) fn prepare_automation(
        &mut self,
        current: &Account,
        target_id: &str,
        purpose: BatchPurpose,
    ) -> Result<()> {
        let leave_source = !matches!(purpose, BatchPurpose::Relay(_));
        let (source_owner, target_owner, approved, kept) = match purpose {
            BatchPurpose::Stop { owner, approved } => {
                if current.id != target_id || approved.is_empty() {
                    return Err("没有已确认要停止的回合");
                }
                (owner.clone(), owner, approved, None)
            }
            switch => {
                if self.is_external(target_id) {
                    self.external_use_gate(target_id)?;
                }
                // Read and validate both credentials before preparing a switch.
                let source = self.bundle(current)?;
                let target = self.bundle(&self.db.accounts[self.index(target_id)?])?;
                let source_owner = source.access_metadata()?.owner;
                let target_meta = target.access_metadata()?;
                if target_meta.expires_at.is_none_or(|t| t <= now() + 60) {
                    return Err("候选凭据即将到期，未暂停任务");
                }
                crate::desktop::external_auth(&target)?;
                let kept = if let BatchPurpose::Relay(kept) = switch {
                    kept
                } else {
                    None
                };
                (source_owner, target_meta.owner, vec![], kept)
            }
        };
        let id = random_id()?;
        self.db.automation.run = Some(Run {
            id: id.clone(),
            source: current.id.clone(),
            target: target_id.into(),
            source_owner: source_owner.clone(),
            target_owner: target_owner.clone(),
            instance: self.desktop.instance.clone().ok_or("桌面实例尚未确认")?,
            tasks: approved,
            phase: Phase::Preparing,
            created_at: now(),
            cancel_requested: false,
            leave_source,
            earlier_latch: None,
        });
        self.save()?; // Keep the batch ID even when prepare creates a receipt but its reply is lost.
        let client = self.desktop.client();
        let instance = self.desktop.instance.clone();
        let retired = self.db.automation.retired_batch.clone();
        self.automation.message = "正在核对目标账号与桌面适配；尚未暂停任务".into();
        if let Some(kept) = kept {
            let label = self.db.accounts[self.index(target_id)?].label.clone();
            // A batch takes as long as its tasks take to pause; the record waits for the switch.
            self.note_record(
                "codex",
                automation::Reason::CardKept,
                &current.id,
                target_id,
                format!("{kept}，换到 {label}"),
                3600,
            );
        }
        self.automation.job = Some(AutoJob {
            stage: "prepare",
            handle: std::thread::spawn(move || {
                client.raw("auto_prepare",json!({"batchId":id,"instance":instance,"owner":source_owner,"targetOwner":target_owner,"retireBatch":retired}))
            }),
        });
        Ok(())
    }
    fn automation_attention(&mut self, message: &str) {
        if let Some(run) = &mut self.db.automation.run {
            run.phase = Phase::Attention;
            run.cancel_requested = false;
            self.db.automation.config.enabled.codex = false;
        }
        self.automation.message = message.into();
        self.db.automation.last_message = message.into();
        self.db.automation.last_at = Some(now());
        self.defer_automation();
        let _ = self.save();
    }
    fn defer_automation(&mut self) {
        self.automation.check_deferred = true;
        self.automation.next_check = now() + 30;
    }
    fn finish_automation(&mut self, stage: &str, result: Result<Value>) -> Result<()> {
        if stage == "leave_probe" {
            if let Some(probe) = self.automation.leave_probe.as_mut() {
                probe.result = Some(result.and_then(|value| {
                    if value["owner"] != probe.owner || value["instance"] != probe.instance {
                        return Err("桌面账号已变化，请重新移出");
                    }
                    let tasks = decode_tasks(&value)?;
                    if tasks.is_empty() {
                        probe.until = now() + 2;
                    }
                    Ok(tasks)
                }));
            }
            return Ok(());
        }
        if stage == "prepare" {
            let value = result?;
            if value["ok"] != true {
                // The client refuses before it makes a batch, so nothing was paused. Busy tasks
                // only delay the switch; any other refusal still asks the user to check.
                if !crate::desktop::declined_for_tasks(&value) {
                    return Err(crate::desktop::error_message(value["code"].as_str()));
                }
                self.db.automation.run = None;
                self.automation.message = crate::desktop::refusal(&value);
                self.db.automation.last_message = self.automation.message.clone();
                self.db.automation.last_at = Some(now());
                self.defer_automation();
                return self.save();
            }
            let run = self
                .db
                .automation
                .run
                .as_ref()
                .ok_or("自动批次缺少准备记录")?;
            if value["owner"] != run.source_owner || value["instance"] != run.instance {
                return Err("准备时桌面身份或实例已变化，尚未暂停任务");
            }
            let tasks = decode_tasks(&value)?;
            let changed = run.leave_source
                && run.target == run.source
                && tasks.iter().any(|t| {
                    !run.tasks
                        .iter()
                        .any(|old| old.thread_id == t.thread_id && old.turn_id == t.turn_id)
                });
            let target_lost = run.leave_source
                && run.target != run.source
                && !self.signed_in("codex").is_some_and(|a| {
                    a.id == run.source
                        && self
                            .relay_candidates(a, false)
                            .any(|(id, above)| id == run.target && above == Some(true))
                });
            self.desktop.observed(&value)?;
            let run = self.db.automation.run.as_mut().unwrap();
            if changed || target_lost {
                run.cancel_requested = true;
                self.automation.message = if changed {
                    "进行中的对话已变化，未停止对话。请重新移出"
                } else {
                    "目标账号已不可用，未停止对话。请重新移出"
                }
                .into();
                return self.automation_call("leave_changed", "auto_cancel", None);
            }
            run.tasks = tasks;
            run.phase = Phase::Pausing;
            return self.save();
        }
        if stage == "leave_complete" {
            result?;
            let run = self.db.automation.run.as_ref().ok_or("缺少移出记录")?;
            if run.cancel_requested {
                self.db.automation.run = None;
                self.automation.message = "移出已取消，请在 Codex 核对已停止的回合".into();
                return self.save();
            }
            let id = run.source.clone();
            self.mark_relay_left(&id)?;
            self.db.automation.run = None;
            self.automation.message.clear();
            self.db.automation.last_message = "已停止当前回合并移出自动接力，保留当前登录".into();
            self.db.automation.last_at = Some(now());
            return self.save();
        }
        if stage == "cancel" || stage == "complete" || stage == "leave_changed" {
            result?;
            let resumed = self.db.automation.run.as_ref().map_or(0, |r| {
                r.tasks.iter().filter(|t| t.state == "resumed").count()
            });
            self.release_unused_switch_latch();
            self.db.automation.run = None;
            self.db.automation.last_message = if stage == "complete" {
                format!("账号已切换，已在 {resumed} 个原会话接续任务")
            } else if stage == "leave_changed" {
                self.automation.message.clone()
            } else {
                "自动流程已结束；请在 Codex 核对并手动继续尚未接续的会话".into()
            };
            self.db.automation.last_at = Some(now());
            self.automation.message.clear();
            return self.save();
        }
        let value = result?;
        let run = self.db.automation.run.as_mut().ok_or("自动批次已不存在")?;
        if value["instance"] != run.instance {
            return Err("桌面实例已变化，未继续自动操作");
        }
        let tasks = decode_tasks(&value)?;
        if tasks.len() != run.tasks.len()
            || !tasks.iter().zip(&run.tasks).all(|(a, b)| {
                a.thread_id == b.thread_id && a.turn_id == b.turn_id && a.resume_key == b.resume_key
            })
        {
            return Err("桌面返回的任务不属于原批次");
        }
        run.tasks = tasks;
        if stage == "verify" && !run.cancel_requested {
            if run.leave_source && run.source == run.target {
                if value["owner"] != run.source_owner
                    || run
                        .tasks
                        .iter()
                        .any(|t| !matches!(t.state.as_str(), "paused" | "skipped"))
                {
                    return Err("尚未确认对话已停止，账号仍在队列中");
                }
                return self.automation_call("leave_complete", "auto_cancel", None);
            }
            run.phase = Phase::Switching;
            let (id, source, target) = (run.id.clone(), run.source.clone(), run.target.clone());
            // Switching away ends the source's episode: without this latch the now non-current
            // source would still be depleted and could spend a reset right after the switch.
            let threshold = self.rule(&source).unwrap().below;
            let since = self.episode_since(&source);
            let earlier = self.db.automation.latches.insert(
                source,
                Latch {
                    request_id: id,
                    created_at: now(),
                    since,
                    threshold,
                    kind: LatchKind::Switch,
                },
            );
            self.db.automation.run.as_mut().unwrap().earlier_latch = earlier;
            self.save()?;
            self.automation.switch_until = None;
            self.commit_desktop(&target, value, crate::desktop::LoginIntent::Switch)?;
        } else {
            self.save()?;
        }
        Ok(())
    }
    /// A batch that ends with its source still current never switched away, so its latch
    /// must not hold that account's episode: the episode is as the batch found it, a reset
    /// already spent in it included.
    fn release_unused_switch_latch(&mut self) {
        let Some(run) = &self.db.automation.run else {
            return;
        };
        if self
            .db
            .accounts
            .iter()
            .any(|a| a.id == run.source && a.native)
            && self
                .db
                .automation
                .latches
                .get(&run.source)
                .is_some_and(|l| l.kind == LatchKind::Switch && l.request_id == run.id)
        {
            match run.earlier_latch.clone() {
                Some(latch) => self.db.automation.latches.insert(run.source.clone(), latch),
                None => self.db.automation.latches.remove(&run.source),
            };
        }
    }
    fn advance_automation(&mut self) -> Result<()> {
        let run = self.db.automation.run.as_ref().unwrap().clone();
        if run.cancel_requested {
            return self.automation_call("cancel", "auto_cancel", None);
        }
        match run.phase {
            Phase::Preparing => {
                return Err("桌面准备结果未确认，请停止并核对此流程");
            }
            Phase::Attention => {}
            Phase::Cancelling => {}
            Phase::Pausing => {
                if let Some(task) = run.tasks.iter().find(|t| t.state == "planned") {
                    self.automation.message = format!(
                        "正在暂停桌面会话（{} / {}）",
                        run.tasks.iter().filter(|t| t.state != "planned").count() + 1,
                        run.tasks.len()
                    );
                    self.automation_call("pause", "auto_pause", Some(&task.thread_id))?;
                } else {
                    if run
                        .tasks
                        .iter()
                        .any(|t| !matches!(t.state.as_str(), "paused" | "skipped"))
                    {
                        return Err("暂停结果待确认，不会重复发送中断");
                    }
                    self.db.automation.run.as_mut().unwrap().phase = Phase::Verifying;
                    self.save()?;
                }
            }
            Phase::Verifying => {
                self.automation.message = "正在确认受影响会话已全部停止".into();
                self.automation_call("verify", "auto_verify", None)?;
            }
            Phase::Switching => {
                if self.db.switch.is_some() {
                    return Err("认证切换还没完成；请停止自动流程并恢复当前登录");
                }
                if self.desktop.owner.as_deref() != Some(&run.target_owner)
                    || !self
                        .db
                        .accounts
                        .iter()
                        .any(|a| a.id == run.target && a.native)
                    || !self.desktop.connected
                    || !self.desktop.bound
                {
                    // A lost login acknowledgement is reconciled by polling the same server.
                    let until = *self
                        .automation
                        .switch_until
                        .get_or_insert(now() + SWITCH_WAIT);
                    if now() < until {
                        self.automation.message = "正在确认桌面已换到目标账号".into();
                        return Ok(());
                    }
                    self.automation.switch_until = None;
                    return Err("尚未确认目标身份，未接续任何会话");
                }
                self.automation.switch_until = None;
                if run.leave_source {
                    self.mark_relay_left(&run.source)?;
                }
                self.db.automation.run.as_mut().unwrap().phase = Phase::Resuming;
                self.save()?;
                self.automation.observation = None;
            }
            Phase::Resuming => {
                if let Some(task) = run.tasks.iter().find(|t| t.state == "paused") {
                    self.automation.message = "正在原会话逐个继续任务".into();
                    self.automation_call("resume", "auto_resume", Some(&task.thread_id))?;
                } else {
                    if run
                        .tasks
                        .iter()
                        .any(|t| !matches!(t.state.as_str(), "resumed" | "skipped"))
                    {
                        return Err("接续结果待确认，不会重复发送继续指令");
                    }
                    // Retire the connection-local receipt before admitting another batch.
                    self.automation_call("complete", "auto_cancel", None)?;
                }
            }
        }
        Ok(())
    }
    fn automation_call(
        &mut self,
        stage: &'static str,
        operation: &'static str,
        thread: Option<&str>,
    ) -> Result<()> {
        let run = self.db.automation.run.as_mut().unwrap();
        if stage == "pause" || stage == "resume" {
            let task = run
                .tasks
                .iter_mut()
                .find(|t| Some(t.thread_id.as_str()) == thread)
                .ok_or("缺少任务记录")?;
            task.state = if stage == "pause" {
                "interrupt_sent"
            } else {
                "resume_sent"
            }
            .into();
        }
        let params = json!({"batchId":run.id,"instance":run.instance,"threadId":thread});
        self.save()?; // Intent before any turn/interrupt or turn/start.
        let client = self.desktop.client();
        self.automation.job = Some(AutoJob {
            stage,
            handle: std::thread::spawn(move || client.call(operation, params)),
        });
        Ok(())
    }
    pub(super) fn automation_shutdown(&mut self) {
        if let Some(job) = self.automation.job.take() {
            let _ = job.handle.join();
        }
        if self.db.automation.run.is_some() {
            self.automation_attention("退出时自动流程已停止；重开后请核对桌面会话，不会重复执行");
        }
    }
}
fn decode_tasks(value: &Value) -> Result<Vec<Task>> {
    let tasks: Vec<Task> =
        serde_json::from_value(value["tasks"].clone()).map_err(|_| "桌面任务列表格式无效")?;
    let mut ids = std::collections::HashSet::new();
    if tasks.len() > 256
        || tasks.iter().any(|t| {
            !automation::valid_id(&t.thread_id)
                || !automation::valid_id(&t.turn_id)
                || !automation::valid_id(&t.resume_key)
                || !ids.insert(&t.thread_id)
                || t.resumed_turn_id
                    .as_ref()
                    .is_some_and(|id| !automation::valid_id(id))
                || !matches!(
                    t.state.as_str(),
                    "planned" | "interrupt_sent" | "paused" | "skipped" | "resume_sent" | "resumed"
                )
        })
    {
        return Err("桌面任务列表有无效或重复记录");
    }
    Ok(tasks)
}
