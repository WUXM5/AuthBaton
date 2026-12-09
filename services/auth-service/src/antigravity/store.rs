//! What Antigravity keeps on disk: `<root>/antigravity/state.json` (0600). Account metadata, the
//! relay rules and order, warm-up plans, reset attempts and a short record. Credentials are in the
//! AuthBaton Vault under `antigravity-<id>`; nothing here is a credential.
use crate::automation::Order;
use crate::platform::{self, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;
/// Records kept; older ones fall away.
pub const RECORDS: usize = 100;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct State {
    pub version: u32,
    /// In the person's relay order.
    pub accounts: Vec<Account>,
    pub relay: Relay,
    /// Reset claims whose result is not known yet; retried with the same request ID only.
    pub claims: Vec<Claim>,
    pub records: Vec<Record>,
    /// Each account's burn of the group it was used in, for the automatic order.
    pub rates: HashMap<String, crate::auto_order::Rates>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Account {
    pub id: String,
    /// The Google account, lower-case; one row per email.
    pub email: String,
    /// The person's name for it; the email when none.
    #[serde(default)]
    pub name: Option<String>,
    pub added_at: u64,
    #[serde(default)]
    pub rule: Rule,
    #[serde(default)]
    pub warmup: Warmup,
    /// Google refused its long-lived credential: only signing in again helps.
    #[serde(default)]
    pub needs_login: bool,
    /// This low episode already reset it, or switched away from it.
    #[serde(default)]
    pub latch: Option<Latch>,
    /// Kept in the personal cloud too (`super::cloud`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<Cloud>,
    /// Handed over by an external source (`super::external`); its whole sign-in is in the Vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<External>,
}

/// An account an external source handed over: which one there, the mode the person gave it
/// (`reset` or `switch`; `view` takes no sign-in, so it is no account here) and the source's
/// login version this Mac holds.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct External {
    pub source: String,
    pub account_ref: String,
    pub mode: String,
    pub version: u64,
}

/// An account kept in the personal cloud: which one there, the version this Mac holds, and the
/// refresh token this Mac and the cloud last agreed on, hashed.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Cloud {
    pub id: String,
    pub version: u64,
    pub digest: String,
    /// `this`: sent up from this Mac; `other`: came from another Mac.
    pub origin: String,
    /// When this Mac linked it; a directory read before then cannot show it gone.
    pub since: u64,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
pub struct Rule {
    pub participate: bool,
    pub order: Order,
    /// Low once a window of a group in use has this percent left or less.
    pub below: u8,
}
impl Default for Rule {
    fn default() -> Self {
        Rule {
            participate: false,
            order: Order::ResetFirst,
            below: 2,
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Latch {
    Reset,
    Switched,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Relay {
    pub enabled: bool,
    pub auto_order: bool,
    /// The person's order stands until then (they dragged it or switched by hand).
    pub hold_until: Option<u64>,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum WarmMode {
    #[default]
    Off,
    /// From `hour` each day.
    Hour,
    /// From the person's working hours (`crate::habit`), staggered by the relay order.
    Auto,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Warmup {
    pub mode: WarmMode,
    pub hour: u8,
    /// One plan per model group that has a five-hour window.
    pub plans: BTreeMap<String, Plan>,
    /// The automatic span of the day whose first window has started: that day keeps it, however
    /// the order changes (as Claude's `crate::warmup::Plan::fixed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<crate::habit::Span>,
}

/// The parts of `crate::warmup::Plan` a group's chain needs.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Plan {
    pub slot: Option<u64>,
    pub sent: Option<u64>,
    pub tried: Option<u64>,
    pub failures: u8,
    pub last_ok: Option<bool>,
    pub last_message: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Claim {
    pub account: String,
    pub reset_id: String,
    pub request_id: String,
    pub started_at: u64,
    pub trigger: String,
    /// Sends whose outcome stayed unknown; dropped after `super::CLAIM_ATTEMPTS`.
    #[serde(default)]
    pub attempts: u8,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Record {
    pub at: u64,
    /// switch / relay / reset / warmup / login / import / remove
    pub kind: String,
    pub account: Option<String>,
    pub ok: bool,
    pub message: String,
}

pub fn path(root: &Path) -> PathBuf {
    root.join("antigravity").join("state.json")
}

pub fn load(root: &Path) -> Result<State> {
    let Some(value) = platform::read_json(&path(root))? else {
        return Ok(State {
            version: VERSION,
            ..State::default()
        });
    };
    let state: State = serde_json::from_value(value).map_err(|_| "Antigravity 账号文件格式无效")?;
    if state.version > VERSION {
        return Err("Antigravity 账号文件来自更新的版本");
    }
    Ok(State {
        version: VERSION,
        ..state
    })
}

pub fn save(root: &Path, state: &State) -> Result<()> {
    platform::private_dir(&root.join("antigravity"))?;
    let value = serde_json::to_value(state).map_err(|_| "无法保存 Antigravity 账号")?;
    platform::write_json(&path(root), &value)
}

impl State {
    pub fn account(&self, id: &str) -> Result<&Account> {
        self.accounts
            .iter()
            .find(|a| a.id == id)
            .ok_or("找不到这个 Antigravity 账号")
    }
    pub fn account_mut(&mut self, id: &str) -> Result<&mut Account> {
        self.accounts
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or("找不到这个 Antigravity 账号")
    }
    pub fn by_email(&self, email: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.email == email)
    }
    pub fn record(
        &mut self,
        at: u64,
        kind: &str,
        account: Option<&str>,
        ok: bool,
        message: String,
    ) {
        self.records.push(Record {
            at,
            kind: kind.into(),
            account: account.map(str::to_string),
            ok,
            message,
        });
        let extra = self.records.len().saturating_sub(RECORDS);
        self.records.drain(..extra);
    }
}

impl Account {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.email)
    }
    pub fn vault_key(&self) -> String {
        vault_key(&self.id)
    }
    /// The desktop may be switched to it: this Mac's own, or an external source's set to 可换上本机.
    pub fn switchable(&self) -> bool {
        self.external.as_ref().is_none_or(|x| x.mode == "switch")
    }
}

pub fn vault_key(id: &str) -> String {
    format!("antigravity-{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_an_empty_state_and_a_saved_one_reads_back() {
        let dir = std::env::temp_dir().join(format!("ag-store-{}", platform::random_id().unwrap()));
        platform::private_dir(&dir).unwrap();
        let mut state = load(&dir).unwrap();
        assert_eq!(state.version, VERSION);
        assert!(state.accounts.is_empty());
        state.accounts.push(Account {
            id: "a1".into(),
            email: "nova@example.com".into(),
            name: None,
            added_at: 1,
            rule: Rule::default(),
            warmup: Warmup::default(),
            needs_login: false,
            latch: None,
            cloud: None,
            external: None,
        });
        for i in 0..RECORDS + 5 {
            state.record(i as u64, "switch", Some("a1"), true, "ok".into());
        }
        assert_eq!(state.records.len(), RECORDS);
        save(&dir, &state).unwrap();
        assert_eq!(load(&dir).unwrap(), state);
        assert_eq!(state.account("a1").unwrap().label(), "nova@example.com");
        assert!(state.account("nope").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_from_a_newer_version_is_refused() {
        let dir = std::env::temp_dir().join(format!("ag-store-{}", platform::random_id().unwrap()));
        platform::private_dir(&dir.join("antigravity")).unwrap();
        platform::write_json(&path(&dir), &serde_json::json!({"version": 99})).unwrap();
        assert!(load(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
