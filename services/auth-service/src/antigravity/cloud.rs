//! Antigravity in the personal cloud (`crate::cloud`). The cloud keeps each account's whole sign-in,
//! one per email, and hands it to the person's other Macs; nothing renews it there. Each Mac's
//! Antigravity renews its own copy: Google does not rotate the refresh token, so copies do not
//! displace each other (three at once for 75 minutes, 12-09). Nothing here sends a sign-in to Google.
//!
//! A round runs in the worker slot (`Job::CloudSync`), so it never meets a switch or a reading
//! half-way, and it calls the cloud only when there is something to do: a sign-in changed here, a
//! newer one is there, or the cloud has an account this Mac does not.
use super::{Leave, Shared, current, store};
use crate::platform::{self, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::Arc;
use store::{Account, Cloud, Rule, Warmup};

/// A round runs at most this often.
pub const EVERY: u64 = 30;
/// What an authentication centre deployed before Antigravity answers to `sync.put`.
const OLD_CENTRE: &str = "认证中心还不认识 Antigravity 账号，请先重新部署认证中心";

pub type Api = Arc<dyn Fn(&str, Value) -> Result<Value> + Send + Sync>;

/// The personal cloud as its last directory read saw it.
#[derive(Clone)]
pub struct Link {
    pub api: Api,
    pub rows: Vec<Row>,
    /// When that read started: an account linked after it cannot be missing from it.
    pub checked_at: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub version: u64,
    pub label: String,
}

impl Link {
    /// The directory's Antigravity accounts.
    pub fn rows(accounts: &[Value]) -> Vec<Row> {
        accounts
            .iter()
            .filter(|a| a["provider"] == "antigravity")
            .filter_map(|a| {
                Some(Row {
                    id: a["id"].as_str()?.to_string(),
                    version: a["version"].as_u64()?,
                    label: a["label"].as_str().unwrap_or_default().to_string(),
                })
            })
            .collect()
    }
}

/// A sign-in's refresh token, hashed: what tells two sign-ins of one account apart. Renewals here
/// only change the access token, which no other Mac needs.
pub fn digest(credential: &Value) -> Option<String> {
    let token = super::login::refresh_token(credential)?;
    Some(
        Sha256::digest(token.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Whether a round has something to look at: a directory read it has not seen, or a sign-in kept here since.
pub(super) fn due(shared: &Shared) -> bool {
    let Some(checked) = shared.cloud.lock().unwrap().as_ref().map(|l| l.checked_at) else {
        return false;
    };
    let live = shared.live.lock().unwrap();
    live.cloud_seen != Some(checked) || !live.dirty.is_empty()
}

/// The pairing ended: every account stays here with its sign-in, no longer kept in step.
pub(super) fn leave(shared: &Shared, now: u64) {
    let mut state = shared.state.lock().unwrap();
    if !state.accounts.iter().any(|a| a.cloud.is_some()) {
        return;
    }
    for account in &mut state.accounts {
        account.cloud = None;
    }
    state.record(
        now,
        "cloud",
        None,
        true,
        "和个人云端断开了；Antigravity 账号的登录留在这台 Mac".into(),
    );
    let mut live = shared.live.lock().unwrap();
    super::save(shared, &state, &mut live);
}

fn link(shared: &Shared) -> Result<Link> {
    shared
        .cloud
        .lock()
        .unwrap()
        .clone()
        .ok_or("个人云端还没读到账号列表，请稍后再试")
}

/// The cloud's id for the account and the version it holds.
fn reply(value: &Value) -> Result<(String, u64)> {
    let id = value["id"]
        .as_str()
        .filter(|s| {
            !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        })
        .ok_or("云端回复无效")?;
    let version = value["version"].as_u64().ok_or("云端回复无效")?;
    Ok((id.into(), version))
}

/// The link an account keeps when it gets a new version: where it came from stays.
fn relink(account: &Account, id: &str, version: u64, digest: String, now: u64) -> Cloud {
    let (origin, since) = account
        .cloud
        .as_ref()
        .filter(|c| c.id == id)
        .map(|c| (c.origin.clone(), c.since))
        .unwrap_or_else(|| ("this".into(), now));
    Cloud {
        id: id.into(),
        version,
        digest,
        origin,
        since,
    }
}

/// Sends this Mac's sign-in of an account up: the first time, or because it changed here.
fn put(shared: &Shared, link: &Link, id: &str) -> Result<()> {
    let (_, credential) = super::credential(shared, id)?;
    let digest = digest(&credential).ok_or("这个账号没有保存的登录，请重新登录")?;
    let label = shared
        .state
        .lock()
        .unwrap()
        .account(id)?
        .label()
        .to_string();
    let answer = (link.api)(
        "sync.put",
        json!({"label": label, "credential": credential}),
    )
    .map_err(|e| {
        if e == crate::cloud::ACCOUNT_MISSING {
            OLD_CENTRE
        } else {
            e
        }
    })?;
    let (cloud_id, version) = reply(&answer)?;
    // Linked from when the cloud answered, not from when this job began: a directory read that began
    // in between may have reached the cloud first, and it does not show the account gone.
    let since = crate::status::now();
    let mut state = shared.state.lock().unwrap();
    let account = state.account_mut(id)?;
    account.cloud = Some(relink(account, &cloud_id, version, digest, since));
    store::save(&shared.root, &state)
}

/// 同步到云端, asked for by the person.
pub(super) fn send_up(shared: &Shared, id: &str) -> Result<String> {
    let link = link(shared)?;
    let account = shared.state.lock().unwrap().account(id)?.clone();
    if account.needs_login {
        return Err("这个账号的登录已失效，请先重新登录");
    }
    put(shared, &link, id)?;
    Ok(format!("已把 {} 同步到个人云端", account.email))
}

/// 从认证中心移除: the cloud's copy goes, then this Mac's account; the desktop signed in with it
/// signs out. Other Macs delete theirs once they read that the cloud no longer has it (12-09).
pub(super) fn remove(shared: &Shared, id: &str, now: u64) -> Result<String> {
    let link = link(shared)?;
    let account = {
        let state = shared.state.lock().unwrap();
        if state.claims.iter().any(|c| c.account == id) {
            return Err("这个账号有一张重置卡还没确认结果，确认后再移除");
        }
        state.account(id)?.clone()
    };
    let cloud = account.cloud.as_ref().ok_or("这个账号没有同步到个人云端")?;
    match (link.api)("remove", json!({"id": cloud.id})) {
        Err(e) if e != crate::cloud::ACCOUNT_MISSING => return Err(e),
        _ => {}
    }
    let left = super::leave(shared, id, Leave::Out, now)?;
    super::delete(shared, id)?;
    let tail = left.map(|m| format!("；{m}")).unwrap_or_default();
    Ok(format!(
        "已从认证中心和这台 Mac 移除 {}{tail}",
        account.email
    ))
}

/// One pass over the last directory read.
pub(super) fn round(shared: &Shared, now: u64) {
    let Ok(link) = link(shared) else {
        return;
    };
    // Which account the desktop holds decides what may be replaced; nothing is until it was looked at.
    if shared.live.lock().unwrap().look.is_none() {
        return;
    }
    shared.live.lock().unwrap().cloud_seen = Some(link.checked_at);
    forget(shared, &link, now);
    let dirty: Vec<String> = std::mem::take(&mut shared.live.lock().unwrap().dirty)
        .into_iter()
        .collect();
    for id in dirty {
        let sent = match changed_here(shared, &id) {
            Ok(true) => put(shared, &link, &id),
            Ok(false) => Ok(()),
            Err(e) => Err(e),
        };
        if sent.is_err() {
            shared.live.lock().unwrap().dirty.insert(id);
        }
    }
    take_newer(shared, &link, now);
    arrivals(shared, &link, now);
}

/// A linked account whose sign-in here is not the one this Mac and the cloud last agreed on.
fn changed_here(shared: &Shared, id: &str) -> Result<bool> {
    let Ok(account) = shared.state.lock().unwrap().account(id).cloned() else {
        return Ok(false);
    };
    let Some(cloud) = account.cloud.as_ref().filter(|_| !account.needs_login) else {
        return Ok(false);
    };
    let here = shared.system.vault_read(&account.vault_key())?;
    Ok(here
        .as_ref()
        .and_then(digest)
        .is_some_and(|d| d != cloud.digest))
}

/// Accounts the cloud no longer has were removed from it on another Mac: they go here too (12-09),
/// the desktop signed in with one signing out. While agy runs that one waits for the next round.
fn forget(shared: &Shared, link: &Link, now: u64) {
    let gone: Vec<(String, String)> = shared
        .state
        .lock()
        .unwrap()
        .accounts
        .iter()
        .filter(|a| {
            a.cloud.as_ref().is_some_and(|c| {
                c.since < link.checked_at && !link.rows.iter().any(|r| r.id == c.id)
            })
        })
        .map(|a| (a.id.clone(), a.email.clone()))
        .collect();
    for (id, email) in gone {
        let Ok(left) = super::leave(shared, &id, Leave::Out, now) else {
            continue;
        };
        if super::delete(shared, &id).is_err() {
            continue;
        }
        let tail = left.map(|m| format!("；{m}")).unwrap_or_default();
        let mut state = shared.state.lock().unwrap();
        state.record(
            now,
            "cloud",
            None,
            true,
            format!("{email} 已从认证中心移除，这台 Mac 上的也删了{tail}"),
        );
        let mut live = shared.live.lock().unwrap();
        super::save(shared, &state, &mut live);
    }
}

/// A newer sign-in another Mac sent up replaces this Mac's copy, except while the desktop is signed
/// in with it: the desktop holds that one, and the newer is taken once the desktop moves on.
fn take_newer(shared: &Shared, link: &Link, now: u64) {
    let held = current(shared);
    let due: Vec<(String, String)> = shared
        .state
        .lock()
        .unwrap()
        .accounts
        .iter()
        .filter(|a| held.as_deref() != Some(a.id.as_str()))
        .filter_map(|a| {
            let c = a.cloud.as_ref()?;
            let row = link.rows.iter().find(|r| r.id == c.id)?;
            (row.version > c.version).then(|| (a.id.clone(), c.id.clone()))
        })
        .collect();
    for (id, cloud_id) in due {
        let _ = fetch(shared, link, &id, &cloud_id, now);
    }
}

/// The cloud's sign-in of an account: version, digest and the sign-in itself.
fn get(link: &Link, cloud_id: &str) -> Result<(u64, String, String, Value)> {
    let answer = (link.api)("sync.get", json!({"id": cloud_id}))?;
    let (_, version) = reply(&answer)?;
    let credential = answer["credential"].clone();
    let email = super::login::email(&credential).ok_or("云端回复无效")?;
    let digest = digest(&credential).ok_or("云端回复无效")?;
    Ok((version, digest, email, credential))
}

/// Takes the cloud's sign-in into an account's Vault entry.
fn fetch(shared: &Shared, link: &Link, id: &str, cloud_id: &str, now: u64) -> Result<()> {
    let (version, digest, email, credential) = get(link, cloud_id)?;
    if shared.state.lock().unwrap().account(id)?.email != email {
        return Err("云端的登录不是这个账号的");
    }
    shared
        .system
        .vault_write(&store::vault_key(id), &credential)?;
    let mut state = shared.state.lock().unwrap();
    let account = state.account_mut(id)?;
    account.cloud = Some(relink(account, cloud_id, version, digest, now));
    account.needs_login = false;
    store::save(&shared.root, &state)?;
    drop(state);
    let mut live = shared.live.lock().unwrap();
    live.due.insert(id.into(), 0);
    live.errors.remove(id);
    Ok(())
}

/// Accounts the cloud has that this Mac does not keep in step with it yet.
fn arrivals(shared: &Shared, link: &Link, now: u64) {
    let linked: HashSet<String> = shared
        .state
        .lock()
        .unwrap()
        .accounts
        .iter()
        .filter_map(|a| a.cloud.as_ref().map(|c| c.id.clone()))
        .collect();
    let rows: Vec<Row> = {
        let live = shared.live.lock().unwrap();
        link.rows
            .iter()
            .filter(|r| !linked.contains(&r.id) && live.passed.get(&r.id) != Some(&r.version))
            .cloned()
            .collect()
    };
    for row in rows {
        // One that cannot be taken is tried again once the cloud has another version of it.
        if arrive(shared, link, &row, now).is_err() {
            shared
                .live
                .lock()
                .unwrap()
                .passed
                .insert(row.id, row.version);
        }
    }
}

fn arrive(shared: &Shared, link: &Link, row: &Row, now: u64) -> Result<()> {
    let (version, digest, email, credential) = get(link, &row.id)?;
    let known = shared.state.lock().unwrap().by_email(&email).cloned();
    if known.as_ref().is_some_and(|a| a.external.is_some()) {
        return Err("外部来源的账号不和个人云端同步");
    }
    let Some(account) = known else {
        // New here: added as a sign-in is, outside the relay until the person puts it in.
        let id = platform::random_id()?;
        shared
            .system
            .vault_write(&store::vault_key(&id), &credential)?;
        let mut state = shared.state.lock().unwrap();
        if state.by_email(&email).is_some() {
            drop(state);
            let _ = shared.system.vault_delete(&store::vault_key(&id));
            return Err("这个账号刚在这台 Mac 上加上");
        }
        let label = row.label.trim();
        state.accounts.push(Account {
            id: id.clone(),
            email: email.clone(),
            name: (!label.is_empty() && label != email).then(|| label.to_string()),
            added_at: now,
            rule: Rule::default(),
            warmup: Warmup::default(),
            needs_login: false,
            latch: None,
            external: None,
            cloud: Some(Cloud {
                id: row.id.clone(),
                version,
                digest,
                origin: "other".into(),
                since: now,
            }),
        });
        state.record(
            now,
            "cloud",
            Some(&id),
            true,
            format!("从个人云端加上了 {email}"),
        );
        let mut live = shared.live.lock().unwrap();
        live.due.insert(id, 0);
        super::save(shared, &state, &mut live);
        return Ok(());
    };
    // This Mac has its own sign-in of the account: from now on it is kept in step. The cloud's copy
    // replaces this one now, unless the desktop holds it; then once the desktop moves on.
    let here = shared
        .system
        .vault_read(&account.vault_key())?
        .as_ref()
        .and_then(self::digest);
    let held = current(shared).as_deref() == Some(account.id.as_str());
    let same = here.as_deref() == Some(digest.as_str());
    if !same && !held {
        shared
            .system
            .vault_write(&account.vault_key(), &credential)?;
    }
    let mut state = shared.state.lock().unwrap();
    let a = state.account_mut(&account.id)?;
    a.cloud = Some(if same || !held {
        Cloud {
            id: row.id.clone(),
            version,
            digest,
            origin: "this".into(),
            since: now,
        }
    } else {
        Cloud {
            id: row.id.clone(),
            version: 0,
            digest: here.unwrap_or_default(),
            origin: "this".into(),
            since: now,
        }
    });
    if !same && !held {
        a.needs_login = false;
    }
    store::save(&shared.root, &state)?;
    drop(state);
    if !same && !held {
        let mut live = shared.live.lock().unwrap();
        live.due.insert(account.id.clone(), 0);
        live.errors.remove(&account.id);
    }
    Ok(())
}
