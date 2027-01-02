//! What Claude Code's session logs tell of the default login. The companion mod names the model of
//! each request, but it is installed by hand from the source tree: on a Mac with only the app
//! nothing said that a terminal session was on Fable, and the relay moved it to accounts whose
//! Fable week was spent (2027-01-02, two moves in one day, eight sessions stopped). Claude Code
//! itself writes every reply to `<config>/projects` with its model and client, and a request that
//! met a usage limit as well. Only the times of the last of each are kept.
use crate::claude_mod::{FABLE_LATELY, names_fable};
use serde::Deserialize;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, UNIX_EPOCH};

const EVERY: u64 = 15;
/// How long the strategy waits for the first look (70 ms for 1,290 logs, two hours back).
const PATIENCE: u64 = 5;
/// A look goes back this far past the one before it, for lines written as that one read.
const OVERLAP: u64 = 60;
/// The end of a log that is read. Of 1.18 million replies on one Mac, 4,612 had over 1 MiB of tool
/// results after them.
const TAIL: u64 = 8 << 20;

/// When a session on the default login last had a reply from Fable, and last met a usage limit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub fable_at: Option<u64>,
    pub limited_at: Option<u64>,
}

pub struct Runtime {
    projects: Option<PathBuf>,
    job: Option<JoinHandle<Seen>>,
    /// Zero until the first look after the service started or the relay was turned on.
    next: u64,
    since: u64,
    /// The look under way is that first one, and the strategy waits for it until then.
    first_until: u64,
}
impl Runtime {
    /// Inert: tests build the accounts without this Mac's logs.
    pub fn off() -> Self {
        Self {
            projects: None,
            job: None,
            next: 0,
            since: 0,
            first_until: 0,
        }
    }
    pub fn start(projects: PathBuf) -> Self {
        Self {
            projects: Some(projects),
            ..Self::off()
        }
    }
    /// What the last look found, once it is done. While `wanted` the next one starts on time, on
    /// its own thread; the first goes back as far as Fable use counts.
    pub fn tick(&mut self, time: u64, wanted: bool) -> Option<Seen> {
        let seen = self
            .job
            .take_if(|job| job.is_finished())
            .and_then(|job| job.join().ok());
        if !wanted {
            self.next = 0;
        } else if self.job.is_none()
            && time >= self.next
            && let Some(projects) = self.projects.clone()
        {
            let since = self.since.max(time.saturating_sub(FABLE_LATELY));
            self.first_until = if self.next == 0 { time + PATIENCE } else { 0 };
            self.next = time + EVERY;
            self.since = time.saturating_sub(OVERLAP);
            self.job = Some(std::thread::spawn(move || look(&projects, since, time)));
        }
        seen
    }
    /// The first look is under way. Turning the relay on asks for a switch at once, and that has
    /// to know what the sessions used meanwhile.
    pub fn catching_up(&self, time: u64) -> bool {
        self.job.is_some() && time < self.first_until
    }
    #[cfg(test)]
    pub fn wait(&self) {
        while self.job.as_ref().is_some_and(|job| !job.is_finished()) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    timestamp: String,
    /// The client: `cli`, `sdk-cli` (`claude -p`), `claude-desktop`, `sdk-py`…
    entrypoint: Option<String>,
    api_error: Option<String>,
    message: Message,
}
#[derive(Deserialize)]
struct Message {
    model: Option<String>,
}

fn look(projects: &Path, since: u64, until: u64) -> Seen {
    let mut seen = Seen::default();
    for path in logs(projects) {
        let Some(tail) = tail(&path, since) else {
            continue;
        };
        for bytes in tail.rsplit(|b| *b == b'\n') {
            let Ok(line) = serde_json::from_slice::<Line>(bytes) else {
                continue;
            };
            let Some(at) = seconds(&line.timestamp).filter(|_| line.kind == "assistant") else {
                continue;
            };
            if at < since {
                break;
            }
            // The clients the companion mod speaks for. The desktop's Code tab has its own login;
            // what it sends on a lent one, its relay sees.
            if at > until || !matches!(line.entrypoint.as_deref(), Some("cli" | "sdk-cli")) {
                continue;
            }
            let limited = line.api_error.as_deref() == Some("usage_limit_reached");
            if limited {
                seen.limited_at = seen.limited_at.max(Some(at));
            }
            // A limit's line names no model, only which limit it was.
            if line.message.model.is_some_and(|m| names_fable(&m)) || limited && fable_limit(bytes) {
                seen.fable_at = seen.fable_at.max(Some(at));
            }
        }
    }
    seen
}

/// `You've hit your Fable limit · resets …`
fn fable_limit(line: &[u8]) -> bool {
    serde_json::from_slice::<Value>(line).is_ok_and(|line| {
        line["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| block["text"].as_str())
            .any(|text| text.contains("Fable limit"))
    })
}

fn seconds(timestamp: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .and_then(|at| at.timestamp().try_into().ok())
}

/// The end of a log written to since then.
fn tail(path: &Path, since: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if meta.modified().ok()? < UNIX_EPOCH + Duration::from_secs(since) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(meta.len().saturating_sub(TAIL)))
        .ok()?;
    let mut bytes = vec![];
    file.take(TAIL).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Every session's log, and those of its subagents and workflows:
/// `<project>/<session>.jsonl`, `<project>/<session>/subagents/[workflows/<run>/]<agent>.jsonl`.
fn logs(projects: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for project in children(projects) {
        for entry in children(&project) {
            if entry.extension().is_some_and(|e| e == "jsonl") {
                found.push(entry);
                continue;
            }
            let agents = entry.join("subagents");
            for agent in children(&agents)
                .into_iter()
                .chain(children(&agents.join("workflows")).iter().flat_map(|run| children(run)))
            {
                if agent.extension().is_some_and(|e| e == "jsonl") {
                    found.push(agent);
                }
            }
        }
    }
    found
}
fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A reply as Claude Code 2.1.358 logs it.
    pub fn reply(at: u64, entrypoint: &str, model: &str) -> String {
        line(at, entrypoint, model, "OK", Value::Null)
    }
    /// A request turned away at a usage limit, likewise.
    pub fn limit(at: u64, entrypoint: &str, text: &str) -> String {
        line(at, entrypoint, "<synthetic>", text, "usage_limit_reached".into())
    }
    fn line(at: u64, entrypoint: &str, model: &str, text: &str, error: Value) -> String {
        let at = chrono::DateTime::from_timestamp(at as i64, 816_000_000).unwrap();
        let mut line = serde_json::json!({"type": "assistant", "timestamp": at.to_rfc3339(), "entrypoint": entrypoint,
            "message": {"model": model, "role": "assistant", "content": [{"type": "text", "text": text}]}});
        if !error.is_null() {
            line["apiError"] = error;
            line["error"] = "rate_limit".into();
            line["apiErrorStatus"] = 429.into();
            line["isApiErrorMessage"] = true.into();
        }
        format!("{line}\n")
    }
    pub fn write(projects: &Path, log: &str, lines: &[String]) {
        let path = projects.join(log);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.concat()).unwrap();
    }
    fn found(lines: &[(&str, Vec<String>)], since: u64) -> Seen {
        let dir = std::env::temp_dir().join(format!(
            "authmanager-logs-{}",
            crate::platform::random_id().unwrap()
        ));
        for (log, lines) in lines {
            write(&dir, log, lines);
        }
        let seen = look(&dir, since, crate::status::now());
        fs::remove_dir_all(&dir).unwrap();
        seen
    }

    #[test]
    fn the_last_fable_reply_of_a_session_on_the_default_login_is_found() {
        let now = crate::status::now();
        let fable = |at, entry| reply(at, entry, "claude-fable-5-2");
        let at = |log: &str, lines| found(&[(log, lines)], now - 600).fable_at;
        assert_eq!(at("p/s.jsonl", vec![fable(now - 9, "cli"), fable(now - 5, "sdk-cli")]), Some(now - 5));
        // Another model since does not hide it, nor do lines of other kinds or one half written.
        let other = reply(now - 1, "cli", "claude-opus-5-6");
        let user = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"fable\"}}\n".to_string();
        let half = fable(now, "cli")[..90].to_string();
        assert_eq!(at("p/s.jsonl", vec![fable(now - 5, "cli"), user, other.clone(), half]), Some(now - 5));
        // Subagents and workflow agents have logs of their own.
        assert_eq!(at("p/s/subagents/a.jsonl", vec![fable(now - 5, "cli")]), Some(now - 5));
        assert_eq!(at("p/s/subagents/workflows/wf/a.jsonl", vec![fable(now - 5, "cli")]), Some(now - 5));
        // The desktop's Code tab is on its own login; an SDK program may be on any.
        assert_eq!(at("p/s.jsonl", vec![fable(now - 5, "claude-desktop"), fable(now - 4, "sdk-py")]), None);
        let unnamed = fable(now - 5, "cli").replace("entrypoint", "other");
        assert_eq!(at("p/s.jsonl", vec![unnamed]), None);
        // A time still to come does not hide the one before it.
        assert_eq!(at("p/s.jsonl", vec![fable(now - 5, "cli"), fable(now + 900, "cli")]), Some(now - 5));
        // Megabytes of tool results after the reply.
        let result = format!("{{\"type\":\"user\",\"message\":{{\"content\":\"{}\"}}}}\n", "x".repeat(3 << 20));
        assert_eq!(at("p/s.jsonl", vec![fable(now - 5, "cli"), result]), Some(now - 5));
        assert_eq!(at("p/s.jsonl", vec![other]), None);
        assert_eq!(at("p/s.jsonl", vec![fable(now - 900, "cli")]), None);
        assert_eq!(look(Path::new("/nonexistent/projects"), 0, now), Seen::default());
    }

    #[test]
    fn a_usage_limit_is_found_and_fables_own_counts_as_fable_use() {
        let now = crate::status::now();
        let at = |text| found(&[("p/s.jsonl", vec![limit(now - 5, "sdk-cli", text)])], now - 600);
        let five = at("You've hit your 5-hour limit · resets 7am (Asia/Shanghai)");
        assert_eq!(five, Seen { fable_at: None, limited_at: Some(now - 5) });
        let fable = at("You've hit your Fable limit · resets 11pm (Asia/Shanghai). Switch to another model to continue.");
        assert_eq!(fable, Seen { fable_at: Some(now - 5), limited_at: Some(now - 5) });
    }

    /// `LOGS=~/.claude/projects cargo test -- --ignored --nocapture this_macs_logs`: what a look costs.
    #[test]
    #[ignore]
    fn this_macs_logs_take_little_time() {
        let projects = PathBuf::from(std::env::var_os("LOGS").unwrap());
        let now = crate::status::now();
        for span in [FABLE_LATELY, OVERLAP + EVERY, OVERLAP + EVERY] {
            let began = std::time::Instant::now();
            let seen = look(&projects, now - span, now);
            println!("{} logs, back {span} s: {:?}, {seen:?}", logs(&projects).len(), began.elapsed());
        }
    }
}
