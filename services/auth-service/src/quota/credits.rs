//! Codex flexible usage. These credits are spent by Codex, never by the reset-card API.
use super::INTERVAL;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Funds {
    #[serde(alias = "hasCredits")]
    has_credits: bool,
    unlimited: bool,
    #[serde(default, deserialize_with = "decimal_balance")]
    balance: Option<String>,
}

// Keep exact decimal units across IPC. A positive fraction must not round to zero.
fn decimal_balance<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let mut balance = Option::<String>::deserialize(d)?;
    if let Some(text) = &mut balance {
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, "0"));
        if text.len() > 38
            || whole.is_empty()
            || fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(serde::de::Error::custom("invalid credit balance"));
        }
        if text.contains('.') {
            text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
        }
    }
    Ok(balance)
}

impl Funds {
    fn state(&self) -> CreditState {
        if self.unlimited {
            return CreditState::Available;
        }
        if let Some(amount) = &self.balance {
            if amount.starts_with('-') || !amount.bytes().any(|b| matches!(b, b'1'..=b'9')) {
                return CreditState::Empty;
            }
            if !self.has_credits {
                return CreditState::Restricted;
            }
        }
        if self.has_credits {
            CreditState::Available
        } else {
            CreditState::Empty
        }
    }
}

/// Notifications are sparse: a new spending restriction need not include the balance, or vice versa.
/// Stamps belong to the original reading, not to each subsequent desktop poll.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct CreditReadings {
    funds: Option<(u64, Funds)>,
    restricted: Option<(u64, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CreditState {
    Available,
    Empty,
    Restricted,
}

#[derive(Serialize)]
pub(crate) struct CreditStatus<'a> {
    pub state: CreditState,
    balance: Option<&'a str>,
    unlimited: bool,
    pub subscription_exhausted: bool,
}

impl CreditReadings {
    pub fn from_usage(body: &Value, at: u64) -> Self {
        Self::read(
            body,
            at,
            body["spend_control"]["reached"].as_bool(),
            body["rate_limit_reached_type"]["type"].as_str(),
        )
    }

    pub fn observe(&mut self, bucket: &Value, at: u64) {
        let update = Self::read(
            bucket,
            at,
            bucket["spendControlReached"].as_bool(),
            bucket["rateLimitReachedType"].as_str(),
        );
        self.merge(&update, 0);
    }

    fn read(bucket: &Value, at: u64, control: Option<bool>, reason: Option<&str>) -> Self {
        // Hitting a plan window by itself is precisely when personal credits can take over.
        let workspace_limit = matches!(
            reason,
            Some(
                "workspace_owner_credits_depleted"
                    | "workspace_member_credits_depleted"
                    | "workspace_owner_usage_limit_reached"
                    | "workspace_member_usage_limit_reached"
            )
        );
        Self {
            funds: serde_json::from_value::<Funds>(bucket["credits"].clone())
                .ok()
                .map(|funds| (at, funds)),
            restricted: (workspace_limit.then_some(true).or(control)).map(|hit| (at, hit)),
        }
    }

    /// An in-flight GET may finish after a more recent desktop update.
    pub fn merge(&mut self, update: &Self, since: u64) {
        if let Some((at, funds)) = &update.funds
            && *at >= since
            && self.funds.as_ref().is_none_or(|(old, _)| old <= at)
        {
            self.funds = Some((*at, funds.clone()));
        }
        if let Some((at, hit)) = update.restricted
            && at >= since
            && self.restricted.is_none_or(|(old, _)| old <= at)
        {
            self.restricted = Some((at, hit));
        }
    }

    pub fn status(&self, now: u64) -> Option<CreditStatus<'_>> {
        let fresh = |at| now.checked_sub(at).is_some_and(|age| age <= INTERVAL);
        let funds = self
            .funds
            .as_ref()
            .filter(|(at, _)| fresh(*at))
            .map(|(_, f)| f);
        let state = if self.restricted.is_some_and(|(at, hit)| hit && fresh(at)) {
            CreditState::Restricted
        } else {
            funds?.state()
        };
        Some(CreditStatus {
            state,
            balance: funds.and_then(|f| f.balance.as_deref()),
            unlimited: funds.is_some_and(|f| f.unlimited),
            subscription_exhausted: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decimal_credit_balances_do_not_pass_through_float_or_round_up() {
        for (balance, expected) in [
            ("0.0000", Some(CreditState::Empty)),
            ("-34.005", Some(CreditState::Empty)),
            ("0.0000000001", Some(CreditState::Available)),
            ("1.0000000000", Some(CreditState::Available)),
            ("999999999999999.00001", Some(CreditState::Available)),
            ("", None),
            ("1e5", None),
            ("NaN", None),
            ("-.", None),
            ("not-a-balance", None),
        ] {
            let data = CreditReadings::from_usage(
                &json!({"credits":{
                    "has_credits":true,"unlimited":false,"balance":balance
                }}),
                200,
            );
            assert_eq!(data.status(200).map(|s| s.state), expected, "{balance}");
        }
        let unlimited = CreditReadings::from_usage(
            &json!({"credits":{
                "has_credits":false,"unlimited":true,"balance":null
            }}),
            200,
        );
        assert_eq!(unlimited.status(200).unwrap().state, CreditState::Available);
    }

    #[test]
    fn sparse_credit_events_neither_clear_the_balance_nor_renew_its_age() {
        let mut credits = CreditReadings::from_usage(
            &json!({"credits":{
            "has_credits":true,"unlimited":false,"balance":"70"
        }, "spend_control":{"reached":true}}),
            150,
        );
        assert_eq!(credits.status(150).unwrap().state, CreditState::Restricted);
        credits.observe(&json!({"spendControlReached":false}), 151);
        credits.observe(&json!({"credits":null}), 340);
        assert_eq!(credits.status(450).unwrap().state, CreditState::Available);
        assert!(credits.status(451).is_none());
        credits.observe(
            &json!({"rateLimitReachedType":"workspace_owner_credits_depleted"}),
            452,
        );
        assert_eq!(credits.status(452).unwrap().state, CreditState::Restricted);
    }
}
