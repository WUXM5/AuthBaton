//! Codex desktop policy and durable operation records. Never contains credentials.
use crate::auto_order::Tools;
use crate::platform::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::thread::JoinHandle;

/// What an account does once its remaining primary quota reaches its own line.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    ResetFirst,
    SwitchFirst,
    ResetOnly,
    SwitchOnly,
}
impl Order {
    /// Spends a card because the account is at its line. One about to lapse is spent under any order.
    pub fn resets(self) -> bool {
        self != Order::SwitchOnly
    }
    pub fn switches(self) -> bool {
        self != Order::ResetOnly
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub order: Order,
    pub participate: bool,
    /// The account is depleted once its remaining primary quota is at or below this percent.
    pub below: u8,
    /// Leave the current Codex login in place while it can draw on its usage balance.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefer_credits: bool,
}
/// Each tool's relay is turned on and off on its own page (DB v9; v8 and older had one switch).
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Enabled {
    pub codex: bool,
    pub claude: bool,
}
impl Enabled {
    pub fn both(on: bool) -> Self {
        Self {
            codex: on,
            claude: on,
        }
    }
    pub fn on(self, provider: &str) -> bool {
        match provider {
            "codex" => self.codex,
            "claude" => self.claude,
            _ => false,
        }
    }
    pub fn any(self) -> bool {
        self.codex || self.claude
    }
    pub fn set(&mut self, provider: &str, on: bool) -> Result<()> {
        match provider {
            "codex" => self.codex = on,
            "claude" => self.claude = on,
            _ => return Err("自动接力只支持 Codex 和 Claude"),
        }
        Ok(())
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub enabled: Enabled,
    pub accounts: Vec<Rule>,
}
impl Config {
    /// One-time storage migration from the two-threshold format (DB v7 and older; v4 and older
    /// also kept one global order). Each account keeps its earliest old trigger as its single
    /// line, and an account without automatic reset becomes switch-only, so no credit is newly
    /// authorised by the upgrade. Live IPC only accepts the current format.
    pub fn from_legacy(value: Value, version: u64) -> Result<Self> {
        #[derive(Deserialize, Clone, Copy)]
        #[serde(rename_all = "snake_case")]
        enum LegacyOrder {
            ResetFirst,
            SwitchFirst,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyRule {
            id: String,
            order: Option<LegacyOrder>,
            participate: bool,
            reset_below: Option<u8>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyConfig {
            enabled: bool,
            order: Option<LegacyOrder>,
            switch_below: u8,
            accounts: Vec<LegacyRule>,
        }
        const INVALID: &str = "旧版额度策略格式无效，未覆盖原内容";
        let old: LegacyConfig = serde_json::from_value(value).map_err(|_| INVALID)?;
        let (global, switch_below) = (old.order, old.switch_below);
        let accounts = old
            .accounts
            .into_iter()
            .map(|r| {
                let order = if version <= 4 {
                    global.filter(|_| r.order.is_none())
                } else {
                    r.order.filter(|_| global.is_none())
                }
                .ok_or(INVALID)?;
                Ok(Rule {
                    id: r.id,
                    order: match (r.reset_below, order) {
                        (None, _) => Order::SwitchOnly,
                        (Some(_), LegacyOrder::ResetFirst) => Order::ResetFirst,
                        (Some(_), LegacyOrder::SwitchFirst) => Order::SwitchFirst,
                    },
                    participate: r.participate,
                    prefer_credits: false,
                    below: r.reset_below.map_or(switch_below, |v| v.max(switch_below)),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let config = Self {
            enabled: Enabled::both(old.enabled),
            accounts,
        };
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        if self.accounts.len() > 32 {
            return Err("最多设置 32 个账号");
        }
        for rule in &self.accounts {
            if !valid_id(&rule.id) || !seen.insert(&rule.id) || rule.below > 99 {
                return Err("账号策略包含重复账号或无效见底线（须为 0–99%）");
            }
        }
        Ok(())
    }
}
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Observation {
    pub remaining: f64,
    pub checked_at: u64,
    pub expires_at: u64,
}
impl Observation {
    pub fn fresh(&self, time: u64) -> bool {
        self.remaining.is_finite()
            && (0.0..=100.0).contains(&self.remaining)
            && self.checked_at <= time
            && time - self.checked_at <= 300
            && self.expires_at > time
    }
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Preparing,
    Pausing,
    Verifying,
    Switching,
    Resuming,
    Cancelling,
    Attention,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub thread_id: String,
    pub turn_id: String,
    pub resume_key: String,
    pub state: String,
    pub resumed_turn_id: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub source: String,
    pub target: String,
    pub source_owner: String,
    pub target_owner: String,
    pub instance: String,
    pub phase: Phase,
    pub tasks: Vec<Task>,
    pub created_at: u64,
    pub cancel_requested: bool,
    /// Explicit removal. Equal source/target means stop the approved turns without changing
    /// the login. Such a batch never sends turn/start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leave_source: bool,
    /// The source's latch that the batch's switch latch replaced, put back if the batch ends
    /// without having switched.
    #[serde(default)]
    pub earlier_latch: Option<Latch>,
}
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum LatchKind {
    #[default]
    Reset,
    Switch,
}
/// One low-quota episode per account: a reset is spent at most once, and a switch away ends the
/// episode. Only a newer successful observation above `threshold` releases it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Latch {
    /// The reset request, or the switch batch that handled the episode.
    pub request_id: String,
    pub created_at: u64,
    /// When the episode began. `created_at` moves on as a reset finishes or the login leaves; this
    /// stays. A latch saved before it was kept says 0: any card may have been spent in its episode.
    #[serde(default)]
    pub since: u64,
    pub threshold: u8,
    #[serde(default)]
    pub kind: LatchKind,
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub config: Config,
    /// An explicit Code selection outside the relay. It can hand off once at zero,
    /// but is never a queue member, a reset candidate or a destination.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manual_code: Option<String>,
    pub run: Option<Run>,
    #[serde(alias = "reset_latches")]
    pub latches: HashMap<String, Latch>,
    pub last_message: String,
    pub last_at: Option<u64>,
    pub retired_batch: Option<String>,
    /// Each tool's queue follows the week resets (DB v10): Claude's on, Codex's off unless chosen.
    pub auto_order: Enabled,
    /// Until when a tool keeps the person's order after they dragged it or switched by hand.
    pub hold_until: Tools<Option<u64>>,
    /// When each tool's signed-in account last changed, whoever changed it.
    pub last_switch: Tools<Option<u64>>,
    /// Claude's relay was on before auto order came (DB v9): tell the person once.
    pub order_notice: bool,
    /// Each account's burn, from successful quota readings.
    pub rates: HashMap<String, crate::auto_order::Rates>,
    /// Local Claude demand across logins. Older databases seed this from local activity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_demand: Option<crate::claude_capacity::Demand>,
    /// The Claude account last left to keep its quota as a backup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_reserve: Option<Reserve>,
    /// When Claude Code last used Fable, to within ten minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fable_at: Option<u64>,
    /// Switches the queue made on its own, newest last, for the record.
    pub records: Vec<Record>,
}
/// An account the queue left while quota was short, until the week it was in resets.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Reserve {
    pub id: String,
    pub until: u64,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            config: Config::default(),
            manual_code: None,
            run: None,
            latches: HashMap::new(),
            last_message: String::new(),
            last_at: None,
            retired_batch: None,
            auto_order: Enabled {
                codex: false,
                claude: true,
            },
            hold_until: Tools::default(),
            last_switch: Tools::default(),
            order_notice: false,
            rates: HashMap::new(),
            claude_demand: None,
            claude_reserve: None,
            fable_at: None,
            records: vec![],
        }
    }
}
/// Why the queue moved a login on its own, beside the reset attempts in the record.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Back to an account ahead, or back into the queue after a manual Code login ran out.
    SwitchBack,
    /// At the line, a card kept because its window resets soon anyway; switched instead.
    CardKept,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub provider: String,
    pub reason: Reason,
    /// The account the record is about: the one switched back to, or the one whose card was kept.
    pub account_id: String,
    pub account_label: String,
    pub at: u64,
    pub message: String,
}
/// Records kept; older ones fall away.
pub const RECORDS: usize = 200;
pub struct Job {
    pub stage: &'static str,
    pub handle: JoinHandle<Result<Value>>,
}
/// Short-lived plan returned by a read-only Codex probe. The UI sees only its nonce and count.
pub struct LeaveProbe {
    pub id: String,
    pub source: String,
    pub owner: String,
    pub instance: String,
    pub until: u64,
    pub result: Option<Result<Vec<Task>>>,
}
#[derive(Default)]
pub struct Runtime {
    pub leave_probe: Option<LeaveProbe>,
    pub job: Option<Job>,
    pub next_check: u64,
    /// A desktop refusal or error enforces its wait even if fresh usage arrives.
    pub check_deferred: bool,
    pub message: String,
    pub observation: Option<(String, Observation)>,
    pub account_messages: HashMap<String, String>,
    pub retry_after: HashMap<String, u64>,
    /// How long a relay switch waits for the desktop to show the target before asking the person to
    /// check. A login whose reply was lost is finished by the desktop poll meanwhile.
    pub switch_until: Option<u64>,
    /// Each tool's signed-in account as last seen, to notice a switch; None before the first look.
    pub seen: Option<Tools<Option<String>>>,
    /// Each tool's queue as last placed, how accounts moved in its last automatic reorder, and when.
    pub placed: HashMap<String, Vec<String>>,
    pub moves: HashMap<String, &'static str>,
    pub moved_at: HashMap<String, u64>,
    /// The last reading of each account, to learn its burn from the next one.
    pub samples: HashMap<String, crate::auto_order::Reading>,
    /// Last local request observed on the default Code login, never a background quota poll.
    pub code_activity: Option<(String, u64)>,
    /// No switch back for a tool before this, once one was tried.
    pub back_after: HashMap<String, u64>,
    /// Records written once their tool's signed-in account is the target (a desktop switch lands
    /// after the call returns), with the target and how long to wait for it.
    pub note: Vec<(Record, String, u64)>,
    /// When the queues' order was last looked at.
    pub placed_at: u64,
    /// A Codex turn was running when a switch back last looked, and when that was: the rollouts are
    /// read at most once a minute while a switch back waits for them.
    pub codex_busy: bool,
    pub codex_checked_at: u64,
    /// A switch a person asked for, per tool: the target and until when it may land. The hold starts
    /// once the signed-in account is that target.
    pub pending_hold: HashMap<String, (String, u64)>,
}

#[derive(PartialEq, Debug)]
pub enum Action {
    Reset(String),
    Switch(String),
    None,
}
pub fn decide(order: Order, reset: Option<String>, target: Option<String>) -> Action {
    let (reset, target) = (reset.map(Action::Reset), target.map(Action::Switch));
    match order {
        Order::ResetFirst => reset.or(target),
        Order::SwitchFirst => target.or(reset),
        Order::ResetOnly => reset,
        Order::SwitchOnly => target,
    }
    .unwrap_or(Action::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_and_unknown_observations() {
        assert_eq!(
            decide(Order::ResetFirst, Some("credit".into()), Some("b".into())),
            Action::Reset("credit".into())
        );
        assert_eq!(
            decide(Order::SwitchFirst, Some("credit".into()), Some("b".into())),
            Action::Switch("b".into())
        );
        assert_eq!(
            decide(Order::SwitchFirst, Some("credit".into()), None),
            Action::Reset("credit".into())
        );
        assert_eq!(
            decide(Order::ResetOnly, None, Some("b".into())),
            Action::None
        );
        assert_eq!(
            decide(Order::SwitchOnly, Some("credit".into()), None),
            Action::None
        );
        assert!(
            !Observation {
                remaining: f64::NAN,
                checked_at: 1,
                expires_at: 999
            }
            .fresh(2)
        );
        assert!(
            !Observation {
                remaining: 0.,
                checked_at: 1,
                expires_at: 999
            }
            .fresh(302)
        );
        assert!(
            !Observation {
                remaining: 0.,
                checked_at: 3,
                expires_at: 999
            }
            .fresh(2)
        );
        assert!(
            !Observation {
                remaining: 0.,
                checked_at: 1,
                expires_at: 2
            }
            .fresh(2)
        );
    }
}
