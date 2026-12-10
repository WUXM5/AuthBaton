//! The quota summary the language server returns (`RetrieveUserQuotaSummary`, the same one the
//! desktop's settings show): model groups, each with its windows (a week, often five hours too),
//! and banked resets that put a group's windows back to full. Groups differ by plan: one account
//! seen 12-07 had only a weekly Gemini window, another Gemini and "Claude and GPT", each with a
//! week and five hours. A window that has not started (full) still comes with a reset time, but a
//! rolling one, the time of reading plus the window's length (seen 12-08); it is dropped here, so
//! a reset time always means the window is counting, as with Claude.
use crate::platform::Result;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Span {
    Five,
    Week,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Window {
    pub id: String,
    pub span: Span,
    /// Percent left, 0–100.
    pub remaining: f64,
    pub resets_at: Option<u64>,
    /// Does not apply now (the five-hour window while the week is spent).
    pub disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Group {
    /// Stable key from the bucket IDs (`gemini`, `3p`).
    pub key: String,
    pub name: String,
    pub models: Vec<String>,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Banked {
    pub id: String,
    pub label: String,
    pub count: u32,
    pub expires_at: Option<u64>,
    pub claimable: bool,
    /// Why it cannot be used now, in the window's words.
    pub ineligible: Option<String>,
    /// The windows it resets; empty means all of them.
    pub buckets: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Summary {
    pub groups: Vec<Group>,
    pub resets: Vec<Banked>,
}

impl Group {
    pub fn window(&self, span: Span) -> Option<&Window> {
        self.windows.iter().find(|w| w.span == span)
    }
    /// The windows that apply now.
    pub fn live(&self) -> impl Iterator<Item = &Window> {
        self.windows
            .iter()
            .filter(|w| !w.disabled && w.span != Span::Other)
    }
    /// The least left among the windows that apply.
    pub fn least(&self) -> Option<f64> {
        self.live().map(|w| w.remaining).reduce(f64::min)
    }
    /// Five hours and week, as the queue's ordering reads an account.
    pub fn reading(&self, checked_at: u64) -> crate::auto_order::Reading {
        let window = |span| {
            self.window(span)
                .filter(|w| !w.disabled)
                .map(|w| crate::auto_order::Window {
                    remaining: w.remaining,
                    resets_at: w.resets_at,
                })
        };
        crate::auto_order::Reading {
            checked_at,
            five: window(Span::Five),
            week: window(Span::Week),
        }
    }
}

impl Summary {
    pub fn group(&self, key: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.key == key)
    }
    /// A claimable reset that gives something back in `group`, the one that expires first.
    pub fn claimable_for(&self, group: &str) -> Option<&Banked> {
        self.resets
            .iter()
            .filter(|r| r.claimable && r.count > 0 && self.reset_helps(r, group))
            .min_by_key(|r| r.expires_at.unwrap_or(u64::MAX))
    }
    /// Whether a reset would give back anything in `group`: one of its windows it covers is used.
    pub fn reset_helps(&self, reset: &Banked, group: &str) -> bool {
        self.group(group).is_some_and(|g| {
            g.live().any(|w| {
                w.remaining < 100.0 && (reset.buckets.is_empty() || reset.buckets.contains(&w.id))
            })
        })
    }
}

/// Accepts the language server's `{"response": {...}}` or the summary itself.
pub fn parse(value: &Value) -> Result<Summary> {
    let summary = value.get("response").unwrap_or(value);
    if !summary.is_object() {
        return Err("Antigravity 额度格式无效");
    }
    let mut groups = vec![];
    for group in summary["groups"].as_array().into_iter().flatten() {
        let windows: Vec<Window> = group["buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(window)
            .collect();
        let name = text(&group["displayName"]).unwrap_or_default();
        let key = windows
            .first()
            .and_then(|w| w.id.split('-').next())
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| slug(&name));
        if key.is_empty() || windows.is_empty() {
            continue;
        }
        let models = text(&group["description"])
            .and_then(|d| {
                d.split_once(':')
                    .map(|(_, list)| list.trim().trim_end_matches('.').to_string())
            })
            .map(|list| {
                list.split(',')
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        groups.push(Group {
            key,
            name,
            models,
            windows,
        });
    }
    let resets = summary["bankedResets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(banked)
        .collect();
    Ok(Summary { groups, resets })
}

fn window(bucket: &Value) -> Option<Window> {
    let id = text(&bucket["bucketId"])?;
    let span = match bucket["window"].as_str() {
        Some("5h") => Span::Five,
        Some("weekly") => Span::Week,
        _ => Span::Other,
    };
    let fraction = bucket["remainingFraction"]
        .as_f64()
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    // Any use leaves a full window (one warm-up turn takes about 0.00003 of five hours).
    let started = fraction < 1.0 - 1e-6;
    Some(Window {
        id,
        span,
        remaining: (fraction * 10000.0).round() / 100.0,
        resets_at: bucket["resetTime"]
            .as_str()
            .and_then(crate::resets::parse_expiry)
            .filter(|_| started),
        disabled: bucket["disabled"].as_bool().unwrap_or(false),
    })
}

fn banked(reset: &Value) -> Option<Banked> {
    let id = text(&reset["resetId"])?;
    let count = match &reset["remainingCount"] {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
    .unwrap_or(0)
    .min(u32::MAX as u64) as u32;
    Some(Banked {
        label: text(&reset["displayLabel"]).unwrap_or_else(|| "重置卡".into()),
        count,
        expires_at: reset["expireTime"]
            .as_str()
            .and_then(crate::resets::parse_expiry),
        claimable: reset["claimable"].as_bool().unwrap_or(false),
        ineligible: reset["ineligibleReason"].as_str().and_then(ineligible),
        buckets: reset["bucketIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b.as_str().map(str::to_string))
            .collect(),
        id,
    })
}

fn ineligible(reason: &str) -> Option<String> {
    Some(
        match reason.rsplit("_REASON_").next().unwrap_or(reason) {
            "UNSPECIFIED" | "" => return None,
            "USAGE_BELOW_THRESHOLD" => "用量还没到能用重置卡的程度",
            "PLAN_MANAGER_ONLY" => "只有套餐管理员能用",
            _ => "现在不能用",
        }
        .into(),
    )
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .map(str::to_string)
}

fn slug(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(24)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Shapes seen 12-07 (two accounts), with synthetic values.
    pub(crate) fn two_groups() -> Value {
        json!({"response":{"groups":[
            {"displayName":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Hydrogen",
             "buckets":[
                {"bucketId":"gemini-weekly","displayName":"Weekly Limit Remaining","window":"weekly","remainingFraction":0.0615,"resetTime":"2026-12-12T23:47:37Z"},
                {"bucketId":"gemini-5h","displayName":"Five Hour Limit Remaining","window":"5h","remainingFraction":0.9673,"resetTime":"2026-12-07T14:26:02Z"}]},
            {"displayName":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5",
             "buckets":[
                {"bucketId":"3p-weekly","window":"weekly","remainingFraction":0,"resetTime":"2026-12-10T02:49:47Z"},
                {"bucketId":"3p-5h","window":"5h","remainingFraction":1,"disabled":true}]}],
            "bankedResets":[
                {"resetId":"r-later","displayLabel":"Weekly reset","remainingCount":1,"expireTime":"2026-12-20T00:00:00Z","claimable":true,"bucketIds":["3p-weekly"]},
                {"resetId":"r-soon","displayLabel":"Weekly reset","remainingCount":"2","expireTime":"2026-12-09T00:00:00Z","claimable":true},
                {"resetId":"r-no","remainingCount":1,"claimable":false,"ineligibleReason":"QUOTA_SUMMARY_BANKED_RESET_INELIGIBLE_REASON_USAGE_BELOW_THRESHOLD"}],
            "description":"Within each group, models share a weekly limit."}})
    }

    #[test]
    fn reads_groups_windows_and_resets() {
        let s = parse(&two_groups()).unwrap();
        assert_eq!(s.groups.len(), 2);
        let gemini = s.group("gemini").unwrap();
        assert_eq!(gemini.models, ["Gemini 4 Neon", "Gemini 4 Hydrogen"]);
        assert_eq!(gemini.window(Span::Week).unwrap().remaining, 6.15);
        assert_eq!(
            gemini.window(Span::Five).unwrap().resets_at,
            Some(1796653562)
        );
        let third = s.group("3p").unwrap();
        assert!(third.window(Span::Five).unwrap().disabled);
        assert_eq!(third.least(), Some(0.0));
        // r-soon covers everything; r-later only Claude and GPT, so it is never Gemini's card.
        assert_eq!(s.claimable_for("gemini").unwrap().id, "r-soon");
        assert_eq!(s.claimable_for("3p").unwrap().id, "r-soon");
        assert_eq!(s.resets[1].count, 2);
        assert_eq!(
            s.resets[2].ineligible.as_deref(),
            Some("用量还没到能用重置卡的程度")
        );
        assert!(s.reset_helps(&s.resets[0], "3p"));
        assert!(!s.reset_helps(&s.resets[0], "gemini"));
        assert!(s.reset_helps(&s.resets[1], "gemini"));
    }

    #[test]
    fn a_full_window_drops_its_rolling_reset_time() {
        let read = |fraction: f64| {
            parse(&json!({"groups":[{"displayName":"Gemini Models","buckets":[
                {"bucketId":"gemini-5h","window":"5h","remainingFraction":fraction,"resetTime":"2026-12-07T19:00:00Z"}]}]}))
            .unwrap()
            .groups[0]
                .windows[0]
                .clone()
        };
        let idle = read(1.0);
        assert_eq!((idle.remaining, idle.resets_at), (100.0, None));
        // Just warmed: still 100.00 to two places, but counting.
        let warmed = read(0.99996);
        assert_eq!(warmed.remaining, 100.0);
        assert!(warmed.resets_at.is_some());
    }

    #[test]
    fn a_weekly_only_plan_and_a_bare_summary_both_read() {
        let s = parse(&json!({"groups":[{"displayName":"Gemini Models","buckets":[
            {"bucketId":"gemini-weekly","window":"weekly","remainingFraction":0.6753,"resetTime":"2026-12-14T08:21:24Z"}]}]}))
        .unwrap();
        let g = s.group("gemini").unwrap();
        assert!(g.window(Span::Five).is_none());
        let reading = g.reading(100);
        assert!(reading.five.is_none());
        assert_eq!(reading.week.unwrap().remaining, 67.53);
        assert!(s.claimable_for("gemini").is_none());
        assert!(parse(&json!("x")).is_err());
    }
}
