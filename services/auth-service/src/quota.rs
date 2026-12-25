//! Read-only subscription usage. Workers receive access credentials only, never a refresh writer.
#[cfg(test)]
use crate::codex_api::Response;
use crate::codex_api::{Access, Request, Transport};
use crate::platform::Result;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::thread::JoinHandle;

mod credits;
pub(crate) use credits::{CreditReadings, CreditState, CreditStatus};

pub const INTERVAL: u64 = 300;
/// The wait after a reading: asked for again before it turns stale (`INTERVAL`, as the strategy
/// reads it), since queries run one at a time and each takes a second or two.
const REFRESH: u64 = INTERVAL - 15;
const CACHE_TTL: u64 = 600;
/// Shortest wait for an account nearing its strategy line. Going lower risks the usage
/// endpoint's rate limit, which stops queries for 15 minutes.
const MIN_INTERVAL: u64 = 30;
/// The wait after Claude's usage endpoint limits its queries without naming one (or naming zero),
/// and the longest one it may ask for.
const LIMITED: u64 = 900;
const LIMITED_MAX: u64 = 3600;
/// How long to wait after the n-th 403 in a row. The endpoint answers so when it does not take the
/// place the request comes from, mostly the proxy's exit: another may be in use seconds later. It
/// does not say the login is refused.
pub fn refused_wait(times: u32) -> u64 {
    (MIN_INTERVAL << times.saturating_sub(1).min(4)).min(INTERVAL)
}
const REFUSED: &str = "网络连接失败，稍后自动重试";
/// Readings this old no longer shape the burn rate; long enough that whole-percent steps average out.
const LOOKBACK: u64 = 600;

#[derive(Clone, Default, Serialize)]
pub struct Window {
    label: String,
    used_percent: f64,
    resets_at: Option<u64>,
    resets_at_iso: Option<String>,
    scope: Option<String>,
    kind: Option<String>,
    expires: bool,
    /// Which of Codex's core windows this is, for the reading reported to a credential center.
    #[serde(skip)]
    slot: Option<&'static str>,
}

fn bucket_windows(value: &Value, scope: Option<String>, kind: Option<String>) -> Vec<Window> {
    let mut result = Vec::new();
    for (key, fallback, slot) in [
        ("primary_window", "主要窗口", "primary"),
        ("secondary_window", "次要窗口", "secondary"),
    ] {
        let window = &value[key];
        if window.is_null() {
            continue;
        }
        let Some(used) = window["used_percent"]
            .as_f64()
            .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
        else {
            continue;
        };
        let label = match window["limit_window_seconds"].as_u64() {
            Some(seconds) if seconds > 0 && seconds % 86400 == 0 => {
                format!("{} 天窗口", seconds / 86400)
            }
            Some(seconds) if seconds > 0 && seconds % 3600 == 0 => {
                format!("{} 小时窗口", seconds / 3600)
            }
            Some(seconds) if seconds > 0 && seconds % 60 == 0 => {
                format!("{} 分钟窗口", seconds / 60)
            }
            _ => fallback.into(),
        };
        result.push(Window {
            label,
            used_percent: used,
            resets_at: window["reset_at"].as_u64(),
            scope: scope.clone(),
            kind: kind.clone(),
            slot: scope.is_none().then_some(slot),
            ..Window::default()
        });
    }
    result
}
fn windows(value: &Value) -> Result<Vec<Window>> {
    let mut result = bucket_windows(&value["rate_limit"], None, None);
    result.extend(bucket_windows(
        &value["code_review_rate_limit"],
        Some("代码审查".into()),
        Some("feature".into()),
    ));
    if let Some(extra) = value["additional_rate_limits"].as_array() {
        for limit in extra.iter().take(64) {
            let name =
                safe_label(&limit["limit_name"]).or_else(|| safe_label(&limit["metered_feature"]));
            let model = safe_label(&limit["normal_model_slug"]);
            if let Some(name) = name.or_else(|| model.clone()) {
                let scope = match &model {
                    Some(model) if *model != name => format!("{name} · {model}"),
                    _ => name,
                };
                result.extend(bucket_windows(
                    &limit["rate_limit"],
                    Some(scope),
                    Some(if model.is_some() { "model" } else { "feature" }.into()),
                ));
            }
        }
    }
    if result.is_empty() {
        return Err("未返回可用额度窗口");
    }
    Ok(result)
}

struct Outcome {
    state: &'static str,
    message: &'static str,
    windows: Vec<Window>,
    delay: u64,
    credits: CreditReadings,
    reset_credits: Option<crate::resets::Credits>,
    claude_resets: Option<crate::claude_resets::Status>,
    /// The Retry-After of a limited query, as it came.
    retry_after: Option<u64>,
}
impl Outcome {
    fn failure(state: &'static str, message: &'static str) -> Self {
        Self {
            state,
            message,
            windows: vec![],
            delay: INTERVAL,
            credits: CreditReadings::default(),
            reset_credits: None,
            claude_resets: None,
            retry_after: None,
        }
    }
}
fn safe_label(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 80 && !s.chars().any(char::is_control))
        .map(str::to_owned)
}
/// Windows from a Claude `GET /api/oauth/usage` body. Same shape the account card already shows.
pub(crate) fn parse_claude_usage(value: &Value) -> Result<Vec<Window>> {
    claude_windows(value)
}

fn claude_windows(value: &Value) -> Result<Vec<Window>> {
    let mut result = Vec::new();
    let mut keys = Vec::new();
    if let Some(object) = value.as_object() {
        for (key, window) in object {
            if matches!(key.as_str(), "limits" | "extra_usage") {
                continue;
            }
            let Some(used) = window["utilization"]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
            else {
                continue;
            };
            let (label, scope, kind) = match key.as_str() {
                "five_hour" => ("5 小时窗口".into(), None, None),
                "seven_day" => ("7 天窗口".into(), None, None),
                "seven_day_opus" => ("7 天窗口".into(), Some("Opus".into()), Some("model".into())),
                "seven_day_sonnet" => (
                    "7 天窗口".into(),
                    Some("Sonnet".into()),
                    Some("model".into()),
                ),
                "seven_day_oauth_apps" => (
                    "7 天窗口".into(),
                    Some("OAuth 应用".into()),
                    Some("feature".into()),
                ),
                "cinder_cove" => (
                    "一次性额度".into(),
                    Some("Claude Code / Cowork".into()),
                    Some("feature".into()),
                ),
                _ => {
                    let Some(name) = safe_label(&Value::String(key.clone())) else {
                        continue;
                    };
                    ("独立窗口".into(), Some(name), Some("feature".into()))
                }
            };
            keys.push(key.clone());
            result.push(Window {
                label,
                used_percent: used,
                resets_at: window["resets_at"]
                    .as_str()
                    .and_then(crate::resets::parse_expiry),
                resets_at_iso: safe_label(&window["resets_at"]),
                scope,
                kind,
                expires: key == "cinder_cove",
                slot: None,
            });
        }
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(limits) = value["limits"].as_array() {
        for limit in limits.iter().take(64) {
            let Some(used) = limit["percent"]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
            else {
                continue;
            };
            let model = safe_label(&limit["scope"]["model"]["display_name"]);
            let surface = safe_label(&limit["scope"]["surface"]["display_name"]);
            let scope = [model.clone(), surface.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            if scope.is_empty() {
                continue;
            }
            let Some(group) = safe_label(&limit["group"]) else {
                continue;
            };
            if !seen.insert((group.clone(), scope.clone())) {
                continue;
            }
            let label = match group.as_str() {
                "weekly" => "7 天窗口".into(),
                "daily" => "1 天窗口".into(),
                _ => group.clone(),
            };
            let window = Window {
                label,
                used_percent: used,
                resets_at_iso: safe_label(&limit["resets_at"]),
                scope: Some(scope),
                kind: Some(
                    if surface.is_some() {
                        "feature"
                    } else {
                        "model"
                    }
                    .into(),
                ),
                ..Window::default()
            };
            // A scoped model week supersedes its legacy alias; model+surface is a separate limit.
            let legacy = model
                .as_ref()
                .map(|m| format!("seven_day_{}", m.to_ascii_lowercase()));
            if group == "weekly"
                && surface.is_none()
                && let Some(index) = legacy.and_then(|k| keys.iter().position(|v| *v == k))
            {
                result[index] = window;
            } else {
                result.push(window);
            }
        }
    }
    if value["extra_usage"]["is_enabled"] == true
        && let Some(used) = value["extra_usage"]["utilization"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
    {
        result.push(Window {
            label: "每月额外用量".into(),
            scope: Some("额外消费".into()),
            kind: Some("feature".into()),
            used_percent: used,
            ..Window::default()
        });
    }
    if result.is_empty() {
        Err("未返回可用额度窗口")
    } else {
        Ok(result)
    }
}

pub struct ClaudeAccess {
    pub(crate) token: String,
    pub(crate) expires_at: Option<u64>,
}
impl ClaudeAccess {
    pub fn from_bundle(bundle: &crate::credentials::Bundle) -> Result<Self> {
        if bundle.provider != "claude" {
            return Err("此入口仅支持 Claude");
        }
        let metadata = bundle.access_metadata()?;
        let token = bundle.credential["accessToken"].as_str().unwrap();
        if token.chars().any(char::is_control) {
            return Err("额度查询凭据包含无效字符");
        }
        Ok(Self {
            token: token.into(),
            expires_at: metadata.expires_at,
        })
    }
}
/// `get` sends the usage GET with this access: the status, the body and the Retry-After.
fn query_claude(
    access: ClaudeAccess,
    get: impl FnOnce(&str) -> Result<(u16, Value, Option<u64>)>,
    time: u64,
) -> Outcome {
    if access.expires_at.is_some_and(|expiry| expiry <= time) {
        return Outcome::failure(
            "expired",
            "Access 已到期，等认证更新后再查；额度查询不会续期",
        );
    }
    match get(&access.token) {
        Ok((200, body, _)) => match claude_windows(&body) {
            Ok(windows) => Outcome {
                state: "ready",
                message: "额度已检查",
                windows,
                delay: INTERVAL,
                credits: CreditReadings::default(),
                reset_credits: None,
                claude_resets: Some(crate::claude_resets::parse(&body)),
                retry_after: None,
            },
            Err(_) => Outcome::failure("unavailable", "未返回有效额度，缺失窗口不算零用量"),
        },
        Ok((401, ..)) => Outcome::failure(
            "unauthorized",
            "额度接口未接受现有凭据；请检查认证，本次未续期",
        ),
        Ok((403, ..)) => Outcome::failure("forbidden", REFUSED),
        // Never sooner than an ordinary query would be.
        Ok((429, _, retry_after)) => Outcome {
            delay: retry_after
                .filter(|&wait| wait > 0)
                .map_or(LIMITED, |wait| wait.clamp(INTERVAL, LIMITED_MAX)),
            retry_after,
            ..Outcome::failure("rate_limited", "额度查询被限流，稍后自动重试")
        },
        _ => Outcome::failure("retry", "额度服务暂不可用，稍后重试"),
    }
}
fn query(access: Access, transport: Transport, time: u64) -> Outcome {
    if access.expired(time) {
        return Outcome::failure(
            "expired",
            "Access 已到期，等认证更新后再查；额度查询不会续期",
        );
    }
    match transport(&access, &Request::Usage) {
        Ok(response) => match response.status {
            200 => {
                let details = transport(&access, &Request::ResetCredits)
                    .ok()
                    .filter(|result| result.status == 200)
                    .map(|result| result.body)
                    .unwrap_or(Value::Null);
                let reset_credits = crate::resets::Credits::parse(&details, &response.body);
                let credits = CreditReadings::from_usage(&response.body, time);
                let windows = match windows(&response.body) {
                    Ok(windows) => windows,
                    // Credit-only accounts have no subscription window to rank or relay on.
                    Err(_) if credits.status(time).is_some() => vec![],
                    Err(_) => {
                        return Outcome::failure(
                            "unavailable",
                            "额度响应缺少有效窗口，未知额度不当作可用",
                        );
                    }
                };
                Outcome {
                    state: "ready",
                    message: "额度已更新",
                    windows,
                    delay: INTERVAL,
                    credits,
                    reset_credits,
                    claude_resets: None,
                    retry_after: None,
                }
            }
            401 => Outcome::failure(
                "unauthorized",
                "额度接口未接受现有凭据；等待认证更新，未将账号判为失效",
            ),
            403 => Outcome::failure("forbidden", REFUSED),
            429 => Outcome {
                delay: response.retry_after.unwrap_or(900).max(900),
                retry_after: response.retry_after,
                ..Outcome::failure("rate_limited", "额度查询被限流，稍后自动重试")
            },
            _ => Outcome::failure("retry", "额度服务暂不可用，稍后自动重试"),
        },
        Err(_) => Outcome::failure("retry", "额度查询网络异常或超时，稍后自动重试"),
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CreditCheck {
    #[default]
    Idle,
    Requested,
    Verified,
}

/// What the last response to a model request said of a Claude account's two core windows. It is
/// as good as a query for them, and says nothing of anything else a query reads (Fable, cards).
#[derive(Clone, Copy)]
struct Live {
    /// When that request was sent.
    at: u64,
    /// Used percent of the five-hour and the seven-day window.
    used: [f64; 2],
}

#[derive(Clone, Serialize)]
pub struct Snapshot {
    state: &'static str,
    message: &'static str,
    windows: Vec<Window>,
    checked_at: Option<u64>,
    attempted_at: Option<u64>,
    next_update: u64,
    /// The endpoint limits this account's queries until then.
    limited_until: Option<u64>,
    /// The connection failed (a 403): asked again then.
    retry_at: Option<u64>,
    refreshing: bool,
    /// Asked for by the user and waiting for the scheduler; reported as refreshing so the UI
    /// does not fall back to idle between the request and the job start.
    #[serde(skip)]
    queued: bool,
    /// The query under way was asked for, not only due.
    #[serde(skip)]
    asked: bool,
    /// The relay line for this account when its query starts.
    #[serde(skip)]
    line: Option<f64>,
    /// Recent (time, remaining %) samples for Codex's primary/secondary
    /// or Claude's five-hour/weekly windows, respectively.
    #[serde(skip)]
    readings: [Vec<(u64, f64)>; 2],
    /// Queries answered 403 in a row.
    #[serde(skip)]
    refused: u32,
    #[serde(skip)]
    live: Option<Live>,
    /// A card was used on the account then: a request sent earlier may still answer with the
    /// numbers from before.
    #[serde(skip)]
    live_after: u64,
    #[serde(skip)]
    credits: CreditReadings,
    #[serde(skip)]
    credit_check: CreditCheck,
    reset_credits: Option<crate::resets::Credits>,
    claude_resets: Option<crate::claude_resets::Status>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            state: "pending",
            message: "等待首次额度查询",
            windows: vec![],
            checked_at: None,
            attempted_at: None,
            next_update: 0,
            limited_until: None,
            retry_at: None,
            refreshing: false,
            queued: false,
            asked: false,
            line: None,
            readings: Default::default(),
            refused: 0,
            live: None,
            live_after: 0,
            credits: CreditReadings::default(),
            credit_check: CreditCheck::Idle,
            reset_credits: None,
            claude_resets: None,
        }
    }
}
impl Snapshot {
    /// The core windows as a model response later than the last successful query gave them. A
    /// response names no reset time: the query's holds until it passes.
    fn live_windows(&self) -> Option<(u64, Vec<Window>)> {
        let live = self
            .live
            .filter(|live| self.checked_at.is_none_or(|checked| live.at > checked))?;
        let windows = ["5 小时窗口", "7 天窗口"]
            .into_iter()
            .zip(live.used)
            .map(|(label, used_percent)| {
                let known = core_windows(&self.windows)
                    .find(|w| w.label == label && w.resets_at.is_some_and(|at| at > live.at));
                Window {
                    label: label.into(),
                    used_percent,
                    resets_at: known.and_then(|w| w.resets_at),
                    resets_at_iso: known.and_then(|w| w.resets_at_iso.clone()),
                    ..Window::default()
                }
            })
            .collect();
        Some((live.at, windows))
    }
    /// Remaining percent of the Fable week, where the account reports one.
    fn fable_left(&self) -> Option<f64> {
        self.windows
            .iter()
            .filter(|w| {
                w.kind.as_deref() == Some("model")
                    && w.scope
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("fable"))
            })
            .map(|w| (100.0 - w.used_percent).clamp(0.0, 100.0))
            .reduce(f64::min)
    }
    /// A low, steady week can hide a fast five-hour burn. Predict each window
    /// independently and schedule one GET halfway to the earliest crossing.
    fn pace(&mut self, time: u64) -> u64 {
        let mut left = [None; 2];
        for window in core_windows(&self.windows) {
            let second = matches!(
                window.slot.or_else(|| claude_kind(window)),
                Some("secondary" | "seven_day")
            );
            left[usize::from(second)] = Some((100.0 - window.used_percent).clamp(0.0, 100.0));
        }
        // Once either window is at the line the strategy acts on the reading.
        let line = self
            .line
            .filter(|line| left.iter().flatten().all(|r| r > line));
        let mut delay = INTERVAL;
        for (history, remaining) in self.readings.iter_mut().zip(left) {
            let Some(remaining) = remaining else {
                history.clear();
                continue;
            };
            if history.last().is_some_and(|&(_, last)| remaining > last) {
                history.clear();
            }
            history.retain(|&(at, _)| time.saturating_sub(at) <= LOOKBACK);
            history.push((time, remaining));
            let (since, first) = history[0];
            if let Some(line) = line
                && since < time
                && first > remaining
            {
                let rate = (first - remaining) / (time - since) as f64;
                delay = delay.min(((remaining - line) / rate / 2.0) as u64);
            }
        }
        delay.max(MIN_INTERVAL)
    }
}
fn core_windows(windows: &[Window]) -> impl Iterator<Item = &Window> {
    windows
        .iter()
        .filter(|w| w.scope.is_none() && w.kind.is_none())
}
/// A Claude window by the name its usage response gives it.
fn claude_kind(window: &Window) -> Option<&'static str> {
    match (
        window.label.as_str(),
        window
            .scope
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        window.kind.as_deref(),
    ) {
        ("5 小时窗口", None, None) => Some("five_hour"),
        ("7 天窗口", None, None) => Some("seven_day"),
        ("7 天窗口", Some("opus"), Some("model")) => Some("seven_day_opus"),
        ("7 天窗口", Some("sonnet"), Some("model")) => Some("seven_day_sonnet"),
        ("7 天窗口", Some("fable"), Some("model")) => Some("seven_day_fable"),
        _ => None,
    }
}
/// How a query ended, for the scheduler and the quota log.
pub struct Finished {
    pub id: String,
    pub state: &'static str,
    /// It was asked for (a person, a session at its limit, a switch), not only due.
    pub asked: bool,
    /// Seconds until the next one, and the Retry-After that came with a limit.
    pub wait: u64,
    pub retry_after: Option<u64>,
}
#[derive(Default)]
pub struct Runtime {
    entries: HashMap<String, Snapshot>,
    job: Option<(String, JoinHandle<Outcome>)>,
    /// Queries that finished since the scheduler last looked.
    finished: Vec<Finished>,
    #[cfg(test)]
    pub transport: Option<Transport>,
    #[cfg(test)]
    pub claude_transport: Option<crate::maintenance::Transport>,
}
impl Runtime {
    pub fn observe_credits(&mut self, id: &str, update: &CreditReadings, time: u64) {
        let entry = self.entries.entry(id.to_owned()).or_default();
        entry
            .credits
            .merge(update, entry.attempted_at.unwrap_or_default());
        if entry.credits.status(time).is_some() {
            entry.credit_check = CreditCheck::Idle;
        }
    }

    pub fn codex_credits(&self, id: &str, time: u64) -> Option<CreditStatus<'_>> {
        let entry = self.entries.get(id)?;
        if matches!(entry.state, "unauthorized" | "expired") {
            return None;
        }
        entry.credits.status(time)
    }

    /// Missing metadata at the line defers a switch for one successful full reading.
    /// Never shorten a rate-limit or failure wait. A missing field on the retry cannot
    /// lock this login in place forever.
    pub fn needs_credit_check(&self, id: &str) -> bool {
        self.entries.get(id).is_none_or(|entry| {
            entry.credit_check != CreditCheck::Verified || entry.state != "ready"
        })
    }

    pub fn verify_credits(&mut self, id: &str, time: u64) {
        let entry = self.entries.entry(id.to_owned()).or_default();
        if entry.credit_check == CreditCheck::Idle {
            entry.credit_check = CreditCheck::Requested;
            self.sooner(time, |key, state| key == id && state == "ready");
        }
    }

    /// A response to a model request sent at `at` on this Claude account named the used percent of
    /// its five-hour and seven-day windows.
    pub fn observe_response(&mut self, id: &str, used: [f64; 2], at: u64) {
        let entry = self.entries.entry(id.to_owned()).or_default();
        if at <= entry.live_after || entry.live.is_some_and(|live| live.at > at) {
            return;
        }
        // Requests of the same second answer in any order; use only grows within a window.
        let used = match entry.live {
            Some(live) if live.at == at => [used[0].max(live.used[0]), used[1].max(live.used[1])],
            _ => used,
        };
        entry.live = Some(Live { at, used });
    }
    /// A card was just used on this account: nothing told of it so far holds any more.
    pub fn restart(&mut self, id: &str, time: u64) {
        let entry = Snapshot {
            live_after: time,
            ..Snapshot::default()
        };
        self.entries.insert(id.into(), entry);
    }
    /// What the strategy goes by: the later of the last query and the last model response.
    pub fn automation_observation(
        &self,
        id: &str,
        time: u64,
    ) -> Option<crate::automation::Observation> {
        self.live_observation(id, time)
            .or_else(|| self.queried_observation(id, time))
    }
    fn live_observation(&self, id: &str, time: u64) -> Option<crate::automation::Observation> {
        let (checked_at, windows) = self.entries.get(id)?.live_windows()?;
        let observation = crate::automation::Observation {
            remaining: windows
                .iter()
                .map(|w| (100.0 - w.used_percent).clamp(0.0, 100.0))
                .reduce(f64::min)?,
            checked_at,
            expires_at: windows
                .iter()
                .filter_map(|w| w.resets_at)
                .min()
                .unwrap_or(checked_at + INTERVAL),
        };
        observation.fresh(time).then_some(observation)
    }
    pub fn queried_observation(
        &self,
        id: &str,
        time: u64,
    ) -> Option<crate::automation::Observation> {
        let entry = self.entries.get(id)?;
        if entry.state != "ready" {
            return None;
        }
        let checked_at = entry.checked_at?;
        // Claude reports no reset time for an idle window and does not cap utilization at 100.
        let observation = crate::automation::Observation {
            remaining: core_windows(&entry.windows)
                .map(|w| (100.0 - w.used_percent).clamp(0.0, 100.0))
                .reduce(f64::min)?,
            checked_at,
            expires_at: core_windows(&entry.windows)
                .filter_map(|w| w.resets_at)
                .min()
                .unwrap_or(checked_at + INTERVAL),
        };
        observation.fresh(time).then_some(observation)
    }
    /// Remaining percent of a Claude account's Fable week, from a successful query no older than
    /// the strategy's own readings (300 s). None where the account reports no Fable limit.
    pub fn fable_remaining(&self, id: &str, time: u64) -> Option<f64> {
        let entry = self.entries.get(id).filter(|e| e.state == "ready")?;
        entry
            .checked_at
            .filter(|&at| at <= time && time - at <= 300)?;
        entry.fable_left()
    }
    /// The same from the last successful query within the hour, as the queue is ranked by. A Fable
    /// week only runs down until it resets: an older reading at a line is still at it.
    pub fn order_fable(&self, id: &str, time: u64) -> Option<f64> {
        let entry = self.entries.get(id)?;
        entry
            .checked_at
            .filter(|&t| t <= time && time - t <= 3600)?;
        entry.fable_left()
    }
    /// No query of `id` has ended since the service started.
    pub fn unread(&self, id: &str) -> bool {
        self.entries.get(id).is_none_or(|e| e.state == "pending")
    }
    /// The five-hour and seven-day windows of the last successful reading within the hour, as the
    /// relay queue orders accounts by them. Older or missing readings order nothing.
    pub fn order_reading(&self, id: &str, time: u64) -> Option<crate::auto_order::Reading> {
        let entry = self.entries.get(id)?;
        let live = entry.live_windows();
        let (checked_at, windows) = match &live {
            Some((at, windows)) => (Some(*at), windows),
            None => (entry.checked_at, &entry.windows),
        };
        let checked_at = checked_at.filter(|&t| t <= time && time - t <= 3600)?;
        let window = |labels: [&str; 2], slot: &str| {
            windows
                .iter()
                .find(|w| {
                    w.scope.is_none()
                        && w.kind.is_none()
                        && (w.label == labels[0] || (w.label == labels[1] && w.slot == Some(slot)))
                })
                .map(|w| crate::auto_order::Window {
                    remaining: (100.0 - w.used_percent).clamp(0.0, 100.0),
                    resets_at: w.resets_at,
                })
        };
        let reading = crate::auto_order::Reading {
            checked_at,
            five: window(["5 小时窗口", "主要窗口"], "primary"),
            week: window(["7 天窗口", "次要窗口"], "secondary"),
        };
        (reading.five.is_some() || reading.week.is_some()).then_some(reading)
    }
    /// The kind of card the rules would spend (Claude's official next grant; a Codex card clears its
    /// rate limits, taken as both windows).
    pub fn automatic_credit_kind(&self, id: &str, time: u64) -> Option<&'static str> {
        let entry = self.fresh(id, time)?;
        match &entry.claude_resets {
            Some(status) => status.claimable(time).map(|c| c.kind),
            None => entry.reset_credits.as_ref().map(|_| "full"),
        }
    }
    /// The account's cards are about to be read again: the query is out, or was due moments ago.
    pub fn cards_awaited(&self, id: &str, time: u64) -> bool {
        self.is_running(id)
            || self.entries.get(id).is_some_and(|entry| {
                entry.state == "ready"
                    && entry.checked_at.is_some_and(|t| {
                        (INTERVAL + 1..=INTERVAL + 60).contains(&time.saturating_sub(t))
                    })
            })
    }
    /// A successful query of the last interval that nothing is refreshing.
    fn fresh(&self, id: &str, time: u64) -> Option<&Snapshot> {
        self.entries.get(id).filter(|entry| {
            entry.state == "ready"
                && !entry.refreshing
                && entry
                    .checked_at
                    .is_some_and(|t| t <= time && time - t <= INTERVAL)
        })
    }
    /// The grant a manual Claude reset of the chosen kind spends, from a fresh reading.
    pub fn claude_offer(&self, id: &str, kind: &str, time: u64) -> Option<String> {
        let status = self.fresh(id, time)?.claude_resets.as_ref()?;
        status.offer(kind, time).map(|c| c.grant_id.clone())
    }
    pub fn automatic_credit(&self, id: &str, time: u64) -> Option<String> {
        let entry = self.fresh(id, time)?;
        if let Some(status) = &entry.claude_resets {
            return status.claimable(time).map(|c| c.grant_id.clone());
        }
        entry.reset_credits.as_ref()?.earliest(time).map(|c| c.1)
    }
    /// The card `automatic_credit` would spend and when it lapses, from the last successful query
    /// within the hour: the queue keeps its order while the next one is out.
    pub fn next_card(&self, id: &str, time: u64) -> Option<crate::card_timing::Card> {
        let entry = self.entries.get(id)?;
        entry
            .checked_at
            .filter(|&t| t <= time && time - t <= 3600)?;
        let (lapses_at, kind) = match &entry.claude_resets {
            Some(status) => {
                let next = status.claimable(time)?;
                let end = crate::resets::parse_expiry(next.ends_at.as_deref()?)?;
                (end, next.kind)
            }
            None => (entry.reset_credits.as_ref()?.earliest(time)?.0, "full"),
        };
        Some(crate::card_timing::Card {
            lapses_at,
            five: matches!(kind, "session" | "full"),
            week: matches!(kind, "weekly" | "full"),
        })
    }
    /// `schedulable`: whether the scheduler would pick this account now. A request for one it
    /// skips stays queued but is not shown as running.
    pub fn snapshot(&self, id: &str, time: u64, schedulable: bool) -> Snapshot {
        let mut snapshot = self.entries.get(id).cloned().unwrap_or_default();
        snapshot.limited_until = self.limited(id, time).then_some(snapshot.next_update);
        snapshot.retry_at = (snapshot.state == "forbidden").then_some(snapshot.next_update);
        let stale = snapshot
            .checked_at
            .is_some_and(|checked| time.saturating_sub(checked) > CACHE_TTL);
        if !matches!(
            snapshot.state,
            "ready" | "retry" | "rate_limited" | "forbidden"
        ) || stale
        {
            snapshot.windows.clear();
            snapshot.reset_credits = None;
            snapshot.claude_resets = None;
        }
        if stale && snapshot.state == "ready" {
            snapshot.state = "stale";
            snapshot.message = "额度缓存已过期，等待重新查询";
        }
        // The numbers of a later model response stand in for the query's, whatever became of the
        // queries since; the rest of what a query reads keeps its own age.
        let live = self
            .entries
            .get(id)
            .and_then(Snapshot::live_windows)
            .filter(|(at, _)| time.saturating_sub(*at) <= CACHE_TTL);
        if let Some((at, mut windows)) = live {
            windows.extend(
                snapshot
                    .windows
                    .drain(..)
                    .filter(|w| w.scope.is_some() || w.kind.is_some()),
            );
            snapshot.windows = windows;
            snapshot.checked_at = Some(at);
            snapshot.state = "ready";
            snapshot.message = "额度已更新";
        }
        snapshot.refreshing |= snapshot.queued && schedulable;
        snapshot
    }
    pub fn request(&mut self, id: &str, time: u64) {
        let entry = self.entries.entry(id.into()).or_default();
        if entry.refreshing {
            // The query in flight may predate what the caller just changed; run once more after.
            entry.queued = true;
        } else if entry.state != "rate_limited" || entry.next_update <= time {
            entry.next_update = entry
                .attempted_at
                .map_or(time, |last| time.max(last.saturating_add(10)));
            entry.queued = true;
        }
    }
    /// A person asked for everything on a page. An account queried within the last 30 seconds has
    /// nothing newer to tell, and asking again would only bring the endpoint's limit closer.
    pub fn refresh(&mut self, id: &str, time: u64) {
        if self
            .attempted(id)
            .is_none_or(|last| time.saturating_sub(last) >= MIN_INTERVAL)
        {
            self.request(id, time);
        }
    }
    /// The usage endpoint limited this account's queries; until the wait is over none is sent.
    pub fn limited(&self, id: &str, time: u64) -> bool {
        self.entries.get(id).is_some_and(|entry| {
            entry.state == "rate_limited" && !entry.refreshing && time < entry.next_update
        })
    }
    /// Expiry of a Codex credit or Claude grant that a fresh successful query still offers.
    pub fn credit(&self, id: &str, credit_id: &str, time: u64) -> Option<Option<String>> {
        let entry = self.entries.get(id)?;
        if entry.state != "ready"
            || entry.refreshing
            || entry
                .checked_at
                .is_none_or(|checked| time.saturating_sub(checked) > INTERVAL)
        {
            return None;
        }
        if let Some(status) = &entry.claude_resets {
            return status
                .spendable(credit_id, time)
                .map(|claim| claim.ends_at.clone());
        }
        let credit = entry.reset_credits.as_ref()?.credit(credit_id)?;
        Some(credit.expires_at.clone())
    }
    /// A check renewed or confirmed this login: quota that waited for it asks again now.
    pub fn renewed(&mut self, id: &str, time: u64) {
        self.sooner(time, |key, state| {
            key == id && matches!(state, "retry" | "expired" | "unauthorized")
        });
    }
    /// The way to these accounts' provider is back: quota that did not get through asks again now.
    pub fn network_back(&mut self, ids: &[String], time: u64) {
        // Another way out may be let in: what the last one was refused counts no more.
        for id in ids {
            if let Some(entry) = self.entries.get_mut(id) {
                entry.refused = 0;
            }
        }
        self.sooner(time, |key, state| {
            matches!(state, "retry" | "forbidden") && ids.iter().any(|id| id == key)
        });
    }
    /// Not within 30 seconds of the last attempt, though: the usage endpoint's limit.
    fn sooner(&mut self, time: u64, wanted: impl Fn(&str, &str) -> bool) {
        for (key, entry) in &mut self.entries {
            if entry.refreshing || !wanted(key, entry.state) {
                continue;
            }
            let soonest = entry
                .attempted_at
                .map_or(time, |last| time.max(last.saturating_add(MIN_INTERVAL)));
            entry.next_update = entry.next_update.min(soonest);
        }
    }
    #[cfg(test)]
    pub fn wait(&self) {
        while self.job.as_ref().is_some_and(|(_, job)| !job.is_finished()) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    /// Asked for by a person and not started yet.
    pub fn requested(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|entry| entry.queued)
    }
    pub fn due(&self, id: &str, time: u64) -> bool {
        self.job.is_none()
            && self
                .entries
                .get(id)
                .is_none_or(|entry| entry.next_update <= time)
    }
    pub fn is_running(&self, id: &str) -> bool {
        self.job.as_ref().is_some_and(|(account, _)| account == id)
    }
    pub fn forget(&mut self, id: &str) {
        self.entries.remove(id);
    }
    /// Records that a query of `id` starts now. None when its credential could not be read: that
    /// is the query's result.
    fn admit<A>(&mut self, id: &str, access: Result<A>, line: Option<f64>, time: u64) -> Option<A> {
        let entry = self.entries.entry(id.into()).or_default();
        entry.attempted_at = Some(time);
        entry.asked = std::mem::take(&mut entry.queued);
        entry.line = line;
        let Ok(access) = access else {
            self.complete(
                id,
                Outcome::failure("unavailable", "无法读取对应账号的凭据，请核对本地认证状态"),
                time,
            );
            return None;
        };
        entry.refreshing = true;
        Some(access)
    }
    pub fn start(&mut self, id: &str, access: Result<Access>, line: Option<f64>, time: u64) {
        let Some(access) = self.admit(id, access, line, time) else {
            return;
        };
        #[cfg(test)]
        let transport = self
            .transport
            .unwrap_or(|_, _| Err("test transport not configured"));
        #[cfg(not(test))]
        let transport = crate::codex_api::http;
        self.job = Some((
            id.into(),
            std::thread::spawn(move || query(access, transport, time)),
        ));
    }
    pub fn start_claude(
        &mut self,
        id: &str,
        access: Result<ClaudeAccess>,
        line: Option<f64>,
        time: u64,
    ) {
        let Some(access) = self.admit(id, access, line, time) else {
            return;
        };
        #[cfg(test)]
        let get = {
            let transport = self
                .claude_transport
                .unwrap_or(|_, _, _, _| Err("test transport not configured"));
            move |token: &str| {
                transport(crate::claude_resets::USAGE_URL, Some(token), None, true)
                    .map(|(status, body)| (status, body, None))
            }
        };
        #[cfg(not(test))]
        let get = |token: &str| {
            crate::maintenance::http_retry(crate::claude_resets::USAGE_URL, Some(token), None, true)
        };
        self.job = Some((
            id.into(),
            std::thread::spawn(move || query_claude(access, get, time)),
        ));
    }
    fn complete(&mut self, id: &str, outcome: Outcome, time: u64) {
        let entry = self.entries.entry(id.into()).or_default();
        // The numbers are from when the query went out: a response sent, or an episode begun, while
        // it was out is the later one.
        let sent = entry
            .attempted_at
            .filter(|_| entry.refreshing)
            .unwrap_or(time);
        if outcome.state == "ready" {
            entry.checked_at = Some(sent);
            entry.windows = outcome.windows;
            let mut credits = outcome.credits;
            credits.merge(&entry.credits, entry.attempted_at.unwrap_or(time));
            entry.credits = credits;
            entry.credit_check = if entry.credit_check == CreditCheck::Requested
                && entry.credits.status(time).is_none()
            {
                CreditCheck::Verified
            } else {
                CreditCheck::Idle
            };
            entry.reset_credits = outcome.reset_credits;
            entry.claude_resets = outcome.claude_resets;
        } else if matches!(outcome.state, "unauthorized" | "expired") {
            entry.credits = CreditReadings::default();
            entry.credit_check = CreditCheck::Idle;
        }
        entry.state = outcome.state;
        entry.message = outcome.message;
        entry.refused = if entry.state == "forbidden" {
            entry.refused + 1
        } else {
            0
        };
        // Model responses already tell how close the line is: the query keeps its ordinary pace
        // then, for what only it reads.
        let live = entry
            .live
            .is_some_and(|live| time.saturating_sub(live.at) <= INTERVAL);
        entry.next_update = if entry.state == "ready" {
            let pace = entry.pace(time);
            sent.saturating_add(if live { REFRESH } else { pace.min(REFRESH) })
        } else if entry.refused > 0 {
            time.saturating_add(refused_wait(entry.refused))
        } else {
            time.saturating_add(outcome.delay)
        };
        if entry.queued && entry.state != "rate_limited" {
            entry.next_update = entry
                .attempted_at
                .map_or(time, |last| time.max(last.saturating_add(10)));
        } else {
            entry.queued = false;
        }
        entry.refreshing = false;
    }
    pub fn poll(&mut self, time: u64) {
        if self.job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            self.finish(time);
        }
    }
    fn finish(&mut self, time: u64) {
        if let Some((id, job)) = self.job.take() {
            let outcome = job
                .join()
                .unwrap_or_else(|_| Outcome::failure("retry", "额度查询中断，稍后重试"));
            let (state, retry_after) = (outcome.state, outcome.retry_after);
            self.complete(&id, outcome, time);
            let entry = &self.entries[&id];
            self.finished.push(Finished {
                state,
                asked: entry.asked,
                wait: entry.next_update.saturating_sub(time),
                retry_after,
                id,
            });
        }
    }
    /// Queries that finished since the last call, whoever polled them.
    pub fn take_finished(&mut self) -> Vec<Finished> {
        std::mem::take(&mut self.finished)
    }
    pub fn stop(&mut self, time: u64) {
        self.finish(time);
    }
    /// The last successful reading of `id` as a credential center records it: when it was taken,
    /// the remaining percent and reset time of each window the center knows, and the reset cards.
    pub fn report_after(
        &self,
        id: &str,
        previous: Option<u64>,
    ) -> Option<(u64, Vec<Value>, Option<Value>)> {
        let entry = self.entries.get(id).filter(|e| e.state == "ready")?;
        let checked_at = entry.checked_at?;
        if previous.is_some_and(|reported| reported >= checked_at) {
            return None;
        }
        let windows = entry
            .windows
            .iter()
            .filter_map(|w| {
                let kind = w.slot.or_else(|| claude_kind(w))?;
                Some(serde_json::json!({
                    "kind": kind,
                    "remaining_percent": (100.0 - w.used_percent).clamp(0.0, 100.0),
                    "resets_at": w.resets_at.or_else(|| w.resets_at_iso.as_deref().and_then(crate::resets::parse_expiry)),
                }))
            })
            .collect();
        let credits = match (&entry.claude_resets, &entry.reset_credits) {
            (Some(status), _) => status.report(),
            (None, Some(credits)) => Some(credits.report()),
            (None, None) => None,
        };
        Some((checked_at, windows, credits))
    }
    /// The last successful reading of a Claude account, as warm-up reads it.
    pub fn warmup_reading(&self, id: &str) -> Option<crate::warmup::Reading> {
        let entry = self.entries.get(id)?;
        let core = |label: &str| {
            entry
                .windows
                .iter()
                .find(|w| w.label == label && w.scope.is_none() && w.kind.is_none())
        };
        Some(crate::warmup::Reading {
            checked_at: entry.checked_at?,
            resets_at: core("5 小时窗口").and_then(|w| w.resets_at),
            weekly: core("7 天窗口").map(|w| (100.0 - w.used_percent).clamp(0.0, 100.0)),
            week_resets_at: core("7 天窗口").and_then(|w| w.resets_at),
        })
    }
    /// When the last query of this account started, successful or not.
    pub fn attempted(&self, id: &str) -> Option<u64> {
        self.entries.get(id)?.attempted_at
    }
    /// A successful Claude reading taken at `time`, without a query: the five-hour window resets
    /// at `resets_at` and `weekly_used` percent of the seven-day window is used.
    #[cfg(test)]
    pub fn record_claude(&mut self, id: &str, resets_at: Option<u64>, weekly_used: f64, time: u64) {
        let window = |label: &str, used_percent, resets_at| Window {
            label: label.into(),
            used_percent,
            resets_at,
            ..Default::default()
        };
        let outcome = Outcome {
            state: "ready",
            message: "额度已检查",
            windows: vec![
                window("5 小时窗口", 0.0, resets_at),
                window("7 天窗口", weekly_used, None),
            ],
            delay: INTERVAL,
            credits: CreditReadings::default(),
            reset_credits: None,
            claude_resets: None,
            retry_after: None,
        };
        self.complete(id, outcome, time);
    }
    /// A successful reading of the core windows (used percent, reset time) taken at `time`, with a
    /// Fable week and Claude's reset status when given.
    #[cfg(test)]
    pub fn record_reading(
        &mut self,
        id: &str,
        five: (f64, Option<u64>),
        week: (f64, Option<u64>),
        fable: Option<f64>,
        resets: Option<&Value>,
        time: u64,
    ) {
        let window = |label: &str, (used_percent, resets_at): (f64, Option<u64>)| Window {
            label: label.into(),
            used_percent,
            resets_at,
            ..Default::default()
        };
        let mut windows = vec![window("5 小时窗口", five), window("7 天窗口", week)];
        if let Some(used_percent) = fable {
            windows.push(Window {
                label: "7 天窗口".into(),
                used_percent,
                scope: Some("Fable".into()),
                kind: Some("model".into()),
                ..Default::default()
            });
        }
        let outcome = Outcome {
            state: "ready",
            message: "额度已检查",
            windows,
            delay: INTERVAL,
            // Codex reset credits as their endpoint lists them, else Claude's usage body.
            credits: CreditReadings::default(),
            reset_credits: resets
                .filter(|r| r.get("credits").is_some())
                .and_then(|r| crate::resets::Credits::parse(r, &Value::Null)),
            claude_resets: resets
                .filter(|r| r.get("credits").is_none())
                .map(crate::claude_resets::parse),
            retry_after: None,
        };
        self.complete(id, outcome, time);
    }
    #[cfg(test)]
    pub fn line(&self, id: &str) -> Option<f64> {
        self.entries.get(id)?.line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_codex_model_and_feature_windows_keep_their_own_reset_times() {
        let parsed = windows(&json!({"rate_limit":{"primary_window":{"used_percent":20,"reset_at":11}},"code_review_rate_limit":{"primary_window":{"used_percent":40,"reset_at":22}},"additional_rate_limits":[{"limit_name":"Fast model","metered_feature":"fast","normal_model_slug":"model-example","rate_limit":{"primary_window":{"used_percent":70,"reset_at":33}}}]})).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].scope, None);
        assert_eq!(parsed[1].scope.as_deref(), Some("代码审查"));
        assert_eq!(parsed[1].resets_at, Some(22));
        assert_eq!(parsed[2].kind.as_deref(), Some("model"));
        assert_eq!(parsed[2].used_percent, 70.0);
        assert_eq!(parsed[2].resets_at, Some(33));
    }
    #[test]
    fn claude_scoped_models_override_legacy_but_surface_limits_stay_separate() {
        let parsed=claude_windows(&json!({"five_hour":{"utilization":10,"resets_at":"2026-09-23T12:00:00Z"},"seven_day_opus":{"utilization":2},"seven_day_sonnet":null,"cinder_cove":{"utilization":60,"resets_at":"2026-10-01T00:00:00Z"},"limits":[{"kind":"weekly_scoped","group":"weekly","scope":{"model":{"display_name":"Opus"}},"percent":80,"resets_at":"2026-09-24T12:00:00Z"},{"kind":"weekly_scoped","group":"weekly","scope":{"model":{"display_name":"Opus"},"surface":{"display_name":"Code"}},"percent":90},{"kind":"weekly_scoped","group":"weekly","scope":{"model":{"display_name":"NewModel"}},"percent":0,"is_active":false}]})).unwrap();
        assert_eq!(parsed.len(), 5);
        assert_eq!(
            parsed
                .iter()
                .find(|w| w.scope.as_deref() == Some("Opus"))
                .unwrap()
                .used_percent,
            80.0
        );
        assert_eq!(
            parsed
                .iter()
                .filter(|w| w.scope.as_deref() == Some("Opus"))
                .count(),
            1
        );
        assert!(
            parsed
                .iter()
                .any(|w| w.scope.as_deref() == Some("Opus · Code") && w.used_percent == 90.0)
        );
        assert!(
            parsed
                .iter()
                .any(|w| w.expires && w.resets_at_iso.as_deref() == Some("2026-10-01T00:00:00Z"))
        );
        assert!(
            parsed
                .iter()
                .any(|w| w.scope.as_deref() == Some("NewModel") && w.used_percent == 0.0)
        );
        assert!(claude_windows(&json!({"seven_day":null})).is_err());
    }
    #[test]
    fn warmup_reads_the_five_hour_reset_time_and_the_seven_day_remainder() {
        let mut runtime = Runtime::default();
        let reading = |runtime: &mut Runtime, body: Value| {
            let outcome = Outcome {
                state: "ready",
                message: "额度已检查",
                windows: claude_windows(&body).unwrap(),
                delay: INTERVAL,
                credits: CreditReadings::default(),
                reset_credits: None,
                claude_resets: None,
                retry_after: None,
            };
            runtime.complete("a", outcome, 100);
            runtime.warmup_reading("a").unwrap()
        };
        let idle = reading(
            &mut runtime,
            json!({"five_hour":{"utilization":0,"resets_at":null},"seven_day":{"utilization":97,"resets_at":"2026-10-20T00:00:00Z"},"seven_day_opus":{"utilization":10}}),
        );
        assert_eq!(
            (idle.checked_at, idle.resets_at, idle.weekly),
            (100, None, Some(3.0))
        );
        let running = reading(
            &mut runtime,
            json!({"five_hour":{"utilization":4,"resets_at":"2026-10-17T05:00:00.123+00:00"},"seven_day_sonnet":{"utilization":120}}),
        );
        assert_eq!(
            running.resets_at,
            crate::resets::parse_expiry("2026-10-17T05:00:00Z")
        );
        assert!(running.resets_at.is_some() && running.weekly.is_none());
    }
    #[test]
    fn independent_claude_query_only_uses_get_access_and_hides_auth_errors() {
        fn read_only(token: &str) -> Result<(u16, Value, Option<u64>)> {
            assert_eq!(token, "SYNTHETIC_ACCESS");
            Ok((401, json!({"secret":"SYNTHETIC_DO_NOT_EXPOSE"}), None))
        }
        let outcome = query_claude(
            ClaudeAccess {
                token: "SYNTHETIC_ACCESS".into(),
                expires_at: Some(100),
            },
            read_only,
            99,
        );
        assert_eq!(outcome.state, "unauthorized");
        assert!(!outcome.message.contains("SYNTHETIC"));
        let outcome = query_claude(
            ClaudeAccess {
                token: "SYNTHETIC_ACCESS".into(),
                expires_at: Some(100),
            },
            |_| panic!("expired token must not call network"),
            100,
        );
        assert_eq!(outcome.state, "expired");
    }

    #[test]
    fn claude_reset_cache_expires_and_does_not_survive_auth_rejection_or_absent_fields() {
        let success = || Outcome {
            state: "ready",
            message: "synthetic",
            windows: vec![Window::default()],
            delay: INTERVAL,
            credits: CreditReadings::default(),
            reset_credits: None,
            claude_resets: Some(crate::claude_resets::parse(
                &json!({"cedar_ember":{"eligible":true,"grants":[{"resets_left":2}]}}),
            )),
            retry_after: None,
        };
        let mut runtime = Runtime::default();
        runtime.complete("a", success(), 100);
        assert!(runtime.snapshot("a", 100, true).claude_resets.is_some());
        assert!(
            runtime
                .snapshot("a", 100 + CACHE_TTL + 1, true)
                .claude_resets
                .is_none()
        );
        runtime.complete("a", Outcome::failure("unauthorized", "synthetic"), 200);
        assert!(runtime.snapshot("a", 200, true).claude_resets.is_none());
        runtime.complete(
            "a",
            Outcome {
                claude_resets: Some(crate::claude_resets::parse(&json!({}))),
                ..success()
            },
            300,
        );
        assert!(
            serde_json::to_value(runtime.snapshot("a", 300, true)).unwrap()["claude_resets"]["grants"]
                .is_null()
        );
    }

    fn access() -> Access {
        Access::synthetic(100)
    }
    fn rejected(_: &Access, _: &Request) -> Result<Response> {
        Ok(Response {
            status: 401,
            body: json!({"secret":"do-not-expose"}),
            retry_after: None,
        })
    }
    fn limited(_: &Access, _: &Request) -> Result<Response> {
        Ok(Response {
            status: 429,
            body: Value::Null,
            retry_after: Some(1800),
        })
    }

    #[test]
    fn credit_only_response_never_invents_a_subscription_or_a_reset_card() {
        let result = query(
            access(),
            |_, request| {
                let body = match request {
                    Request::Usage => {
                        json!({"credits":{"has_credits":true, "unlimited":false,"balance":"8.15"}})
                    }
                    Request::ResetCredits => Value::Null,
                    Request::Consume { .. } => panic!("a balance must never be redeemed"),
                };
                Ok(Response {
                    status: 200,
                    body,
                    retry_after: None,
                })
            },
            1,
        );
        let mut runtime = Runtime::default();
        runtime.complete("a", result, 2);
        assert_eq!(
            runtime.codex_credits("a", 2).unwrap().state,
            CreditState::Available
        );
        assert!(runtime.automation_observation("a", 2).is_none());
        assert!(runtime.automatic_credit("a", 2).is_none());
        assert!(runtime.order_reading("a", 2).is_none());
        runtime.complete("a", query(access(), rejected, 3), 4);
        assert!(runtime.codex_credits("a", 4).is_none());
    }

    #[test]
    fn credit_recheck_respects_backoff_and_an_inflight_get_cannot_revive_spent_funds() {
        let mut runtime = Runtime::default();
        runtime.complete("a", query(access(), limited, 1), 1);
        runtime.verify_credits("a", 2);
        assert!(!runtime.due("a", 1800));
        assert!(runtime.needs_credit_check("a"));
        assert!(runtime.due("a", 1801));
        runtime.admit("a", Ok(()), None, 1801);
        let mut get = reading(100.);
        get.credits = CreditReadings::from_usage(
            &json!({"credits":{
                "has_credits":true,"unlimited":false,"balance":"19.99"
            }}),
            1801,
        );
        let mut event = CreditReadings::default();
        event.observe(
            &json!({"credits":{"hasCredits":false,"unlimited":false,"balance":"0"}}),
            1802,
        );
        runtime.observe_credits("a", &event, 1803);
        runtime.complete("a", get, 1804);
        assert_eq!(
            runtime.codex_credits("a", 1804).unwrap().state,
            CreditState::Empty
        );
        assert!(runtime.codex_credits("a", 2103).is_none());
        runtime.forget("a");
        assert!(runtime.codex_credits("a", 1804).is_none());
    }

    #[test]
    fn expired_access_never_calls_transport_and_401_never_refreshes() {
        fn never(_: &Access, _: &Request) -> Result<Response> {
            panic!("expired access must not make an HTTP request")
        }
        assert_eq!(query(access(), never, 100).state, "expired");
        let result = query(access(), rejected, 99);
        assert_eq!(result.state, "unauthorized");
        assert!(!result.message.contains("do-not-expose"));
    }
    #[test]
    fn windows_keep_real_durations_and_unknown_is_not_full_quota() {
        let value = json!({"rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000,"reset_at":123},"secondary_window":{"used_percent":100,"limit_window_seconds":2592000}}});
        let parsed = windows(&value).unwrap();
        assert_eq!(parsed[0].label, "5 小时窗口");
        assert_eq!(parsed[0].resets_at, Some(123));
        assert_eq!(parsed[1].label, "30 天窗口");
        assert!(windows(&Value::Null).is_err());
        assert!(windows(&json!({"rate_limit":{"primary_window":{"used_percent":-1}}})).is_err());
    }
    #[test]
    fn failure_cache_is_bounded_scoped_and_manual_refresh_respects_rate_limit() {
        let mut runtime = Runtime::default();
        runtime.complete(
            "a",
            Outcome {
                state: "ready",
                message: "ok",
                credits: CreditReadings::default(),
                reset_credits: None,
                claude_resets: None,
                windows: vec![Window {
                    label: "test".into(),
                    used_percent: 25.0,
                    resets_at: None,
                    ..Window::default()
                }],
                delay: INTERVAL,
                retry_after: None,
            },
            100,
        );
        runtime.complete("a", Outcome::failure("retry", "unavailable"), 110);
        assert_eq!(runtime.snapshot("a", 700, true).windows.len(), 1);
        assert!(runtime.snapshot("a", 701, true).windows.is_empty());
        assert!(runtime.snapshot("b", 100, true).windows.is_empty());
        runtime.complete("a", query(access(), limited, 1), 120);
        runtime.request("a", 121);
        assert!(!runtime.due("a", 1919));
        assert!(runtime.due("a", 1920));
        runtime.complete("a", query(access(), rejected, 1), 122);
        assert!(runtime.snapshot("a", 122, true).windows.is_empty());
    }

    #[test]
    fn a_request_during_a_query_reruns_it_and_a_skipped_account_does_not_read_as_running() {
        let mut runtime = Runtime::default();
        runtime.request("a", 100);
        assert!(runtime.snapshot("a", 100, true).refreshing);
        // Queued for an account the scheduler skips for now: kept, but not shown as running.
        assert!(!runtime.snapshot("a", 100, false).refreshing);
        // The scheduler starts the query; another request arrives before its result.
        let entry = runtime.entries.get_mut("a").unwrap();
        (entry.attempted_at, entry.queued, entry.refreshing) = (Some(100), false, true);
        runtime.request("a", 103);
        runtime.complete("a", Outcome::failure("retry", "offline"), 105);
        assert!(runtime.snapshot("a", 105, true).refreshing);
        assert!(!runtime.due("a", 109));
        assert!(runtime.due("a", 110));
        // Without a new request the result settles; a rate limit drops a pending rerun.
        let entry = runtime.entries.get_mut("a").unwrap();
        (entry.queued, entry.refreshing) = (false, true);
        runtime.complete("a", Outcome::failure("retry", "offline"), 120);
        assert!(!runtime.snapshot("a", 120, true).refreshing);
        let entry = runtime.entries.get_mut("a").unwrap();
        (entry.queued, entry.refreshing) = (true, true);
        let limited = Outcome {
            delay: 900,
            ..Outcome::failure("rate_limited", "slow down")
        };
        runtime.complete("a", limited, 130);
        assert!(!runtime.snapshot("a", 130, true).refreshing);
        assert!(!runtime.due("a", 1029));
    }

    #[test]
    fn a_limited_claude_query_waits_as_long_as_the_endpoint_asks_within_bounds() {
        let wait = |retry_after| {
            let access = ClaudeAccess {
                token: "SYNTHETIC_ACCESS".into(),
                expires_at: None,
            };
            query_claude(access, |_| Ok((429, Value::Null, retry_after)), 1).delay
        };
        // Zero and none are what it sends while it goes on limiting.
        assert_eq!([wait(None), wait(Some(0))], [LIMITED; 2]);
        assert_eq!(wait(Some(20)), INTERVAL);
        assert_eq!(wait(Some(420)), 420);
        assert_eq!(wait(Some(86400)), LIMITED_MAX);
    }

    #[test]
    fn a_later_model_response_stands_in_for_the_query_until_the_next_one() {
        let mut runtime = Runtime::default();
        let left = |r: &Runtime, time| r.automation_observation("a", time).map(|o| o.remaining);
        runtime.record_reading(
            "a",
            (94., Some(9000)),
            (88., Some(90000)),
            Some(3.),
            None,
            1000,
        );
        // Sent before the query was answered: the query knows better.
        runtime.observe_response("a", [0., 0.], 999);
        assert_eq!(left(&runtime, 1000), Some(6.));
        runtime.observe_response("a", [97., 88.], 1040);
        // One sent earlier that is answered later changes nothing.
        runtime.observe_response("a", [95., 88.], 1030);
        assert_eq!(left(&runtime, 1045), Some(3.));
        // The query is limited; responses go on telling.
        let limited = Outcome {
            delay: 900,
            ..Outcome::failure("rate_limited", "synthetic")
        };
        runtime.complete("a", limited, 1050);
        runtime.observe_response("a", [99., 88.], 1060);
        assert_eq!(left(&runtime, 1061), Some(1.));
        assert!(runtime.queried_observation("a", 1061).is_none());
        assert!(runtime.limited("a", 1061));
        let shown = serde_json::to_value(runtime.snapshot("a", 1061, true)).unwrap();
        assert_eq!(
            (&shown["state"], &shown["checked_at"]),
            (&json!("ready"), &json!(1060))
        );
        // The reset times and the Fable week are the query's.
        assert_eq!(shown["limited_until"], 1950);
        assert_eq!(shown["windows"].as_array().unwrap().len(), 3);
        assert_eq!(shown["windows"][0]["used_percent"], 99.);
        assert_eq!(shown["windows"][0]["resets_at"], 9000);
        assert_eq!(shown["windows"][2]["scope"], "Fable");
        let order = runtime.order_reading("a", 1061).unwrap();
        assert_eq!(
            (order.checked_at, order.five.unwrap().remaining),
            (1060, 1.)
        );
        // Nobody uses the account any more: the reading ages like a query's.
        assert!(left(&runtime, 1361).is_none());
        assert_eq!(runtime.snapshot("a", 1700, true).state, "rate_limited");
        // Past its reset the window is a new one, whose own reset the next query names.
        runtime.observe_response("a", [1., 88.], 9010);
        assert_eq!(left(&runtime, 9011), Some(12.));
        let order = runtime.order_reading("a", 9011).unwrap();
        assert_eq!(order.five.unwrap().resets_at, None);
        assert_eq!(order.week.unwrap().resets_at, Some(90000));
        // A response that started in the old window says nothing once it is over.
        let mut runtime = Runtime::default();
        runtime.record_reading("a", (94., Some(9000)), (88., Some(90000)), None, None, 8800);
        runtime.observe_response("a", [99., 88.], 8999);
        assert_eq!(left(&runtime, 8999), Some(1.));
        assert!(left(&runtime, 9001).is_none());
    }

    #[test]
    fn an_account_whose_responses_tell_its_use_is_queried_at_the_ordinary_pace() {
        let paced = |live: Option<u64>| {
            let mut runtime = Runtime::default();
            runtime.entries.entry("a".into()).or_default().line = Some(1.);
            runtime.record_reading("a", (80., None), (50., None), None, None, 1000);
            if let Some(at) = live {
                runtime.observe_response("a", [94., 50.], at);
            }
            runtime.record_reading("a", (95., None), (50., None), None, None, 1300);
            runtime.entries["a"].next_update - 1300
        };
        assert_eq!(paced(None), 40);
        assert_eq!(paced(Some(1290)), REFRESH);
        // Responses that stopped long ago leave the pace to the queries.
        assert_eq!(paced(Some(999)), 40);
    }

    #[test]
    fn a_page_refresh_leaves_out_what_was_just_read_and_what_is_limited() {
        let mut runtime = Runtime::default();
        runtime.complete("a", reading(50.), 1000);
        runtime.entries.get_mut("a").unwrap().attempted_at = Some(1000);
        runtime.refresh("a", 1029);
        assert!(!runtime.requested("a"));
        runtime.refresh("a", 1030);
        assert!(runtime.requested("a") && runtime.due("a", 1030));
        let limited = Outcome {
            delay: 900,
            ..Outcome::failure("rate_limited", "synthetic")
        };
        runtime.complete("a", limited, 1031);
        runtime.refresh("a", 1500);
        assert!(!runtime.requested("a") && runtime.limited("a", 1500));
        // The wait is over, though nothing has asked yet.
        runtime.refresh("a", 1931);
        assert!(runtime.requested("a") && !runtime.limited("a", 1931));
    }

    #[test]
    fn answers_to_requests_from_before_a_card_or_of_one_second_never_set_the_account_back() {
        let mut runtime = Runtime::default();
        let left = |r: &Runtime, time| r.automation_observation("a", time).map(|o| o.remaining);
        // Sent in the same second, answered the other way round.
        runtime.observe_response("a", [99., 50.], 1000);
        runtime.observe_response("a", [98., 50.], 1000);
        assert_eq!(left(&runtime, 1001), Some(1.));
        runtime.restart("a", 1010);
        assert!(runtime.unread("a"));
        for sent in [1005, 1010] {
            runtime.observe_response("a", [99., 50.], sent);
            assert!(left(&runtime, 1012).is_none());
        }
        runtime.observe_response("a", [1., 50.], 1011);
        assert_eq!(left(&runtime, 1012), Some(50.));
        // A query answered in that second knows at least as much.
        runtime.record_reading("a", (3., None), (50., None), Some(100.), None, 1011);
        assert!(runtime.live_observation("a", 1012).is_none());
        // Responses keep the core windows current, not what is known of Fable.
        runtime.observe_response("a", [4., 50.], 4700);
        assert!(runtime.order_reading("a", 4701).is_some());
        assert!(runtime.order_fable("a", 4701).is_none());
        assert_eq!(runtime.order_fable("a", 4600), Some(0.));
    }

    #[test]
    fn cards_are_awaited_while_their_query_is_out_or_just_due_and_not_for_ever() {
        let mut runtime = Runtime::default();
        runtime.complete("a", reading(99.), 1000);
        assert!(!runtime.cards_awaited("a", 1300));
        assert!(runtime.cards_awaited("a", 1301) && runtime.cards_awaited("a", 1360));
        assert!(!runtime.cards_awaited("a", 1361));
        runtime.complete("a", Outcome::failure("retry", "offline"), 1310);
        assert!(!runtime.cards_awaited("a", 1311));
    }

    #[test]
    fn a_403_is_a_failed_connection_tried_again_soon_and_at_once_on_another_way_out() {
        let access = ClaudeAccess {
            token: "synthetic".into(),
            expires_at: Some(9_999),
        };
        let refused = || {
            let access = ClaudeAccess {
                token: access.token.clone(),
                expires_at: access.expires_at,
            };
            query_claude(access, |_| Ok((403, Value::Null, None)), 1000)
        };
        let mut runtime = Runtime::default();
        let wait = |r: &Runtime, time| r.entries["a"].next_update - time;
        // Nothing read since the start: soon again, and not for ever this often.
        let mut waits = vec![];
        for n in 0..6 {
            let time = 1000 + n * 1000;
            runtime.complete("a", refused(), time);
            waits.push(wait(&runtime, time));
        }
        assert_eq!(waits, [30, 60, 120, 240, 300, 300]);
        let shown = serde_json::to_value(runtime.snapshot("a", 6000, true)).unwrap();
        assert_eq!(
            (&shown["state"], &shown["message"], &shown["retry_at"]),
            (
                &serde_json::json!("forbidden"),
                &serde_json::json!(REFUSED),
                &serde_json::json!(6300)
            )
        );
        // The system's network or proxy settings changed: at once, and from the start again.
        runtime.network_back(&["a".into()], 6040);
        assert!(runtime.due("a", 6040));
        runtime.complete("a", refused(), 6040);
        assert_eq!(wait(&runtime, 6040), 30);
        // One among good readings leaves the numbers where they are.
        runtime.complete("a", reading(40.), 7000);
        runtime.complete("a", refused(), 7285);
        let shown = runtime.snapshot("a", 7286, true);
        assert!(shown.state == "forbidden" && !shown.windows.is_empty());
        assert_eq!(wait(&runtime, 7285), 30);
    }

    #[test]
    fn a_response_sent_while_a_query_is_out_is_the_later_reading() {
        let mut runtime = Runtime::default();
        runtime.admit("a", Ok(()), None, 1000);
        runtime.observe_response("a", [99., 50.], 1001);
        runtime.complete("a", reading(94.), 1004);
        let left = |r: &Runtime| r.automation_observation("a", 1005).map(|o| o.remaining);
        assert_eq!(left(&runtime), Some(1.));
        // Its numbers date from when it went out, and so does the next one.
        assert_eq!(
            runtime.queried_observation("a", 1005).unwrap().checked_at,
            1000
        );
        assert_eq!(runtime.entries["a"].next_update, 1000 + REFRESH);
    }

    fn reading(used: f64) -> Outcome {
        Outcome {
            state: "ready",
            message: "synthetic",
            windows: vec![Window {
                used_percent: used,
                ..Window::default()
            }],
            delay: INTERVAL,
            credits: CreditReadings::default(),
            reset_credits: None,
            claude_resets: None,
            retry_after: None,
        }
    }

    /// Queries one steady burn of whole-percent readings until one is at or below the line (or
    /// two hours pass); returns the waits and the remaining percent of the last reading.
    fn burn(line: Option<f64>, per_minute: f64) -> (Vec<u64>, f64) {
        let mut runtime = Runtime::default();
        let (mut time, mut waits) = (1000, vec![]);
        loop {
            runtime.entries.entry("a".into()).or_default().line = line;
            let used = ((time - 1000) as f64 * per_minute / 60.0)
                .floor()
                .min(100.0);
            runtime.complete("a", reading(used), time);
            if line.is_some_and(|l| 100.0 - used <= l) || time > 1000 + 7200 {
                return (waits, 100.0 - used);
            }
            let next = runtime.entries["a"].next_update;
            waits.push(next - time);
            time = next;
        }
    }

    #[test]
    fn an_account_nearing_its_strategy_line_is_queried_sooner() {
        // A Codex Team account on 2026-10-13: about 3.45 % a minute against a 5 % line. Every 5 minutes
        // burns 17 %, so the plain interval mostly crosses the line unseen.
        let (waits, last) = burn(Some(5.0), 3.45);
        assert!(last > 0.0 && last <= 5.0, "{waits:?} ended at {last}");
        assert_eq!(waits[..4], [REFRESH; 4]);
        assert!(
            waits.iter().all(|w| (MIN_INTERVAL..=REFRESH).contains(w)),
            "{waits:?}"
        );
        assert!(waits.windows(2).all(|p| p[1] <= p[0]), "{waits:?}");
        assert!(waits.len() <= 10, "{waits:?}");
        // Without a line, or burning slowly, nothing changes.
        assert!(burn(None, 3.45).0.iter().all(|w| *w == REFRESH));
        assert!(burn(Some(5.0), 0.05).0.iter().all(|w| *w == REFRESH));
    }

    #[test]
    fn a_steady_low_week_cannot_hide_a_fast_five_hour_burn() {
        let mut runtime = Runtime::default();
        runtime.entries.entry("a".into()).or_default().line = Some(2.);
        let mut read = |time, five, week| {
            runtime.record_reading("a", (five, None), (week, None), Some(100.), None, time);
            runtime.entries["a"].next_update - time
        };
        // The week stays at 10% left, but the five-hour window will cross
        // first. Half of 18 points at 80 points per 300 seconds is 33.75 s.
        assert_eq!(read(1000, 0., 90.), REFRESH);
        assert_eq!(read(1300, 80., 90.), 33);
        assert_eq!(read(1333, 92., 90.), MIN_INTERVAL);
        // At the line the relay takes over, even if the week is also falling.
        assert_eq!(read(1363, 98., 96.), REFRESH);
        // A five-hour refill clears its own history but not the falling week's.
        assert_eq!(read(1393, 0., 97.), MIN_INTERVAL);
        assert_eq!(read(1423, 0., 0.), REFRESH);
    }

    #[test]
    fn codex_pacing_tracks_slots_across_absent_and_reordered_windows() {
        let mut runtime = Runtime::default();
        runtime.entries.entry("a".into()).or_default().line = Some(2.);
        let mut read = |time, primary: Option<f64>, secondary: f64| {
            let mut sample = reading(0.);
            sample.windows = windows(&json!({"rate_limit": {
                "primary_window": {"used_percent":primary},
                "secondary_window": {"used_percent":secondary}
            }}))
            .unwrap();
            sample.windows.reverse();
            runtime.complete("a", sample, time);
            runtime.entries["a"].next_update - time
        };
        assert_eq!(read(1000, Some(0.), 90.), REFRESH);
        assert_eq!(read(1300, Some(80.), 90.), 33);
        assert_eq!(read(1333, None, 90.), REFRESH);
        // No old primary sample to pair with a newly visible primary.
        assert_eq!(read(1363, Some(95.), 90.), REFRESH);
        assert_eq!(read(1393, Some(96.), 90.), MIN_INTERVAL);
    }

    #[test]
    fn pacing_keeps_failure_waits_and_restarts_when_quota_rises() {
        let mut runtime = Runtime::default();
        runtime.entries.entry("a".into()).or_default().line = Some(5.0);
        let next = |runtime: &Runtime| runtime.entries["a"].next_update;
        runtime.complete("a", reading(70.0), 1000);
        assert_eq!(next(&runtime), 1000 + REFRESH);
        // A failure keeps its own wait and is not a reading.
        runtime.complete("a", Outcome::failure("retry", "offline"), 1100);
        assert_eq!(next(&runtime), 1100 + INTERVAL);
        let limited = Outcome {
            delay: 900,
            ..Outcome::failure("rate_limited", "synthetic")
        };
        runtime.complete("a", limited, 1200);
        assert_eq!(next(&runtime), 1200 + 900);
        // 20 % in 450 s, 5 % above the line: half of 112.5 s.
        runtime.complete("a", reading(90.0), 1450);
        assert_eq!(next(&runtime), 1450 + 56);
        // Quota rose (a reset or a new window): the earlier burn does not carry over.
        runtime.complete("a", reading(50.0), 1500);
        assert_eq!(next(&runtime), 1500 + REFRESH);
        // 5 % in 30 s, 40 % above the line: half of 240 s.
        runtime.complete("a", reading(55.0), 1530);
        assert_eq!(next(&runtime), 1530 + 120);
        // At or below the line the strategy acts; there is nothing left to predict.
        runtime.complete("a", reading(96.0), 1560);
        assert_eq!(next(&runtime), 1560 + REFRESH);
        // A reading older than the lookback does not shape the rate.
        let mut runtime = Runtime::default();
        runtime.entries.entry("a".into()).or_default().line = Some(5.0);
        runtime.complete("a", reading(10.0), 1000);
        runtime.complete("a", reading(70.0), 1000 + LOOKBACK + 1);
        assert_eq!(next(&runtime), 1000 + LOOKBACK + 1 + REFRESH);
    }

    #[test]
    fn a_reading_is_asked_for_again_before_the_rules_stop_trusting_it() {
        // Queries run one at a time and take a second or two. Asked for only once the reading had
        // turned stale, the next account in a queue went missing for that long every 5 minutes.
        let mut runtime = Runtime::default();
        runtime.complete("a", reading(70.0), 1000);
        let due = runtime.entries["a"].next_update;
        assert!(runtime.due("a", due));
        assert!(runtime.automation_observation("a", due + 14).is_some());
        // Nearing a line it is asked for sooner still; the same holds.
        runtime.entries.get_mut("a").unwrap().line = Some(5.0);
        runtime.complete("a", reading(80.0), 1200);
        let due = runtime.entries["a"].next_update;
        assert!(runtime.automation_observation("a", due + 14).is_some());
    }

    #[test]
    fn each_account_is_due_after_five_minutes_and_manual_requests_are_throttled() {
        let mut runtime = Runtime::default();
        runtime.complete("a", Outcome::failure("retry", "offline"), 100);
        runtime.complete("b", Outcome::failure("retry", "offline"), 110);
        assert!(!runtime.due("a", 399));
        assert!(runtime.due("a", 400));
        assert!(!runtime.due("b", 400));
        assert!(runtime.due("b", 410));
        let entry = runtime.entries.get_mut("a").unwrap();
        entry.attempted_at = Some(500);
        runtime.request("a", 501);
        assert!(!runtime.due("a", 509));
        assert!(runtime.due("a", 510));
    }
}
