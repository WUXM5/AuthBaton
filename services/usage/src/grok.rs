//! Grok Build reports model calls per turn and actual CLI cost ticks. Keep this
//! ledger separate from API price estimates and from the request-count rollup.
use crate::{
    database::{lock_conn, Database},
    error::AppError,
};
use chrono::{DateTime, Local, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
type Result<T> = std::result::Result<T, AppError>;
const APP: &str = "grokbuild";
const UNKNOWN: &str = "_grok_session";
const SCALE: i64 = 10_000_000_000;
fn money(n: i64) -> String {
    format!("{}.{:010}", n / SCALE, n % SCALE)
}
fn tables(c: &Connection) -> Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS grok_files(path TEXT PRIMARY KEY, stamp TEXT NOT NULL, session TEXT NOT NULL, updated INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS grok_turns(session TEXT NOT NULL, turn INTEGER NOT NULL, at INTEGER NOT NULL, model TEXT NOT NULL, calls INTEGER NOT NULL, input INTEGER NOT NULL, output INTEGER NOT NULL, cached INTEGER NOT NULL, tokens INTEGER NOT NULL, ticks INTEGER, partial INTEGER NOT NULL, account TEXT NOT NULL, PRIMARY KEY(session,turn,model));
    CREATE INDEX IF NOT EXISTS grok_time ON grok_turns(at);CREATE INDEX IF NOT EXISTS grok_source ON grok_files(session,updated);")?;
    Ok(())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ledger {
    session_id: String,
    updated_at: String,
    turns: Vec<Turn>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Turn {
    turn_number: u32,
    ended_at: String,
    #[serde(flatten)]
    usage: Totals,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Totals {
    model_calls: u64,
    input_tokens: u64,
    output_tokens: u64,
    cached_read_tokens: u64,
    total_tokens: u64,
    cost_usd_ticks: Option<u64>,
    primary_model_id: Option<String>,
    cost_is_partial: bool,
    usage_is_incomplete: bool,
    model_usage: BTreeMap<String, Totals>,
}
fn timestamp(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp_micros())
}
fn files(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 || root.is_symlink() {
        return;
    }
    let Ok(list) = fs::read_dir(root) else { return };
    for ent in list.flatten() {
        let Ok(ty) = ent.file_type() else { continue };
        if ty.is_dir() {
            files(&ent.path(), depth + 1, out)
        } else if ty.is_file() && ent.file_name() == "usage.json" {
            out.push(ent.path())
        }
    }
}
fn fingerprint(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    Some(format!(
        "{}:{}",
        meta.len(),
        meta.modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos()
    ))
}
fn digest(input: &[u8]) -> String {
    format!("{:x}", Sha256::digest(input))
}
fn usable_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 180 && !name.chars().any(char::is_control)
}
impl Totals {
    fn valid(&self) -> bool {
        [
            self.model_calls,
            self.input_tokens,
            self.output_tokens,
            self.cached_read_tokens,
            self.total_tokens,
            self.cost_usd_ticks.unwrap_or(0),
        ]
        .into_iter()
        .all(|n| n <= i64::MAX as u64)
    }
    fn parts(&self) -> Vec<(&str, &Totals)> {
        let m = &self.model_usage;
        let sum = |f: fn(&Totals) -> u64| m.values().map(f).map(u128::from).sum::<u128>();
        if !m.is_empty()
            && m.iter().all(|(k, v)| {
                usable_name(k)
                    && v.valid()
                    && v.cost_usd_ticks.is_some() == self.cost_usd_ticks.is_some()
            })
            && sum(|x| x.total_tokens) == self.total_tokens as u128
            && sum(|x| x.input_tokens) == self.input_tokens as u128
            && sum(|x| x.output_tokens) == self.output_tokens as u128
            && sum(|x| x.cached_read_tokens) == self.cached_read_tokens as u128
            && sum(|x| x.model_calls) == self.model_calls as u128
            && sum(|x| x.cost_usd_ticks.unwrap_or(0)) == self.cost_usd_ticks.unwrap_or(0) as u128
        {
            m.iter().map(|(k, t)| (k.as_str(), t)).collect()
        } else {
            vec![(
                self.primary_model_id
                    .as_deref()
                    .filter(|s| usable_name(s) && m.len() <= 1)
                    .unwrap_or("未注明模型"),
                self,
            )]
        }
    }
}
/// A receipt is written only when both ends of an individual turn are bound.
/// A historical session, even on a single-account Mac, has no such evidence.
#[derive(Deserialize, Default)]
pub struct Receipt {
    pub session_hash: String,
    pub turn: u32,
    pub ended_at: String,
    pub account: String,
}
pub fn sync(db: &Database, root: &Path, receipts: &[Receipt]) -> Result<usize> {
    let mut list = vec![];
    for sub in ["sessions", "archived_sessions", "archive", "archives"] {
        files(&root.join(sub), 0, &mut list)
    }
    if list.is_empty() {
        return Ok(0);
    }
    let mut c = lock_conn!(db.conn);
    tables(&c)?;
    let known: HashMap<String, String> = c
        .prepare("SELECT path,stamp FROM grok_files")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut count = 0;
    for batch in list.chunks(250) {
        let tx = c.transaction()?;
        for path in batch {
            let path_id = digest(path.as_os_str().as_encoded_bytes());
            let Some(stamp) = fingerprint(path) else {
                continue;
            };
            if known.get(&path_id) == Some(&stamp) {
                continue;
            }
            let Ok(bytes) = fs::read(path) else { continue };
            let Ok(ledger) = serde_json::from_slice::<Ledger>(&bytes) else {
                continue;
            };
            let Some(updated) = timestamp(&ledger.updated_at) else {
                continue;
            };
            if !usable_name(&ledger.session_id)
                || fingerprint(path).as_ref() != Some(&stamp)
                || path.parent().and_then(Path::file_name) != Some(ledger.session_id.as_ref())
            {
                continue;
            }
            let mut ids = HashSet::new();
            if !ledger.turns.iter().all(|t| {
                ids.insert(t.turn_number) && timestamp(&t.ended_at).is_some() && t.usage.valid()
            }) {
                continue;
            }
            let sid = digest(ledger.session_id.as_bytes());
            let prev: Option<i64> = tx
                .query_row(
                    "SELECT updated FROM grok_files WHERE session=? ORDER BY updated DESC LIMIT 1",
                    [&sid],
                    |r| r.get(0),
                )
                .optional()?;
            if prev.is_some_and(|t| t > updated) {
                continue;
            }
            tx.execute(
                "INSERT OR REPLACE INTO grok_files VALUES (?1,?2,?3,?4)",
                params![path_id, stamp, sid, updated],
            )?;
            tx.execute("DELETE FROM grok_turns WHERE session=?", [&sid])?;
            let mut insert =
                tx.prepare_cached("INSERT INTO grok_turns VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")?;
            for t in ledger.turns {
                let at = timestamp(&t.ended_at).unwrap();
                for (model, n) in t.usage.parts() {
                    let partial = t.usage.cost_is_partial
                        || t.usage.usage_is_incomplete
                        || n.cost_is_partial
                        || n.usage_is_incomplete
                        || n.total_tokens != n.input_tokens.saturating_add(n.output_tokens)
                        || n.cached_read_tokens > n.input_tokens;
                    insert.execute(params![
                        sid,
                        t.turn_number,
                        at,
                        model,
                        n.model_calls,
                        n.input_tokens,
                        n.output_tokens,
                        n.cached_read_tokens.min(n.input_tokens),
                        n.total_tokens,
                        n.cost_usd_ticks,
                        partial,
                        UNKNOWN
                    ])?;
                }
                count += 1;
            }
        }
        tx.commit()?;
    }
    let tx = c.transaction()?;
    for r in receipts {
        if let Some(at) = timestamp(&r.ended_at) {
            tx.execute("UPDATE grok_turns SET account=CASE WHEN account=?1 OR account=?2 THEN ?1 ELSE '_conflict' END WHERE session=?3 AND turn=?4 AND at=?5",params![r.account,UNKNOWN,r.session_hash,r.turn,at])?;
        }
    }
    tx.commit()?;
    Ok(count)
}
#[derive(Default)]
struct Stats {
    calls: i64,
    input: i64,
    cached: i64,
    tokens: i64,
    ticks: i64,
    missing: i64,
}
impl Stats {
    fn add(&mut self, n: &Self) {
        self.calls += n.calls;
        self.input += n.input;
        self.cached += n.cached;
        self.tokens += n.tokens;
        self.ticks += n.ticks;
        self.missing += n.missing;
    }
    fn value(&self) -> Value {
        json!({"totalRequests":self.calls,"realTotalTokens":self.tokens,"totalCost":money(self.ticks),"cacheHitRate":self.cached as f64/self.input.max(1) as f64,"incomplete":self.missing})
    }
    fn bucket(&self, date: String) -> Value {
        json!({"date":date,"requestCount":self.calls,"totalCost":money(self.ticks),"totalTokens":self.tokens-self.cached,"totalCacheCreationTokens":0,"totalCacheReadTokens":self.cached})
    }
}
pub fn query(db: &Database, q: &Value) -> Result<Value> {
    let now = Local::now().timestamp();
    let start = q["start"].as_i64().unwrap_or(0);
    let end = q["end"].as_i64().unwrap_or(now);
    let prev = q["previousStart"].as_i64().unwrap_or(start);
    let until = q["previousEnd"].as_i64().unwrap_or(start);
    let log = q["op"] == "logs";
    let page = q["page"].as_u64().unwrap_or(0).min(1_000_000) as usize;
    let size = q["pageSize"].as_u64().unwrap_or(50).clamp(1, 500) as usize;
    let mut previous = Stats::default();
    let mut total = Stats::default();
    let mut models = BTreeMap::<String, Stats>::new();
    let mut owners = BTreeMap::<String, Stats>::new();
    let mut buckets = BTreeMap::<String, Stats>::new();
    let mut heat = BTreeMap::<String, Stats>::new();
    let mut logs = vec![];
    let mut rows = 0;
    let mut first = None;
    let last = crate::authbaton::last_sync(db)?;
    let c = lock_conn!(db.conn);
    tables(&c)?;
    let mut stmt=c.prepare("SELECT session,turn,at,model,calls,input,output,cached,tokens,ticks,partial,CASE account WHEN '_conflict' THEN '_grok_session' ELSE account END AS owner FROM grok_turns WHERE (?1 IS NULL OR model=?1) AND (?2 IS NULL OR owner=?2) ORDER BY at DESC,session,turn,model")?;
    let mut rs = stmt.query(params![q["model"].as_str(), q["account"].as_str()])?;
    while let Some(r) = rs.next()? {
        let ts = r.get::<_, i64>(2)? / 1_000_000;
        let Some(time) = Local.timestamp_opt(ts, 0).single() else {
            continue;
        };
        let ticks: Option<i64> = r.get(9)?;
        let n = Stats {
            calls: r.get(4)?,
            input: r.get(5)?,
            cached: r.get(7)?,
            tokens: r.get(8)?,
            ticks: ticks.unwrap_or(0),
            missing: i64::from(ticks.is_none() || r.get::<_, bool>(10)?),
        };
        let present = ts >= start && ts < end;
        if !log {
            first = Some(time.date_naive());
            if ts >= now - 371 * 86400 {
                heat.entry(time.format("%Y-%m-%dT00:00:00%:z").to_string())
                    .or_default()
                    .add(&n)
            }
            if ts >= prev && ts < until {
                previous.add(&n)
            }
        }
        if !present {
            continue;
        }
        let id: String = r.get(11)?;
        let model: String = r.get(3)?;
        if log {
            if (page * size..(page + 1) * size).contains(&rows) {
                logs.push(json!({"requestId":format!("{}:{}:{}",r.get::<_,String>(0)?,r.get::<_,u32>(1)?,model),"providerId":id,"appType":APP,"model":model,"freshInputTokens":n.input-n.cached,"outputTokens":r.get::<_,i64>(6)?,"cacheReadTokens":n.cached,"cacheCreationTokens":0,"totalCostUsd":money(n.ticks),"inputCostUsd":"","outputCostUsd":"","cacheReadCostUsd":"","cacheCreationCostUsd":"","createdAt":ts,"calls":n.calls,"costMissing":ticks.is_none(),"incomplete":n.missing>0}));
            }
            rows += 1;
        } else {
            total.add(&n);
            models.entry(model).or_default().add(&n);
            owners.entry(id).or_default().add(&n);
            buckets
                .entry(
                    time.format(if end - start <= 86400 {
                        "%Y-%m-%dT%H:00:00%:z"
                    } else {
                        "%Y-%m-%dT00:00:00%:z"
                    })
                    .to_string(),
                )
                .or_default()
                .add(&n);
        }
    }
    if log {
        return Ok(json!({"data":logs,"total":rows,"page":page}));
    }
    let series =
        |x: BTreeMap<String, Stats>| x.into_iter().map(|(d, n)| n.bucket(d)).collect::<Vec<_>>();
    let summary = total.value();
    if q["op"] == "summary" {
        return Ok(summary);
    }
    Ok(
        json!({"summary":summary,"previous":q["previousStart"].as_i64().map(|_|previous.value()),"byApp":[{"appType":APP,"summary":summary}],"trendsByApp":{"grokbuild":series(buckets)},"heatmap":series(heat),
        "accounts":owners.iter().map(|(id,n)|json!({"providerId":id,"appType":APP,"requestCount":n.calls,"totalTokens":n.tokens,"totalCost":money(n.ticks),"cacheReadTokens":n.cached,"cacheableInputTokens":n.input})).collect::<Vec<_>>(),
        "models":models.iter().map(|(id,n)|json!({"model":id,"requestCount":n.calls,"totalTokens":n.tokens,"totalCost":money(n.ticks),"avgCostPerRequest":money(n.ticks/n.calls.max(1))})).collect::<Vec<_>>(),
        "firstDate":first.map(|x|x.to_string()),"lastSync":last}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(s: &str, n: u32) -> Value {
        json!({"sessionId":s,"updatedAt":"2026-01-01T00:10:10Z","turns":[
         {"turnNumber":n,"endedAt":"2026-01-01T00:10:00Z","inputTokens":12,"cachedReadTokens":5,"outputTokens":4,"reasoningTokens":1,"totalTokens":16,"modelCalls":2,"costUsdTicks":154321,"primaryModelId":"example"},
         {"turnNumber":n+1,"endedAt":"2026-01-01T00:10:00Z","modelCalls":0}
        ]})
    }
    fn save(root: &Path, dir: &str, v: Value) -> PathBuf {
        let p = root.join(dir).join(v["sessionId"].as_str().unwrap());
        fs::create_dir_all(&p).unwrap();
        let file = p.join("usage.json");
        fs::write(&file, v.to_string()).unwrap();
        file
    }
    #[test]
    fn repeated_incremental_archive_and_rewrite_do_not_double_count() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let db = Database::open(&root.join("test.db")).unwrap();
        let data = fixture("demo", 0);
        let path = save(root, "sessions/folder", data.clone());
        assert_eq!(sync(&db, root, &[]).unwrap(), 2);
        assert_eq!(sync(&db, root, &[]).unwrap(), 0);
        save(root, "archives", data.clone());
        sync(&db, root, &[]).unwrap();
        let q = query(&db, &json!({"op":"dashboard"})).unwrap();
        assert_eq!(q["summary"]["totalRequests"], 2);
        assert_eq!(q["summary"]["realTotalTokens"], 16);
        assert_eq!(q["summary"]["totalCost"], "0.0000154321");
        assert_eq!(q["summary"]["incomplete"], 1);
        assert_eq!(q["accounts"][0]["providerId"], UNKNOWN);
        fs::write(&path, b"{").unwrap();
        sync(&db, root, &[]).unwrap();
        assert_eq!(query(&db, &json!({"op":"logs"})).unwrap()["total"], 2);
        let mut changed = data.clone();
        changed["turns"].as_array_mut().unwrap().remove(0);
        changed["updatedAt"] = json!("2026-01-01T00:15:00Z");
        save(root, "sessions/folder", changed);
        sync(&db, root, &[]).unwrap();
        assert_eq!(query(&db, &json!({"op":"logs"})).unwrap()["total"], 1);
        assert_eq!(
            query(&db, &json!({"op":"summary"})).unwrap()["totalRequests"],
            0
        );
    }
    #[test]
    fn split_models_use_one_source_and_ambiguous_identity_stays_unknown() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let db = Database::open(&root.join("test.db")).unwrap();
        let mut data = fixture("demo", 1);
        data["turns"][0]["modelUsage"] = json!({
      "one":{"modelCalls":1,"inputTokens":10,"cachedReadTokens":4,"outputTokens":2,"totalTokens":12,"costUsdTicks":154320},
      "two":{"modelCalls":1,"inputTokens":2,"cachedReadTokens":1,"outputTokens":2,"totalTokens":4,"costUsdTicks":1}});
        save(root, "sessions", data);
        let receipt = |name: &str| Receipt {
            session_hash: digest(b"demo"),
            turn: 1,
            account: name.into(),
            ended_at: "2026-01-01T00:10:00Z".into(),
        };
        sync(&db, root, &[receipt("a"), receipt("b")]).unwrap();
        let q = query(&db, &json!({"op":"dashboard","account":UNKNOWN})).unwrap();
        assert_eq!(q["summary"]["totalRequests"], 2);
        assert_eq!(q["summary"]["totalCost"], "0.0000154321");
        let row = query(&db, &json!({"op":"logs","model":"one"})).unwrap();
        assert_eq!(row["data"][0]["freshInputTokens"], 6);
        assert_eq!(row["total"], 1);
        assert_eq!(
            query(&db, &json!({"op":"summary","start":1800000000})).unwrap()["totalRequests"],
            0
        );
    }
}
