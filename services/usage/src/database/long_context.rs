//! V1 charged the short rate for every Codex session request. Keep the original
//! base prices, including user edits, without needing the original rollout files.

use crate::error::AppError;
use crate::proxy::usage::calculator::{CostBreakdown, CostCalculator};
use crate::proxy::usage::parser::TokenUsage;
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_TOTAL;
use crate::services::usage_stats::{find_model_pricing, uses_long_context, LONG_CONTEXT_THRESHOLD};
use rusqlite::{params, Transaction};
use rust_decimal::Decimal;

pub(super) fn reprice(tx: &Transaction<'_>) -> Result<(), AppError> {
    // The previous binary resets user_version to 1 on open. Keep a separate
    // receipt in the same transaction so an app rollback cannot double the rates.
    if tx.execute(
        "INSERT OR IGNORE INTO authbaton_meta (key, value) VALUES ('codex_long_context_v1', '1')",
        [],
    )? == 0
    {
        return Ok(());
    }

    // V1 session imports store total input including cache reads and writes.
    // Daily rollups have lost the individual request lengths and cannot be tiered.
    let mut select = tx.prepare(
        "SELECT request_id, model, input_tokens, input_cost_usd, output_cost_usd,
                cache_read_cost_usd, cache_creation_cost_usd, cost_multiplier,
                output_tokens, cache_read_tokens, cache_creation_tokens, total_cost_usd
         FROM proxy_request_logs
         WHERE app_type='codex' AND data_source='codex_session'
           AND input_token_semantics=?1 AND input_tokens>?2 AND pricing_model IS NULL",
    )?;
    let mut changes = Vec::new();
    let mut rows = select.query(params![INPUT_TOKEN_SEMANTICS_TOTAL, LONG_CONTEXT_THRESHOLD])?;
    while let Some(row) = rows.next()? {
        let model: String = row.get(1)?;
        let input_tokens: u32 = row.get(2)?;
        if !uses_long_context("codex", &model, input_tokens.into()) {
            continue;
        }
        let amount = |index: usize| -> Result<Decimal, AppError> {
            row.get::<_, String>(index)?
                .parse()
                .map_err(|e| AppError::Database(format!("Invalid Codex cost: {e}")))
        };
        let multiplier = amount(7)?;
        let old = amount(11)?;
        let cost = if old.is_zero() {
            // V1 had no built-in Astra 6.3 price before the first price sync.
            let Some(price) = find_model_pricing(tx, &model) else {
                continue;
            };
            let usage = TokenUsage {
                input_tokens,
                output_tokens: row.get(8)?,
                cache_read_tokens: row.get(9)?,
                cache_creation_tokens: row.get(10)?,
                model: Some(model),
                ..Default::default()
            };
            CostCalculator::calculate_for_app("codex", &usage, &price, multiplier)
        } else {
            CostBreakdown::from_base(
                amount(3)?,
                amount(4)?,
                amount(5)?,
                amount(6)?,
                multiplier,
                true,
            )
        };
        if !cost.total_cost.is_zero() && cost.total_cost != old {
            changes.push((row.get::<_, String>(0)?, cost));
        }
    }

    let mut update = tx.prepare(
        "UPDATE proxy_request_logs SET input_cost_usd=?1, output_cost_usd=?2,
                cache_read_cost_usd=?3, cache_creation_cost_usd=?4, total_cost_usd=?5
         WHERE request_id=?6",
    )?;
    for (id, cost) in changes {
        update.execute(params![
            cost.input_cost.to_string(),
            cost.output_cost.to_string(),
            cost.cache_read_cost.to_string(),
            cost.cache_creation_cost.to_string(),
            cost.total_cost.to_string(),
            id,
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use rusqlite::Connection;

    #[test]
    fn upgrade_is_atomic_and_keeps_historical_prices_and_daily_totals() -> Result<(), AppError> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.sqlite3");
        let conn = Connection::open(&path)?;
        Database::create_tables_on_conn(&conn)?;
        conn.execute_batch(
            "PRAGMA user_version=1;
             INSERT INTO proxy_request_logs
              (request_id, provider_id, app_type, data_source, model, input_token_semantics,
               input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
               input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
               cost_multiplier, total_cost_usd, latency_ms, status_code, created_at)
             VALUES
              ('long', 'p', 'codex', 'codex_session', 'gpt-6.3-astra', 1,
               300000, 1000, 280000, 10000, '0.1', '0.05', '0.28', '0.125', '2', '1.11', 0, 200, 42);
             INSERT INTO proxy_request_logs
              (request_id, provider_id, app_type, data_source, model, input_token_semantics,
               input_tokens, cache_read_tokens, latency_ms, status_code, created_at)
             VALUES ('missing', 'p', 'codex', 'codex_session', 'gpt-6.3-astra', 1, 300000, 290000, 0, 200, 43);
             INSERT INTO usage_daily_rollups
              (date, app_type, provider_id, model, request_count, input_tokens, total_cost_usd)
             VALUES ('2026-10-01', 'codex', 'p', 'gpt-6.1-terra', 10, 1000000, '1');
             CREATE TRIGGER reject_reprice BEFORE UPDATE ON proxy_request_logs
             BEGIN SELECT RAISE(ABORT, 'interrupted'); END;",
        )?;
        assert!(Database::open(&path).is_err());
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))?,
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM authbaton_meta", [], |r| r
                .get::<_, i32>(0))?,
            0
        );
        conn.execute_batch("DROP TRIGGER reject_reprice")?;

        for reopen in 0..3 {
            if reopen == 2 {
                conn.execute_batch("PRAGMA user_version=1")?;
            }
            drop(Database::open(&path)?);
            let cost = |id: &str| -> Result<Decimal, AppError> {
                let value: String = conn.query_row(
                    "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| r.get(0),
                )?;
                Ok(value.parse().unwrap())
            };
            // Historical prices differ from today's seed. Only apply the context factors.
            assert_eq!(cost("long")?, Decimal::new(217, 2));
            assert_eq!(cost("missing")?, Decimal::new(392, 3));
            let daily: String =
                conn.query_row("SELECT total_cost_usd FROM usage_daily_rollups", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(daily, "1");
        }
        Ok(())
    }
}
