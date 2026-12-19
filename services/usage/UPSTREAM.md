# Upstream: cc-switch

This crate is derived from [cc-switch](https://github.com/farion1231/cc-switch) 4.0.50, commit
`9e598900b` (2026-12-08), MIT, Copyright (c) 2025 Jason Young (`LICENSE-cc-switch.txt`). Files keep
cc-switch's paths under `src-tauri/src/` so a later upstream version can be compared file by file.

## Copied with small changes

| File | Changes |
|---|---|
| `services/session_usage.rs` | Sync steps cut to Claude, Codex, Antigravity; `std::sync::Mutex` instead of tokio's; `entrypoint` kept per message; `provider_id` from `authbaton::claude_account` |
| `services/session_usage_codex.rs` (+ `tests.rs`) | Session creator kept from the root `session_meta`; `provider_id` from `authbaton::codex_account`; rebuild deletes Codex rollups by `app_type`; the manual real-corpus replay test removed |
| `services/session_usage_agy.rs` (+ `native_models.rs`, `orchestrator_tests.rs`) | cc-switch's aggregation-key decoding removed; `provider_id` from `authbaton::agy_account`; tests for aggregation, the proxy logger and T3 Code roots removed; fixture path `tests/fixtures/sessions/agy.jsonl` |
| `services/usage_stats.rs` (+ `tests.rs`), `proxy/usage/calculator.rs` | Codex long-context estimates for imports and missing prices. Omitted one calculator test that needs the proxy parser |
| `database/dao/usage_rollup.rs`, `services/sql_helpers.rs`, `codex_rollout_file.rs` | Updated the pre-rollup pricing test |
| `proxy/usage/parser.rs` | Only `TokenUsage` and the helpers session logs need; the proxy-response parsers and their helpers removed |
| `database/schema.rs` | Only the usage tables, plus `authbaton_meta` and the GPT-6.3 Astra base price. Omits upstream provider migrations and `repair_current_model_pricing` |
| `services/model_pricing.rs` | Edits go to the database only (no `model-pricing.json`) |
| `models_dev.rs` | cc-switch's models.dev price sync, ported from its TypeScript (`src/lib/modelsDevPricing.ts`, `modelsDev.ts`, `modelsDevAutoSync.ts`): the newest six models of each common family, written with `update_model_pricing_batch`; no per-model picker or exclusions. The service downloads the list every six hours and runs `usage-service <database> pricing-sync` on it |
| `session_manager/providers/agy.rs` | Only finding transcripts and conversation databases (CLI, desktop, IDE, ACP roots) |
| `test_support.rs` | Unchanged |

## Written for AuthBaton

`authbaton.rs` (which account a request belongs to), `main.rs` (the `usage-service` command: `sync`, `query`,
`pricing-sync`; the dashboard query adds one trend series per tool and the previous period), and
small stand-ins for cc-switch modules the copied code imports: `error.rs`, `database/mod.rs`,
`config.rs`, `codex_config.rs`, `agy_config.rs`, `app_config.rs`, `claude_desktop_config.rs`,
`sync_utils.rs`, `usage_events.rs`, `settings.rs`, `live/mod.rs`.

## Codex long-context pricing

The tier calculation follows [cc-switch 4.0.57](https://github.com/farion1231/cc-switch/blob/3580f33c0860df60035ef643aeb44f96ca0c805b/src-tauri/src/proxy/usage/codex_pricing.rs)
and the [OpenAI Standard price table](https://developers.openai.com/api/docs/pricing),
including earlier models with published long rates. Fast mode is separate.
AuthBaton's v2 usage database migration in `database/long_context.rs` applies the
factors once to retained request costs, preserving historical base prices.
Daily aggregates lack the request lengths needed to determine the tier.

## Updating

Diff each copied file against the new upstream version, apply fixes to the parsers and queries, and
re-run `cargo test -p usage` (cc-switch's tests come along). Record the new commit here.
