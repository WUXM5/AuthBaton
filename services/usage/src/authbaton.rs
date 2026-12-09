//! AuthBaton's part: which account each imported request belongs to.
//!
//! Session logs do not say which account sent a request (Claude Code's JSONL has no account field;
//! Codex only names the account that created the session). AuthBaton's service appends a line to a
//! timeline file whenever the account a client uses changes, and the importers ask here. A request
//! before the first line for its client, or while no account AuthBaton knows was in use, keeps
//! cc-switch's placeholder (`_session`, `_codex_session`, `_agy_session`): the window shows it as
//! an unknown account rather than guessing.
//!
//! The rows store the AuthBaton account ID in `provider_id`, so cc-switch's per-provider queries
//! give per-account numbers unchanged. Account names never enter the usage database.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::RwLock;

/// The clients a timeline line can be about.
pub const CLAUDE_CODE: &str = "claude-code";
/// The Code tab in Claude Desktop: the Code account while seamless switching leases it, the
/// desktop's own sign-in otherwise. The service decides and writes which.
pub const CLAUDE_DESKTOP_CODE: &str = "claude-desktop-code";
/// Codex CLI, IDE extensions and `codex exec`: the default login (`~/.codex/auth.json`).
pub const CODEX: &str = "codex";
/// The Codex desktop app, whose live login can differ from the default file.
pub const CODEX_DESKTOP: &str = "codex-desktop";
pub const ANTIGRAVITY: &str = "antigravity";

/// One line of the timeline file: from `at` (unix seconds) on, `tool` used `account`
/// (`None`: signed out, or signed in with a login AuthBaton does not manage).
#[derive(Debug, Clone, Deserialize)]
pub struct Change {
    pub at: f64,
    pub tool: String,
    pub account: Option<String>,
}

/// The account that created a Codex session, from its `session_meta`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodexCreator {
    pub user: String,
    pub workspace: String,
}

/// What a Codex session's root `session_meta` says about who ran it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexSession {
    pub creator: Option<CodexCreator>,
    /// Written by the desktop app (`originator: "Codex Desktop"`).
    pub desktop: bool,
}

impl CodexSession {
    pub fn from_meta(payload: &serde_json::Value) -> Self {
        let field = |key: &str| {
            payload
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let creator = field("creator_user_id")
            .zip(field("creator_account_id"))
            .map(|(user, workspace)| CodexCreator { user, workspace });
        let desktop = field("originator").is_some_and(|o| o.eq_ignore_ascii_case("Codex Desktop"));
        Self { creator, desktop }
    }
}

/// A Codex account's identity as its ID token states it (`chatgpt_user_id`, `chatgpt_account_id`).
#[derive(Debug, Clone, Deserialize)]
pub struct CodexIdentity {
    pub account: String,
    pub user: String,
    pub workspace: String,
}

#[derive(Debug, Default)]
pub struct Attribution {
    /// Per client, the changes in time order.
    lines: HashMap<String, Vec<(i64, Option<String>)>>,
    codex: HashMap<CodexCreator, String>,
}

impl Attribution {
    pub fn new(changes: impl IntoIterator<Item = Change>, codex: Vec<CodexIdentity>) -> Self {
        let mut lines: HashMap<String, Vec<(i64, Option<String>)>> = HashMap::new();
        for change in changes {
            lines
                .entry(change.tool)
                .or_default()
                .push((change.at.floor() as i64, change.account));
        }
        for line in lines.values_mut() {
            // Stable: two changes in the same second keep the file's order, the later one wins.
            line.sort_by_key(|(at, _)| *at);
        }
        let codex = codex
            .into_iter()
            .map(|identity| {
                (
                    CodexCreator {
                        user: identity.user,
                        workspace: identity.workspace,
                    },
                    identity.account,
                )
            })
            .collect();
        Self { lines, codex }
    }

    /// Reads the timeline file; a missing file is an empty timeline, unreadable lines are skipped.
    pub fn load(timeline: &Path, codex: Vec<CodexIdentity>) -> std::io::Result<Self> {
        let text = match std::fs::read_to_string(timeline) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let changes = text
            .lines()
            .filter_map(|line| serde_json::from_str::<Change>(line).ok());
        Ok(Self::new(changes, codex))
    }

    /// `None` when the timeline does not reach back to `at`; `Some(None)` when it does and no
    /// AuthBaton account was in use.
    fn at(&self, tool: &str, at: i64) -> Option<Option<&str>> {
        let line = self.lines.get(tool)?;
        let index = line.partition_point(|(from, _)| *from <= at);
        let (_, account) = line.get(index.checked_sub(1)?)?;
        Some(account.as_deref())
    }

    pub fn claude(&self, at: i64, entrypoint: Option<&str>) -> Option<&str> {
        let tool = if entrypoint == Some("claude-desktop") {
            CLAUDE_DESKTOP_CODE
        } else {
            CLAUDE_CODE
        };
        self.at(tool, at).flatten()
    }

    /// The timeline wins where it reaches: Codex keeps a session going after AuthBaton switches
    /// accounts, so the creator is only right for the turns before the switch.
    pub fn codex(&self, at: i64, session: Option<&CodexSession>) -> Option<&str> {
        let tool = if session.is_some_and(|s| s.desktop) {
            CODEX_DESKTOP
        } else {
            CODEX
        };
        match self.at(tool, at) {
            Some(account) => account,
            None => session
                .and_then(|s| s.creator.as_ref())
                .and_then(|creator| self.codex.get(creator))
                .map(String::as_str),
        }
    }

    pub fn antigravity(&self, at: i64) -> Option<&str> {
        self.at(ANTIGRAVITY, at).flatten()
    }
}

static CURRENT: RwLock<Option<Attribution>> = RwLock::new(None);

/// Used by the importers until [`clear`]. Without it every row keeps its placeholder, which is
/// what cc-switch's own tests expect.
pub fn install(attribution: Attribution) {
    *CURRENT.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(attribution);
}

pub fn clear() {
    *CURRENT.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

fn with<T>(f: impl FnOnce(&Attribution) -> Option<T>) -> Option<T> {
    let current = CURRENT.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    current.as_ref().and_then(f)
}

/// The account a row belongs to when nothing tells which one it was.
pub fn unknown(app: &str) -> &'static str {
    match app {
        "codex" => "_codex_session",
        "agy" => "_agy_session",
        _ => "_session",
    }
}

/// `provider_id` for a Claude Code request at `at` (unix seconds).
pub fn claude_account(at: i64, entrypoint: Option<&str>) -> String {
    with(|a| a.claude(at, entrypoint).map(str::to_string)).unwrap_or_else(|| unknown("claude").into())
}

/// `provider_id` for a Codex request at `at` (unix seconds).
pub fn codex_account(at: i64, session: Option<&CodexSession>) -> String {
    with(|a| a.codex(at, session).map(str::to_string)).unwrap_or_else(|| unknown("codex").into())
}

/// `provider_id` for an Antigravity request at `at` (unix seconds).
pub fn agy_account(at: i64) -> String {
    with(|a| a.antigravity(at).map(str::to_string)).unwrap_or_else(|| unknown("agy").into())
}

/// When the last full import finished (unix milliseconds); kept in the database because every
/// command is a new process.
pub fn record_sync(db: &crate::database::Database, at_ms: i64) -> Result<(), crate::error::AppError> {
    record_time(db, "last_sync_ms", at_ms)
}

pub fn last_sync(db: &crate::database::Database) -> Result<Option<i64>, crate::error::AppError> {
    recorded_time(db, "last_sync_ms")
}

/// When prices last came from models.dev (`crate::models_dev`).
pub fn record_prices(db: &crate::database::Database, at_ms: i64) -> Result<(), crate::error::AppError> {
    record_time(db, "prices_synced_ms", at_ms)
}

pub fn prices_synced(db: &crate::database::Database) -> Result<Option<i64>, crate::error::AppError> {
    recorded_time(db, "prices_synced_ms")
}

fn record_time(db: &crate::database::Database, key: &str, at_ms: i64) -> Result<(), crate::error::AppError> {
    let conn = crate::database::lock_conn!(db.conn);
    conn.execute(
        "INSERT INTO authbaton_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key.to_string(), at_ms.to_string()],
    )?;
    Ok(())
}

fn recorded_time(db: &crate::database::Database, key: &str) -> Result<Option<i64>, crate::error::AppError> {
    use rusqlite::OptionalExtension;
    let conn = crate::database::lock_conn!(db.conn);
    let value: Option<String> = conn
        .query_row("SELECT value FROM authbaton_meta WHERE key = ?1", [key], |row| row.get(0))
        .optional()?;
    Ok(value.and_then(|value| value.parse().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{lock_conn, Database};
    use crate::error::AppError;
    use serde_json::json;
    use std::fs;

    // Dates in 2031 keep these timelines away from cc-switch's own tests, which import rows in
    // 2026 while this one may be installed.
    fn ts(rfc: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(rfc).unwrap().timestamp()
    }

    fn change(at: &str, tool: &str, account: Option<&str>) -> Change {
        Change {
            at: ts(at) as f64,
            tool: tool.to_string(),
            account: account.map(str::to_string),
        }
    }

    #[test]
    fn a_request_belongs_to_the_account_in_use_from_that_second() {
        let a = Attribution::new(
            [
                change("2031-06-07T09:00:00Z", CLAUDE_CODE, Some("a")),
                change("2031-06-07T11:00:00Z", CLAUDE_CODE, Some("b")),
                change("2031-06-07T13:00:00Z", CLAUDE_CODE, None),
            ],
            vec![],
        );
        assert_eq!(a.claude(ts("2031-06-07T08:59:59Z"), Some("cli")), None);
        assert_eq!(a.claude(ts("2031-06-07T09:00:00Z"), Some("cli")), Some("a"));
        assert_eq!(a.claude(ts("2031-06-07T10:59:59Z"), None), Some("a"));
        assert_eq!(a.claude(ts("2031-06-07T11:00:00Z"), Some("sdk-cli")), Some("b"));
        assert_eq!(a.claude(ts("2031-06-07T13:30:00Z"), Some("cli")), None);
    }

    #[test]
    fn the_desktop_code_tab_follows_its_own_line() {
        let a = Attribution::new(
            [
                change("2031-06-07T09:00:00Z", CLAUDE_CODE, Some("code")),
                change("2031-06-07T09:00:00Z", CLAUDE_DESKTOP_CODE, Some("desk")),
            ],
            vec![],
        );
        assert_eq!(a.claude(ts("2031-06-07T10:00:00Z"), Some("claude-desktop")), Some("desk"));
        assert_eq!(a.claude(ts("2031-06-07T10:00:00Z"), Some("cli")), Some("code"));
    }

    #[test]
    fn codex_uses_the_timeline_where_it_reaches_and_the_creator_before() {
        let creator = CodexSession {
            creator: Some(CodexCreator {
                user: "user-1".into(),
                workspace: "ws-1".into(),
            }),
            desktop: false,
        };
        let stranger = CodexSession {
            creator: Some(CodexCreator {
                user: "user-9".into(),
                workspace: "ws-1".into(),
            }),
            desktop: false,
        };
        let desktop = CodexSession {
            desktop: true,
            ..creator.clone()
        };
        let a = Attribution::new(
            [
                change("2031-06-07T10:00:00Z", CODEX, Some("x")),
                change("2031-06-07T12:00:00Z", CODEX, None),
                change("2031-06-07T10:00:00Z", CODEX_DESKTOP, Some("desk")),
            ],
            vec![CodexIdentity {
                account: "creator".into(),
                user: "user-1".into(),
                workspace: "ws-1".into(),
            }],
        );
        assert_eq!(a.codex(ts("2031-06-07T09:00:00Z"), Some(&creator)), Some("creator"));
        assert_eq!(a.codex(ts("2031-06-07T09:00:00Z"), Some(&stranger)), None);
        assert_eq!(a.codex(ts("2031-06-07T09:00:00Z"), None), None);
        // The session was created by `creator`, but AuthBaton had switched Codex to `x`.
        assert_eq!(a.codex(ts("2031-06-07T10:30:00Z"), Some(&creator)), Some("x"));
        // Signed in with a login AuthBaton does not manage: unknown, not the creator.
        assert_eq!(a.codex(ts("2031-06-07T12:30:00Z"), Some(&creator)), None);
        // The desktop app has its own line; before it, the creator again.
        assert_eq!(a.codex(ts("2031-06-07T10:30:00Z"), Some(&desktop)), Some("desk"));
        assert_eq!(a.codex(ts("2031-06-07T09:00:00Z"), Some(&desktop)), Some("creator"));
    }

    #[test]
    fn the_timeline_file_skips_lines_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timeline.jsonl");
        fs::write(
            &path,
            format!(
                "{}\nnot json\n{}\n",
                json!({"at": ts("2031-06-07T09:00:00Z") as f64 + 0.5, "tool": ANTIGRAVITY, "account": "g"}),
                json!({"at": ts("2031-06-07T10:00:00Z"), "tool": ANTIGRAVITY, "account": null}),
            ),
        )
        .unwrap();
        let a = Attribution::load(&path, vec![]).unwrap();
        assert_eq!(a.antigravity(ts("2031-06-07T09:30:00Z")), Some("g"));
        assert_eq!(a.antigravity(ts("2031-06-07T10:30:00Z")), None);
        let missing = Attribution::load(&dir.path().join("none.jsonl"), vec![]).unwrap();
        assert_eq!(missing.antigravity(ts("2031-06-07T09:30:00Z")), None);
    }

    fn claude_line(id: &str, at: &str, entrypoint: &str, output: u64) -> String {
        json!({
            "type": "assistant",
            "entrypoint": entrypoint,
            "message": {
                "id": id,
                "model": "claude-opus-4-8",
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": output,
                          "cache_read_input_tokens": 100, "cache_creation_input_tokens": 0}
            },
            "timestamp": at,
            "sessionId": "s1"
        })
        .to_string()
    }

    fn codex_token_count(total_in: u64, total_out: u64, last_in: u64, last_out: u64, at: &str) -> serde_json::Value {
        json!({
            "timestamp": at,
            "type": "event_msg",
            "payload": {"type": "token_count", "info": {
                "total_token_usage": {"input_tokens": total_in, "cached_input_tokens": 0,
                    "output_tokens": total_out, "reasoning_output_tokens": 0, "total_tokens": total_in + total_out},
                "last_token_usage": {"input_tokens": last_in, "cached_input_tokens": 0,
                    "output_tokens": last_out, "reasoning_output_tokens": 0, "total_tokens": last_in + last_out}
            }}
        })
    }

    #[test]
    #[serial_test::serial]
    fn import_stores_the_account_and_stats_group_by_it() -> Result<(), AppError> {
        let home = crate::test_support::TestHome::new();
        let project = home.path().join(".claude/projects/p");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("s1.jsonl"),
            [
                claude_line("msg_early", "2031-06-07T08:00:00Z", "cli", 1),
                claude_line("msg_a", "2031-06-07T10:00:00Z", "cli", 2),
                claude_line("msg_b", "2031-06-07T12:00:00Z", "cli", 3),
                claude_line("msg_desk", "2031-06-07T12:30:00Z", "claude-desktop", 4),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();

        let thread = "00000000-0000-4000-8000-0000000000aa";
        let day = home.path().join(".codex/sessions/2031/06/07");
        fs::create_dir_all(&day).unwrap();
        let rollout = [
            json!({"timestamp": "2031-06-07T07:00:00Z", "type": "session_meta", "payload": {
                "id": thread, "source": "cli",
                "creator_user_id": "user-1", "creator_account_id": "ws-1"}}),
            json!({"timestamp": "2031-06-07T07:00:01Z", "type": "turn_context", "payload": {"model": "gpt-5.5"}}),
            codex_token_count(100, 10, 100, 10, "2031-06-07T07:10:00Z"),
            codex_token_count(300, 30, 200, 20, "2031-06-07T10:10:00Z"),
        ]
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
            + "\n";
        fs::write(
            day.join(format!("rollout-2031-06-07T07-00-00-{thread}.jsonl")),
            rollout,
        )
        .unwrap();

        install(Attribution::new(
            [
                change("2031-06-07T09:00:00Z", CLAUDE_CODE, Some("claude-a")),
                change("2031-06-07T11:00:00Z", CLAUDE_CODE, Some("claude-b")),
                change("2031-06-07T09:00:00Z", CLAUDE_DESKTOP_CODE, Some("claude-desk")),
                change("2031-06-07T10:00:00Z", CODEX, Some("codex-x")),
            ],
            vec![CodexIdentity {
                account: "codex-creator".into(),
                user: "user-1".into(),
                workspace: "ws-1".into(),
            }],
        ));
        let db = Database::memory()?;
        let result = crate::services::session_usage::sync_all_unlocked(&db);
        clear();
        assert!(result.errors.is_empty(), "{:?}", result.errors);

        let rows: Vec<(String, String, i64)> = {
            let conn = lock_conn!(db.conn);
            let mut stmt = conn.prepare(
                "SELECT app_type, provider_id, output_tokens FROM proxy_request_logs ORDER BY app_type, created_at",
            )?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        let expect = |app: &str, account: &str, output: i64| (app.to_string(), account.to_string(), output);
        assert_eq!(
            rows,
            vec![
                expect("claude", "_session", 1),
                expect("claude", "claude-a", 2),
                expect("claude", "claude-b", 3),
                expect("claude", "claude-desk", 4),
                expect("codex", "codex-creator", 10),
                expect("codex", "codex-x", 20),
            ]
        );

        let stats = db.get_provider_stats(None, None, Some("claude"), None, None)?;
        let mut by_account: Vec<(String, u64)> = stats
            .iter()
            .map(|s| (s.provider_name.clone(), s.request_count))
            .collect();
        by_account.sort();
        assert_eq!(
            by_account,
            vec![
                ("Claude (Session)".to_string(), 1),
                ("claude-a".to_string(), 1),
                ("claude-b".to_string(), 1),
                ("claude-desk".to_string(), 1),
            ]
        );
        // Filtering by an account narrows the summary to its rows.
        let summary = db.get_usage_summary(None, None, Some("codex"), Some("codex-x"), None)?;
        assert_eq!((summary.total_requests, summary.total_output_tokens), (1, 20));
        Ok(())
    }
}
