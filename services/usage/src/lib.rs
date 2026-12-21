//! Token usage from Claude Code, Codex and Antigravity session logs, split by AuthBaton account.
//!
//! Derived from cc-switch 4.0.50 (commit 9e598900b, MIT, Copyright (c) 2025 Jason Young; see
//! `LICENSE-cc-switch.txt`). The modules keep cc-switch's paths and names so upstream fixes can be
//! compared file by file; `UPSTREAM.md` lists what was changed. AuthBaton's own part is
//! [`authbaton`]: which account each request belongs to, and the commands the service runs.

#![allow(dead_code)]

pub mod agy_config;
pub mod app_config;
pub mod authbaton;
pub mod claude_desktop_config;
pub mod codex_config;
pub mod codex_rollout_file;
pub mod config;
pub mod database;
pub mod error;
pub mod live;
pub mod grok;
pub mod models_dev;
pub mod proxy;
pub mod services;
pub mod session_manager;
pub mod settings;
pub mod sync_utils;
pub mod usage_events;

#[cfg(test)]
mod test_support;
