//! Per-tool activity for the relay switch. Only aggregate counts leave the usage process.
//! The normal usage import owns retention, pricing and the last-full-sync timestamp.

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::{session_usage, session_usage_agy, session_usage_codex, sql_helpers};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Claude,
    Codex,
    Agy,
}

impl Tool {
    // A normal import can be ten minutes behind. Reuse its exact parsers, attribution and
    // cursors, but only for this page's recently modified sessions, under the same sync lock.
    pub fn import_recent(self, db: &Database) -> Result<(), AppError> {
        // On first open, even earlier sessions from today may not have run through
        // the scheduled import yet. The cursors skip already imported content.
        let since = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
        let cursors = session_usage::load_sync_cursors(db)?;
        match self {
            Self::Claude => session_usage::sync_claude_since(db, &cursors, Some(since))?,
            Self::Codex => session_usage_codex::sync_codex_since(db, &cursors, Some(since))?,
            Self::Agy => session_usage_agy::sync_agy_since(db, &cursors, Some(since))?,
        };
        Ok(())
    }

    pub fn sample(self, db: &Database, now: i64) -> Result<Sample, AppError> {
        let app = match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        };
        // The 30-day retention window always covers this day. Anchor all buckets at the
        // same second: bucket 0 is (now-60, now], even across a date or time-zone change.
        let sql = format!(
            "SELECT (?1 - l.created_at) / 60 AS age, SUM({tokens}), MAX(l.created_at)
             FROM proxy_request_logs l
             WHERE l.created_at > ?1 - 86400 AND l.created_at <= ?1
               AND l.app_type IN (?2, CASE WHEN ?2 = 'claude' THEN 'claude-desktop' ELSE ?2 END)
               AND {tokens} > 0
             GROUP BY age",
            tokens = sql_helpers::real_total_tokens_sql("l")
        );
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params![now, app])?;
        let mut sample = Sample::default();
        let mut history = Vec::new();
        while let Some(row) = rows.next()? {
            let tokens: u64 = row.get(1)?;
            if row.get::<_, i64>(0)? == 0 {
                sample.tokens = tokens;
                sample.active_until = row.get::<_, i64>(2)? + 60;
            } else {
                history.push(tokens);
            }
        }
        sample.bands = bands(&mut history);
        Ok(sample)
    }
}

pub(super) fn modified_since(path: &Path, since: SystemTime) -> bool {
    path.metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|time| time >= since)
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    tokens: u64,
    active_until: i64,
    bands: Option<Bands>,
}

#[derive(Debug, Serialize)]
struct Bands {
    low: f64,
    high: f64,
}

// The current minute must not set its own thresholds. Ignore idle minutes. Leave a
// dead band around the median so a flat or sparse history doesn't flicker between extremes.
fn bands(minutes: &mut [u64]) -> Option<Bands> {
    if minutes.is_empty() {
        return None;
    }
    minutes.sort_unstable();
    let percentile = |q: f64| {
        let at = (minutes.len() - 1) as f64 * q;
        let a = minutes[at.floor() as usize] as f64;
        let b = minutes[at.ceil() as usize] as f64;
        a + (b - a) * at.fract()
    };
    let median = percentile(0.5);
    Some(Bands {
        low: percentile(0.25).min(median * 0.8),
        high: percentile(0.75).max(median * 1.2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_minute_and_day_use_event_time_and_normalized_tokens() {
        let db = Database::memory().unwrap();
        let now = 1_800_000_009i64;
        for (i, (app, age, tokens, cached)) in [
            ("codex", -1, 700, 0),
            ("codex", 0, 0, 0),
            ("codex", 1, 100, 40),
            ("codex", 59, 25, 0),
            ("codex", 60, 200, 0),
            ("codex", 119, 100, 0),
            ("codex", 86_399, 300, 0),
            ("codex", 86_400, 990, 0),
            ("claude", 2, 10, 90),
            ("claude-desktop", 20, 1, 0),
            ("agy", 3, 80, 0),
        ]
        .into_iter()
        .enumerate()
        {
            db.conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO proxy_request_logs (request_id, provider_id, app_type, model,
                 created_at, input_tokens, cache_read_tokens, latency_ms, status_code)
                 VALUES (?1, 'test', ?2, 'model', ?3, ?4, ?5, 1, 200)",
                    rusqlite::params![i, app, now - age, tokens, cached],
                )
                .unwrap();
        }
        let sample = Tool::Codex.sample(&db, now).unwrap();
        assert_eq!(sample.tokens, 125);
        assert_eq!(sample.active_until, now + 59);
        let b = sample.bands.unwrap();
        assert_eq!((b.low, b.high), (240.0, 360.0));
        let claude = Tool::Claude.sample(&db, now).unwrap();
        assert_eq!(claude.tokens, 101);
        assert!(claude.bands.is_none());
        assert_eq!(Tool::Agy.sample(&db, now).unwrap().tokens, 80);
        let idle = Tool::Claude.sample(&db, now + 58).unwrap();
        assert_eq!((idle.tokens, idle.active_until), (0, 0));
    }

    #[test]
    fn thresholds_scale_with_activity_instead_of_an_absolute_token_count() {
        assert!(bands(&mut []).is_none());
        for factor in [1, 10_000] {
            let mut history = [500, 100, 1000, 200, 300].map(|n| n * factor);
            let b = bands(&mut history).unwrap();
            assert_eq!(b.low, (200 * factor) as f64);
            assert_eq!(b.high, (500 * factor) as f64);
        }
        let flat = bands(&mut [100]).unwrap();
        assert_eq!((flat.low, flat.high), (80.0, 120.0));
    }
}
