//! Antigravity accounts an external source lists (12-09). 只看 takes no sign-in: the page shows the
//! source's own reading. 可用重置卡 and 可换上本机 take the account's whole sign-in, kept here as an
//! account of this Mac; each holder renews its own copy (Google does not rotate the refresh token).
//! The account goes once the source no longer lends it here: removed or disabled there, the source
//! disconnected or its pairing revoked, or the mode lowered to 只看. The desktop leaves it first, for
//! the next account it may use, or signed out when there is none.
use super::store::{self, Account, External, Rule, Warmup};
use super::{Leave, Shared};
use crate::platform;
use serde_json::{Value, json};
use std::sync::Arc;

/// How often a round may run while something is left to do.
pub const EVERY: u64 = 15;
/// A sign-in the source did not give is asked for again after this long, or at a new version.
const RETRY: u64 = 600;

/// An account a source lists, as the service last read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub source: String,
    pub source_label: String,
    pub account_ref: String,
    pub email: Option<String>,
    pub label: String,
    /// view, reset or switch: what the person lets this Mac do with it.
    pub mode: String,
    /// ready, needs_reauthorization or disabled, as the source says.
    pub status: String,
    /// The source's login version: a new sign-in there makes it larger.
    pub version: Option<u64>,
    /// The source's own latest reading, or null.
    pub quota: Value,
    pub manage_url: String,
    /// The source does not answer now; what it said last still holds.
    pub trouble: bool,
    /// The source lends its sign-in here: paired, listing it, not disabled, and not 只看.
    pub lent: bool,
}

impl Entry {
    pub fn key(&self) -> String {
        format!("{}:{}", self.source, self.account_ref)
    }
}

impl External {
    pub fn key(&self) -> String {
        format!("{}:{}", self.source, self.account_ref)
    }
}

/// The whole sign-in of an account from its source: `{version, email, credential}`, or the source
/// card's sentence.
pub type Fetch = Arc<dyn Fn(&str, &str) -> Result<Value, String> + Send + Sync>;

pub struct Link {
    pub entries: Vec<Entry>,
    pub fetch: Fetch,
}

/// What a round does: accounts to delete, modes to bring in line, sign-ins to take.
#[derive(Default, Debug, PartialEq)]
struct Work {
    drop: Vec<String>,
    modes: Vec<(String, String)>,
    /// The desktop is signed in with an account it may no longer use.
    off: Option<String>,
    fetch: Vec<Entry>,
}

/// An account of this Mac's own (or the cloud's) with the entry's email: only that one is kept.
pub(super) fn merged(state: &store::State, entry: &Entry) -> bool {
    entry
        .email
        .as_deref()
        .and_then(|e| state.by_email(e))
        .is_some_and(|a| a.external.as_ref().is_none_or(|x| x.key() != entry.key()))
}

fn work(shared: &Shared, link: &Link, now: u64) -> Work {
    let state = shared.state.lock().unwrap();
    let live = shared.live.lock().unwrap();
    let lent = |key: &str| link.entries.iter().find(|e| e.lent && e.key() == key);
    let signed = match live.look.as_ref().map(|l| &l.signed) {
        Some(super::Signed::Known(id)) => Some(id.as_str()),
        _ => None,
    };
    let mut work = Work::default();
    for account in &state.accounts {
        let Some(x) = &account.external else {
            continue;
        };
        match lent(&x.key()) {
            None => work.drop.push(account.id.clone()),
            Some(entry) => {
                if entry.mode != x.mode {
                    work.modes.push((account.id.clone(), entry.mode.clone()));
                }
                if signed == Some(account.id.as_str()) && entry.mode != "switch" {
                    work.off = Some(account.id.clone());
                }
            }
        }
    }
    for entry in link
        .entries
        .iter()
        .filter(|e| e.lent && e.status == "ready")
    {
        let Some(version) = entry.version else {
            continue;
        };
        let key = entry.key();
        let here = state
            .accounts
            .iter()
            .find_map(|a| Some((a, a.external.as_ref().filter(|x| x.key() == key)?)));
        // The desktop's copy of the account it holds is kept into the account at the next switch,
        // over a newer sign-in: that one is taken once the desktop moved on, as the cloud's is.
        if here.is_some_and(|(a, x)| x.version >= version || signed == Some(a.id.as_str()))
            || merged(&state, entry)
        {
            continue;
        }
        if live
            .external_passed
            .get(&key)
            .is_some_and(|(v, until)| *v == version && now < *until)
        {
            continue;
        }
        work.fetch.push(entry.clone());
    }
    work
}

/// Whether a round has something to do; nothing is done until the desktop was looked at.
pub(super) fn due(shared: &Shared, now: u64) -> bool {
    let link = shared.external.lock().unwrap();
    let Some(link) = link.as_ref() else {
        return false;
    };
    if shared.live.lock().unwrap().look.is_none() {
        return false;
    }
    work(shared, link, now) != Work::default()
}

/// One pass: modes in line, the desktop off what it may no longer use, accounts the source no longer
/// lends deleted, then the sign-ins wanted taken.
pub(super) fn round(shared: &Shared, now: u64) {
    let (work, fetch, entries) = {
        let link = shared.external.lock().unwrap();
        let Some(link) = link.as_ref() else {
            return;
        };
        (
            work(shared, link, now),
            link.fetch.clone(),
            link.entries.clone(),
        )
    };
    if !work.modes.is_empty() {
        let mut state = shared.state.lock().unwrap();
        for (id, mode) in &work.modes {
            let Ok(account) = state.account_mut(id) else {
                continue;
            };
            if let Some(x) = account.external.as_mut() {
                x.mode = mode.clone();
            }
            // 可用重置卡 only reads quota and spends a card when the person says so.
            if mode != "switch" {
                account.rule.participate = false;
                account.warmup.mode = store::WarmMode::Off;
            }
        }
        let mut live = shared.live.lock().unwrap();
        super::save(shared, &state, &mut live);
    }
    if let Some(id) = &work.off
        && let Ok(Some(message)) = super::leave(shared, id, Leave::Next, now)
    {
        record(
            shared,
            now,
            Some(id),
            true,
            format!("这个外部账号改成了只能用重置卡；{message}"),
        );
    }
    for id in &work.drop {
        let Ok(account) = shared.state.lock().unwrap().account(id).cloned() else {
            continue;
        };
        // While agy runs the desktop is not moved; the account stays until it can be.
        let Ok(left) = super::leave(shared, id, Leave::Next, now) else {
            continue;
        };
        if super::delete(shared, id).is_err() {
            continue;
        }
        let x = account.external.as_ref();
        let why = match entries
            .iter()
            .find(|e| x.is_some_and(|x| x.key() == e.key()))
        {
            Some(e) if e.mode == "view" => "改成了只看",
            Some(e) if e.status == "disabled" => "来源停用了它",
            Some(_) => "和来源的配对已失效",
            None if entries
                .iter()
                .any(|e| x.is_some_and(|x| x.source == e.source)) =>
            {
                "来源已不再列出它"
            }
            None => "和外部来源断开了",
        };
        let tail = left.map(|m| format!("；{m}")).unwrap_or_default();
        record(
            shared,
            now,
            None,
            true,
            format!("{why}，已从这台 Mac 删除 {}{tail}", account.email),
        );
    }
    for entry in &work.fetch {
        if let Err(message) = take(shared, &fetch, entry, now) {
            let key = entry.key();
            let version = entry.version.unwrap_or(0);
            let first = {
                let mut live = shared.live.lock().unwrap();
                let first = live
                    .external_passed
                    .get(&key)
                    .is_none_or(|(v, _)| *v != version);
                live.external_passed
                    .insert(key.clone(), (version, now + RETRY));
                live.external_errors.insert(key, message.clone());
                first
            };
            if first {
                record(
                    shared,
                    now,
                    None,
                    false,
                    format!(
                        "没能从 {} 领到 {} 的登录：{message}",
                        entry.source_label, entry.label
                    ),
                );
            }
        }
    }
}

fn record(shared: &Shared, now: u64, account: Option<&str>, ok: bool, message: String) {
    let mut state = shared.state.lock().unwrap();
    state.record(now, "external", account, ok, message);
    let mut live = shared.live.lock().unwrap();
    super::save(shared, &state, &mut live);
}

/// Takes an account's whole sign-in from its source, as a new account or over the copy held.
fn take(shared: &Shared, fetch: &Fetch, entry: &Entry, now: u64) -> Result<(), String> {
    let got = fetch(&entry.source, &entry.account_ref)?;
    let (Some(version), Some(email)) = (got["version"].as_u64(), got["email"].as_str()) else {
        return Err("来源的回复无效".into());
    };
    let credential = &got["credential"];
    if entry.email.as_deref().is_some_and(|e| e != email)
        || super::login::email(credential).as_deref() != Some(email)
    {
        return Err("来源给的登录不是这个账号的".into());
    }
    let key = entry.key();
    let known = shared.state.lock().unwrap().by_email(email).cloned();
    let id = match known {
        Some(account) if account.external.as_ref().is_some_and(|x| x.key() == key) => {
            super::keep(shared, &account.id, credential)?;
            let mut state = shared.state.lock().unwrap();
            let account = state.account_mut(&account.id)?;
            if let Some(x) = account.external.as_mut() {
                x.version = version;
            }
            account.needs_login = false;
            let id = account.id.clone();
            state.record(
                now,
                "external",
                Some(&id),
                true,
                format!(
                    "{} 在 {} 重新登录了，已换上新的登录",
                    email, entry.source_label
                ),
            );
            let mut live = shared.live.lock().unwrap();
            super::save(shared, &state, &mut live);
            id
        }
        Some(_) => return Err("这台 Mac 已经有这个账号".into()),
        None => {
            let id = platform::random_id()?;
            shared
                .system
                .vault_write(&store::vault_key(&id), credential)?;
            let mut state = shared.state.lock().unwrap();
            state.accounts.push(Account {
                id: id.clone(),
                email: email.into(),
                name: None,
                added_at: now,
                rule: Rule::default(),
                warmup: Warmup::default(),
                needs_login: false,
                latch: None,
                cloud: None,
                external: Some(External {
                    source: entry.source.clone(),
                    account_ref: entry.account_ref.clone(),
                    mode: entry.mode.clone(),
                    version,
                }),
            });
            state.record(
                now,
                "external",
                Some(&id),
                true,
                format!("从 {} 领到了 {email} 的登录", entry.source_label),
            );
            let mut live = shared.live.lock().unwrap();
            super::save(shared, &state, &mut live);
            id
        }
    };
    let mut live = shared.live.lock().unwrap();
    live.due.insert(id.clone(), 0);
    live.errors.remove(&id);
    live.external_passed.remove(&key);
    live.external_errors.remove(&key);
    Ok(())
}

/// The account's row as the page shows it: its source, its mode and how the source has it.
pub(super) fn view(entry: Option<&Entry>, x: &External) -> Value {
    json!({
        "key": x.key(),
        "source": x.source,
        "account_ref": x.account_ref,
        "mode": x.mode,
        "source_label": entry.map(|e| e.source_label.as_str()),
        "status": entry.map_or("gone", |e| e.status.as_str()),
        "manage_url": entry.map(|e| e.manage_url.as_str()),
        "trouble": entry.is_some_and(|e| e.trouble),
    })
}

/// The entries no account here stands for: 只看, a sign-in not taken yet, or one merged into this
/// Mac's own account of the same person.
pub(super) fn rows(link: Option<&Link>, state: &store::State, live: &super::Live) -> Value {
    let Some(link) = link else {
        return json!([]);
    };
    let rows: Vec<Value> = link
        .entries
        .iter()
        .filter(|e| {
            !state
                .accounts
                .iter()
                .any(|a| a.external.as_ref().is_some_and(|x| x.key() == e.key()))
        })
        .map(|e| {
            json!({
                "key": e.key(),
                "source": e.source,
                "source_label": e.source_label,
                "account_ref": e.account_ref,
                "email": e.email,
                "label": e.label,
                "mode": e.mode,
                "status": e.status,
                "manage_url": e.manage_url,
                "trouble": e.trouble,
                "quota": e.quota,
                "merged": merged(state, e),
                "error": live.external_errors.get(&e.key()),
            })
        })
        .collect();
    json!(rows)
}
