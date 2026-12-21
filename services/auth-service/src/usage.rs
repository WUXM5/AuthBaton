//! Usage statistics (v0.45). The service keeps a timeline of which account each client used, and
//! every ten minutes runs the bundled `usage-service` (crate `services/usage`, derived from
//! cc-switch) to import Claude Code, Codex and Antigravity session logs into `usage.sqlite3`. The
//! usage page reads that database through the same binary. Every six hours it also downloads
//! models.dev's public price list (cc-switch's way of keeping prices current) and hands the file to
//! `usage-service pricing-sync`. That unauthenticated GET is the only request here, and nothing
//! touches a credential: the timeline holds times and account IDs, the import only token counts.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const TIMELINE: &str = "usage-timeline.jsonl";
pub const DATABASE: &str = "usage.sqlite3";
/// cc-switch scans in the background every ten minutes; the page asks for a scan when it opens.
const EVERY: u64 = 600;
/// The first scan waits for the service to settle after it starts.
const FIRST: u64 = 60;
/// The first full import of this Mac's logs (5,410 files) took 20 s on 12-08.
const TIMEOUT: Duration = Duration::from_secs(300);
/// models.dev's price list (about 6.9 MB, 12-09); cc-switch refreshes from it every six hours and
/// gives the download 60 s, since a slow proxy needs it (its #9262).
const PRICES_URL: &str = "https://models.dev/api.json";
const PRICES_EVERY: u64 = 6 * 3600;
/// A download or update that failed is tried again an hour later.
const PRICES_RETRY: u64 = 3600;
const PRICES_FILE: &str = "models-dev.json";

/// The clients a timeline line can be about; the usage crate's `authbaton` constants.
pub const CLAUDE_CODE: &str = "claude-code";
pub const CLAUDE_DESKTOP_CODE: &str = "claude-desktop-code";
pub const CODEX: &str = "codex";
pub const CODEX_DESKTOP: &str = "codex-desktop";
pub const ANTIGRAVITY: &str = "antigravity";

struct PaceSample {
    tool: &'static str,
    at: Instant,
    data: Value,
}

pub struct Runtime {
    root: Option<PathBuf>,
    binary: Option<PathBuf>,
    /// The account of each client's last line, so a restart does not repeat lines.
    last: HashMap<String, Option<String>>,
    noted_at: u64,
    job: Option<JoinHandle<Value>>,
    next: u64,
    result: Option<Value>,
    prices_next: u64,
    prices: Option<Value>,
    // Demand-driven and separate from the dashboard schedule and price updates.
    pace_job: Option<JoinHandle<PaceSample>>,
    pace_sample: Option<PaceSample>,
}

impl Runtime {
    /// Inert: tests, and a service without its usage binary.
    pub fn off() -> Self {
        Self {
            root: None,
            binary: None,
            last: HashMap::new(),
            noted_at: 0,
            job: None,
            next: u64::MAX,
            result: None,
            prices_next: u64::MAX,
            prices: None,
            pace_job: None,
            pace_sample: None,
        }
    }

    pub fn start(root: &Path, now: u64) -> Self {
        let binary = std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("usage-service"))
            .filter(|path| path.is_file());
        Self {
            root: Some(root.to_path_buf()),
            binary,
            last: last_lines(&root.join(TIMELINE)),
            next: now + FIRST,
            prices_next: now + FIRST,
            ..Self::off()
        }
    }

    pub fn needs_note(&self, now: u64) -> bool {
        self.root.is_some() && now != self.noted_at
    }

    /// Appends a line for each client whose account is not what its last line says. Once a
    /// second at most: the service ticks every 25 ms.
    pub fn note(&mut self, now: u64, current: &[(&str, Option<String>)]) {
        let Some(root) = &self.root else { return };
        if now == self.noted_at {
            return;
        }
        self.noted_at = now;
        let mut lines = String::new();
        for (tool, account) in current {
            if self.last.get(*tool) == Some(account) {
                continue;
            }
            self.last.insert(tool.to_string(), account.clone());
            lines.push_str(&json!({"at": now, "tool": tool, "account": account}).to_string());
            lines.push('\n');
        }
        if lines.is_empty() {
            return;
        }
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(root.join(TIMELINE))
            .and_then(|mut file| file.write_all(lines.as_bytes()));
    }

    /// Collects a finished import; true when one should start now.
    pub fn due(&mut self, now: u64) -> bool {
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            let mut result = self.job.take().and_then(|job| job.join().ok());
            if let Some(prices) = result.as_mut().map(|result| result["prices"].take()).filter(|prices| !prices.is_null()) {
                if prices["ok"] != json!(true) {
                    let at = prices["at"].as_u64().unwrap_or(now);
                    self.prices_next = self.prices_next.min(at + PRICES_RETRY);
                }
                self.prices = Some(prices);
            }
            self.result = result;
        }
        self.job.is_none() && self.binary.is_some() && now >= self.next
    }

    /// Starts an import. `codex` names each Codex account's identity so sessions from before the
    /// timeline can be told apart by who created them.
    pub fn sync(&mut self, now: u64, codex: Vec<Value>) {
        let (Some(root), Some(binary)) = (self.root.clone(), self.binary.clone()) else {
            return;
        };
        self.next = now + EVERY;
        // Prices first, so the requests this import adds are priced as they go in.
        let prices = now >= self.prices_next;
        if prices {
            self.prices_next = now + PRICES_EVERY;
        }
        let grok = if root.join("grok/usage.json").exists() || root.join("grok/state.json").exists() {
            std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".grok"))
        } else {
            None
        };
        let input = json!({"timeline": root.join(TIMELINE), "codex": codex, "grok": grok}).to_string();
        self.job = Some(std::thread::spawn(move || {
            let prices = if prices { update_prices(&binary, &root) } else { Value::Null };
            let started = crate::status::now();
            let answer = run_import(&binary, &root, &input, TIMEOUT);
            match answer {
                Some(answer) if answer["ok"] == json!(true) => json!({
                    "at": started,
                    "ok": true,
                    "imported": answer["result"]["sync"]["imported"],
                    "errors": answer["result"]["sync"]["errors"],
                    "prices": prices,
                }),
                Some(answer) => json!({"at": started, "ok": false, "error": answer["error"], "prices": prices}),
                None => json!({"at": started, "ok": false, "error": "用量导入没有完成", "prices": prices}),
            }
        }));
    }

    /// Never wait for the child on the account service loop. A page change cannot reuse
    /// the previous tool's sample, or a result left uncollected while the window was closed.
    pub fn pace(&mut self, tool: &'static str, codex: Vec<Value>) -> Value {
        if self.pace_job.as_ref().is_some_and(JoinHandle::is_finished) {
            self.pace_sample = self.pace_job.take().and_then(|job| job.join().ok());
        }
        if let Some(sample) = &self.pace_sample {
            if sample.tool == tool && sample.at.elapsed() < Duration::from_secs(5) {
                return json!({"pending":false, "sample":sample.data});
            }
        }
        let (Some(root), Some(binary)) = (&self.root, &self.binary) else {
            return json!({"pending":false, "sample":null});
        };
        if self.pace_job.is_none() {
            let (binary, root) = (binary.clone(), root.clone());
            let input = json!({"timeline":root.join(TIMELINE), "codex":codex, "pace":tool}).to_string();
            self.pace_job = Some(std::thread::spawn(move || {
                let data = run_import(&binary, &root, &input, Duration::from_secs(15))
                    .filter(|reply| reply["ok"] == true)
                    .map(|mut reply| reply["result"].take())
                    .unwrap_or(Value::Null);
                PaceSample { tool, at: Instant::now(), data }
            }));
        }
        json!({"pending":true})
    }

    /// The page opened, or a person asked: import at the next tick.
    pub fn sync_soon(&mut self) {
        if self.binary.is_some() {
            self.next = 0;
        }
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "available": self.binary.is_some(),
            "running": self.job.is_some(),
            "last": self.result,
            "prices": self.prices,
        })
    }
}

fn run_import(binary: &Path, root: &Path, input: &str, timeout: Duration) -> Option<Value> {
    let mut command = std::process::Command::new(binary);
    command.arg(root.join(DATABASE)).arg("sync");
    let (_, bytes) = crate::platform::pipe_status_of(command, input.as_bytes(), timeout, None).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Downloads models.dev's price list into the usage directory and has `usage-service` write it over
/// the price table. Runs on the import's thread.
fn update_prices(binary: &Path, root: &Path) -> Value {
    let started = crate::status::now();
    let file = root.join(PRICES_FILE);
    let path = file.to_string_lossy().into_owned();
    let downloaded = crate::network::curl(
        PRICES_URL,
        &[
            "-q",
            "--silent",
            "--fail",
            "--compressed",
            "--max-time",
            "60",
            "--max-filesize",
            "33554432",
            "--output",
            &path,
            PRICES_URL,
        ],
        b"",
        Duration::from_secs(65),
    );
    let outcome = match downloaded {
        // Proxy settings that cannot carry the request say so; any other failure is the download's.
        Err(error) if crate::network::not_sent(error) => Err(error.to_string()),
        Err(_) => Err("价格表没有下载完".to_string()),
        Ok(_) => {
            let mut command = std::process::Command::new(binary);
            command.arg(root.join(DATABASE)).arg("pricing-sync");
            let input = json!({"file": path}).to_string();
            crate::platform::pipe_status_of(command, input.as_bytes(), TIMEOUT, None)
                .ok()
                .and_then(|(_, bytes)| serde_json::from_slice::<Value>(&bytes).ok())
                .filter(|answer| answer["ok"] == json!(true))
                .map(|answer| answer["result"]["changed"].clone())
                .ok_or_else(|| "价格表没有更新".to_string())
        }
    };
    let _ = std::fs::remove_file(&file);
    match outcome {
        Ok(changed) => json!({"at": started, "ok": true, "changed": changed}),
        Err(error) => json!({"at": started, "ok": false, "error": error}),
    }
}

/// The last account each client's line names, from the timeline file.
fn last_lines(path: &Path) -> HashMap<String, Option<String>> {
    let mut last = HashMap::new();
    for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(tool) = value["tool"].as_str() {
            last.insert(
                tool.to_string(),
                value["account"].as_str().map(str::to_string),
            );
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory removed when the test ends.
    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "authmanager-usage-{}",
                crate::platform::random_id().unwrap()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn lines(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn writes_a_line_only_when_a_clients_account_changes() {
        let dir = Dir::new();
        let mut usage = Runtime::start(dir.path(), 100);
        let a = Some("a".to_string());
        let b = Some("b".to_string());
        usage.note(100, &[(CLAUDE_CODE, a.clone()), (CODEX, None)]);
        usage.note(100, &[(CLAUDE_CODE, b.clone()), (CODEX, None)]);
        usage.note(101, &[(CLAUDE_CODE, a.clone()), (CODEX, None)]);
        usage.note(102, &[(CLAUDE_CODE, b.clone()), (CODEX, None)]);
        let path = dir.path().join(TIMELINE);
        assert_eq!(
            lines(&path),
            vec![
                json!({"at": 100, "tool": CLAUDE_CODE, "account": "a"}),
                json!({"at": 100, "tool": CODEX, "account": null}),
                json!({"at": 102, "tool": CLAUDE_CODE, "account": "b"}),
            ]
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

        // A restart picks up where the file left off.
        let mut again = Runtime::start(dir.path(), 200);
        again.note(200, &[(CLAUDE_CODE, b), (CODEX, None), (ANTIGRAVITY, a)]);
        assert_eq!(lines(&path).len(), 4);
        assert_eq!(lines(&path)[3]["tool"], ANTIGRAVITY);
    }

    #[test]
    fn a_failed_price_update_is_tried_again_after_an_hour() {
        let dir = Dir::new();
        let mut usage = Runtime::start(dir.path(), 0);
        usage.prices_next = 100 + PRICES_EVERY;
        usage.job = Some(std::thread::spawn(|| json!({"at": 100, "ok": true, "prices": {"at": 100, "ok": false, "error": "x"}})));
        while !usage.job.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        usage.due(200);
        assert_eq!(usage.prices_next, 100 + PRICES_RETRY);
        assert_eq!(usage.snapshot()["prices"]["ok"], json!(false));
        assert!(usage.snapshot()["last"]["prices"].is_null());

        // A success keeps the six-hour schedule.
        usage.prices_next = 300 + PRICES_EVERY;
        usage.job = Some(std::thread::spawn(|| json!({"at": 300, "ok": true, "prices": {"at": 300, "ok": true, "changed": 3}})));
        while !usage.job.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        usage.due(400);
        assert_eq!(usage.prices_next, 300 + PRICES_EVERY);
        assert_eq!(usage.snapshot()["prices"]["changed"], json!(3));
    }

    #[test]
    fn relay_samples_are_isolated_by_tool_and_never_reschedule_full_imports() {
        let mut usage = Runtime::off();
        usage.pace_job = Some(std::thread::spawn(|| PaceSample {
            tool: "codex",
            at: Instant::now(),
            data: json!({"tokens": 31}),
        }));
        while !usage.pace_job.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        assert_eq!(usage.pace("claude", vec![])["sample"], Value::Null);
        assert_eq!(usage.pace("codex", vec![])["sample"]["tokens"], 31);
        usage.pace_sample.as_mut().unwrap().at -= Duration::from_secs(6);
        assert_eq!(usage.pace("codex", vec![])["sample"], Value::Null);
        assert_eq!(usage.next, u64::MAX);
        assert_eq!(usage.prices_next, u64::MAX);
    }

    #[test]
    fn without_its_binary_it_never_starts_an_import() {
        let dir = Dir::new();
        let mut usage = Runtime::start(dir.path(), 0);
        // Test binaries have no usage-service beside them.
        usage.sync_soon();
        assert!(!usage.due(10_000));
        assert_eq!(usage.snapshot()["available"], json!(false));
    }
}
