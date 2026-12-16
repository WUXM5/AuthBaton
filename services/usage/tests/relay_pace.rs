//! Exercise the same child process used by the app, isolated from the real usage store.
use chrono::Utc;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn sync(home: &Path, tool: Option<&str>) -> Value {
    let mut process = Command::new(env!("CARGO_BIN_EXE_usage-service"))
        .env("CC_SWITCH_TEST_HOME", home)
        .arg(home.join("usage.sqlite3"))
        .arg("sync")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"timeline":home.join("timeline"),"pace":tool});
    writeln!(process.stdin.take().unwrap(), "{request}").unwrap();
    let out = process.wait_with_output().unwrap();
    let mut reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].take()
}

#[test]
fn opening_before_the_first_full_sync_includes_history_from_other_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(".claude/projects/sample");
    fs::create_dir_all(&dir).unwrap();
    for (age, tokens) in [(3600, 120), (300, 40), (1, 180)] {
        let at = Utc::now() - chrono::Duration::seconds(age);
        let mut log = fs::File::create(dir.join(format!("{age}.jsonl"))).unwrap();
        let row = json!({"type":"assistant","timestamp":at.to_rfc3339(),"sessionId":format!("s{age}"),
            "message":{"id":format!("m{age}"),"model":"claude-opus-4-8","stop_reason":"end_turn",
            "usage":{"input_tokens":tokens,"output_tokens":0}}});
        writeln!(log, "{row}").unwrap();
        log.set_modified(at.into()).unwrap();
    }
    let first = sync(tmp.path(), Some("claude"));
    assert_eq!(first["tokens"], 180);
    assert_eq!(first["bands"], json!({"low":60.0,"high":100.0}));
    assert_eq!(sync(tmp.path(), Some("claude")), first);
}

#[test]
fn fresh_logs_are_scoped_and_share_the_full_imports_cursors() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let time = Utc::now().to_rfc3339();
    let id = "f0000000-0000-4000-8000-000000000005";
    let logs = [
        (
            ".claude/projects/example/session.jsonl".to_owned(),
            vec![
                json!({"type":"assistant","timestamp":time,"sessionId":"one","message":{
                "id":"msg1","model":"claude-opus-4-8","stop_reason":"end_turn",
                "usage":{"input_tokens":9,"output_tokens":6,"cache_read_input_tokens":10}}}),
            ],
        ),
        (
            format!(".codex/sessions/rollout-2026-07-10T03-00-00-{id}.jsonl"),
            vec![
                json!({"type":"session_meta","timestamp":time,"payload":{"id":id,"source":"cli"}}),
                json!({"type":"turn_context","timestamp":time,"payload":{"model":"gpt-5"}}),
                json!({"type":"event_msg","timestamp":time,"payload":{"type":"token_count",
                "info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":60,
                    "output_tokens":14,"total_tokens":114}}}}),
            ],
        ),
        (
            ".gemini/antigravity/brain/one/.system_generated/logs/transcript_full.jsonl".to_owned(),
            vec![
                json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":time,
                "model":"gemini-3-pro","input_tokens":90,"output_tokens":9,"cache_read_tokens":2}),
            ],
        ),
    ];
    for (file, events) in logs {
        let path = home.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut log = fs::File::create(&path).unwrap();
        for event in events {
            writeln!(log, "{event}").unwrap();
        }
    }
    fs::write(
        home.join("timeline"),
        r#"{"tool":"claude-code","at":1,"account":"work"}"#,
    )
    .unwrap();
    assert_eq!(sync(home, Some("claude"))["tokens"], 25);
    let db = rusqlite::Connection::open(home.join("usage.sqlite3")).unwrap();
    let row: (i64, String) = db
        .query_row(
            "SELECT COUNT(*), MIN(provider_id) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (1, "work".into()));
    assert_eq!(sync(home, Some("codex"))["tokens"], 114);
    assert_eq!(sync(home, Some("agy"))["tokens"], 101);
    assert_eq!(sync(home, None)["sync"]["imported"], 0);
    assert_eq!(sync(home, Some("claude"))["tokens"], 25);
}
