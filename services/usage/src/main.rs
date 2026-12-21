//! `usage-service <database> sync|query|pricing-sync`: AuthBaton's service runs this to import
//! session logs and models.dev prices, and the usage page to read the numbers. The request is one
//! JSON object on stdin; the answer is one JSON object on stdout, `{"ok": true, "result": …}` or
//! `{"ok": false, "error": "…"}` (exit status 1).
//!
//! It runs as its own process so the service that holds credentials does not link SQLite or parse
//! hundreds of megabytes of logs, and a crash here never stops account switching.

use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use usage::authbaton::{self, Attribution, CodexIdentity};
use usage::database::Database;
use usage::error::AppError;
use usage::services::model_pricing::{self, ModelPricingInfo};
use usage::services::relay_pace;
use usage::services::usage_stats::LogFilters;

/// Request rows older than this are folded into daily totals per account and model (cc-switch's
/// default retention).
const RETAIN_DAYS: i64 = 30;

/// The heatmap covers 53 weeks, like cc-switch's.
const HEATMAP_DAYS: i64 = 371;

/// The tools the trend chart stacks, as `app_type`.
const APPS: [&str; 3] = ["codex", "claude", "agy"];

#[derive(Deserialize)]
struct SyncRequest {
    timeline: PathBuf,
    #[serde(default)]
    codex: Vec<CodexIdentity>,
    pace: Option<relay_pace::Tool>,
    grok: Option<PathBuf>,
}

/// Filters every query takes; `account` is the AuthBaton account ID (or a placeholder such as
/// `_session` for the unknown account), matched like cc-switch's provider name.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Scope {
    start: Option<i64>,
    end: Option<i64>,
    app: Option<String>,
    account: Option<String>,
    model: Option<String>,
    /// The period before `start`..`end`, for the page's comparison line.
    previous_start: Option<i64>,
    previous_end: Option<i64>,
}

/// Where the trend chart starts: `start`, or with none (all time) the first day with usage.
fn trend_start(db: &Database, start: Option<i64>, end: i64, scope: &Scope) -> Result<i64, AppError> {
    if let Some(start) = start {
        return Ok(start);
    }
    let first = db.get_first_usage_date(scope.app.as_deref(), scope.account.as_deref(), scope.model.as_deref())?;
    let day = first
        .and_then(|day| chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d").ok())
        .unwrap_or_else(|| chrono::Local::now().date_naive() - chrono::Duration::days(6));
    let midnight = day
        .and_hms_opt(0, 0, 0)
        .and_then(|time| time.and_local_timezone(chrono::Local).earliest())
        .map(|time| time.timestamp())
        .unwrap_or(end - 6 * 86_400);
    Ok(midnight.min(end - 1))
}

fn sync(db: &Database, db_path: &Path, request: SyncRequest) -> Result<Value, AppError> {
    let lock_path = db_path.with_extension("sync.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| AppError::io(&lock_path, e))?;
    // A visible relay switch can refresh its own tool between full imports. Never queue
    // an extra import behind an existing one or advance the full-sync timestamp here.
    if let Some(tool) = request.pace {
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Ok(json!(tool.sample(db, chrono::Utc::now().timestamp())?));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(AppError::io(&lock_path, e)),
        }
    } else {
        // Full imports must serialize so two readers cannot reuse the same cursors.
        lock.lock().map_err(|e| AppError::io(&lock_path, e))?;
    }
    let attribution =
        Attribution::load(&request.timeline, request.codex).map_err(|e| AppError::io(&request.timeline, e))?;
    authbaton::install(attribution);
    if let Some(tool) = request.pace {
        let imported = tool.import_recent(db);
        authbaton::clear();
        imported?;
        return Ok(json!(tool.sample(db, chrono::Utc::now().timestamp())?));
    }
    let result = usage::services::session_usage::sync_all_unlocked(db);
    authbaton::clear();
    if let Some(root) = request.grok {
        usage::grok::sync(db, &root, &[])?;
        let isolated = root.with_file_name(".grok-authbaton");
        if isolated.is_dir() && !isolated.is_symlink() {
            usage::grok::sync(db, &isolated, &[])?;
        }
    }
    let folded = db.rollup_and_prune(RETAIN_DAYS)?;
    if folded > 0 {
        // Pruned detail rows leave free pages; give them back (cc-switch does this in its backup task).
        db.reclaim_free_pages()?;
    }
    usage::authbaton::record_sync(db, chrono::Utc::now().timestamp_millis())?;
    Ok(json!({ "sync": result, "folded": folded }))
}

fn query(db: &Database, request: Value) -> Result<Value, AppError> {
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::InvalidInput("missing op".into()))?
        .to_string();
    let scope: Scope = serde_json::from_value(request.clone()).unwrap_or_default();
    let (start, end) = (scope.start, scope.end);
    let (app, account, model) = (scope.app.as_deref(), scope.account.as_deref(), scope.model.as_deref());
    let field = |key: &str| request.get(key).cloned().unwrap_or(Value::Null);
    let to_value = |value: Result<Value, serde_json::Error>| {
        value.map_err(|e| AppError::Message(format!("encode result: {e}")))
    };
    if app == Some("grokbuild") && matches!(op.as_str(), "dashboard" | "summary" | "logs") {
        return usage::grok::query(db, &request);
    }
    match op.as_str() {
        // Everything the usage page shows for one filter, in one process start.
        "dashboard" => {
            let heat_end = chrono::Local::now().timestamp();
            let heat_start = heat_end - HEATMAP_DAYS * 86_400;
            let trend_end = end.unwrap_or(heat_end);
            let trend_from = trend_start(db, start, trend_end, &scope)?;
            // One series per tool for the stacked columns (only the chosen one when filtered).
            let mut trends_by_app = serde_json::Map::new();
            for tool in APPS.iter().filter(|tool| app.is_none_or(|app| app == **tool)) {
                let series = db.get_daily_trends(Some(trend_from), Some(trend_end), Some(tool), account, model)?;
                trends_by_app.insert(tool.to_string(), serde_json::to_value(series).map_err(|e| AppError::Message(e.to_string()))?);
            }
            let previous = match (scope.previous_start, scope.previous_end) {
                (Some(from), Some(to)) => Some(db.get_usage_summary(Some(from), Some(to), app, account, model)?),
                _ => None,
            };
            Ok(json!({
                "summary": db.get_usage_summary(start, end, app, account, model)?,
                "previous": previous,
                "byApp": db.get_usage_summary_by_app(start, end, account, model)?,
                "trendsByApp": trends_by_app,
                "heatmap": db.get_daily_trends(Some(heat_start), Some(heat_end), app, account, model)?,
                "accounts": db.get_provider_stats(start, end, app, account, model)?,
                "models": db.get_model_stats(start, end, app, account, model)?,
                "firstDate": db.get_first_usage_date(app, account, model)?,
                "lastSync": usage::authbaton::last_sync(db)?,
            }))
        }
        "summary" => to_value(serde_json::to_value(db.get_usage_summary(start, end, app, account, model)?)),
        "logs" => {
            let filters = LogFilters {
                app_type: scope.app.clone(),
                provider_name: scope.account.clone(),
                model: scope.model.clone(),
                status_code: None,
                start_date: start,
                end_date: end,
            };
            let page = field("page").as_u64().unwrap_or(0) as u32;
            let page_size = field("pageSize").as_u64().unwrap_or(50).clamp(1, 500) as u32;
            to_value(serde_json::to_value(db.get_request_logs(&filters, page, page_size)?))
        }
        "pricing" => Ok(json!({
            "models": model_pricing::list_model_pricing(db)?,
            "syncedAt": usage::authbaton::prices_synced(db)?,
        })),
        "pricing_update" => {
            let entry: ModelPricingInfo = serde_json::from_value(field("entry"))
                .map_err(|e| AppError::InvalidInput(format!("entry: {e}")))?;
            to_value(serde_json::to_value(model_pricing::update_model_pricing(db, entry)?))
        }
        other => Err(AppError::InvalidInput(format!("unknown op {other}"))),
    }
}

fn run() -> Result<Value, AppError> {
    let mut args = std::env::args().skip(1);
    let (Some(db_path), Some(command)) = (args.next(), args.next()) else {
        return Err(AppError::InvalidInput("usage: usage-service <database> sync|query|pricing-sync".into()));
    };
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| AppError::Message(format!("read stdin: {e}")))?;
    let request: Value = if input.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&input).map_err(|e| AppError::InvalidInput(format!("request: {e}")))?
    };
    let db_path = PathBuf::from(db_path);
    let db = Database::open(&db_path)?;
    match command.as_str() {
        "sync" => {
            let request: SyncRequest = serde_json::from_value(request)
                .map_err(|e| AppError::InvalidInput(format!("request: {e}")))?;
            sync(&db, &db_path, request)
        }
        "query" => query(&db, request),
        "grok-sync" => {
            let path = request.get("root").and_then(Value::as_str)
                .ok_or_else(|| AppError::InvalidInput("missing Grok directory".into()))?;
            Ok(json!({ "turns": usage::grok::sync(&db, Path::new(path), &[])? }))
        }
        // `{"file": …}`: models.dev's api.json, which the service downloaded.
        "pricing-sync" => {
            let path = request
                .get("file")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .ok_or_else(|| AppError::InvalidInput("missing file".into()))?;
            let bytes = std::fs::read(&path).map_err(|e| AppError::io(&path, e))?;
            let data: Value = serde_json::from_slice(&bytes)
                .map_err(|e| AppError::InvalidInput(format!("models.dev: {e}")))?;
            let result = usage::models_dev::sync(&db, &data)?;
            usage::authbaton::record_prices(&db, chrono::Utc::now().timestamp_millis())?;
            Ok(result)
        }
        other => Err(AppError::InvalidInput(format!("unknown command {other}"))),
    }
}

fn main() {
    match run() {
        Ok(result) => println!("{}", json!({ "ok": true, "result": result })),
        Err(error) => {
            println!("{}", json!({ "ok": false, "error": error.to_string() }));
            std::process::exit(1);
        }
    }
}
