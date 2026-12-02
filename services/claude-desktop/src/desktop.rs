// 派生自 cc-same crates/core/src/desktop.rs（v0.1.12, MIT, Songkeys）
//! Is Claude Desktop running, and which account has it loaded?
//!
//! Desktop writes only the loaded account's index and reads it only when that account
//! loads, so this decides what we may touch. Signals, most exact first:
//! * `main.log`: `[LocalSessionManager] Initialization succeeded — accountId=…, orgId=…`
//! * `config.json`: `lastKnownAccountUuid`
//!
//! When Desktop runs but neither signal is readable, every index counts as loaded.
//!
//! What we tell people is open is narrower: the account Desktop signed in to last, with the
//! organization from the log only when the newest line is about that account.
//!
//! AuthManager: the same log also tells when Desktop's Code tab cannot start a session until Claude is
//! signed in to again ([`RELOGIN`]).
//!
//! AuthManager: macOS only; Claude is started with an empty environment (`env_clear`), so
//! nothing of the service's environment reaches it; [`Watch`] also hears the steps of a switch
//! after Claude has quit ([`Step`]). A quit waits only for Claude's own processes (not what
//! another app starts from its bundle), and opens Claude again when Claude itself quit but the
//! quit did not go through.

use crate::ctx::{Ctx, LogScan};
use crate::fsx;
use crate::model::{AppState, is_uuid};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const INIT_MARKER: &str = "[LocalSessionManager] Initialization succeeded";
/// How much of a log to read the first time: all of it, as Desktop starts a new `main.log` at
/// about 10 MB. A shorter tail can miss the line of the account in use after a few days, and
/// fall back to an older file's line about another account.
const TAIL_BYTES: u64 = 12 * 1024 * 1024;
/// AuthManager: Desktop asks for a Code token with its own claude.ai sign-in, and the server refuses while that
/// sign-in is too old (`session_stale_relogin`), until the person signs in to Claude again; Chat keeps working.
/// Every line naming that code says so (`Cannot start session …`, `/authorize not sent …`, `short-circuiting …`,
/// `restored the stored …` after a restart), except two about Claude's stored refusals: [`RELOGIN_DROPPED`] (signed
/// in again, or another account) says it is over, and [`RELOGIN_CLEARING`] does not count, as `restored` or
/// `dropped` always follows it. A new run of Claude ([`APP_START`]) counts as over too: when the sign-in is
/// still too old Claude writes `restored` within seconds. Risk: the wording of the two lines may change with
/// Claude's version (7.37 on a colleague's Mac, 6.28 here); the error code and the restart still decide then.
const RELOGIN: &[u8] = b"session_stale_relogin";
const RELOGIN_DROPPED: &[u8] = b"dropped the stored session_stale_relogin";
const RELOGIN_CLEARING: &[u8] = b"clearing latched session_stale_relogin";
const APP_START: &[u8] = b"Starting app {";

pub fn detect(ctx: &Ctx) -> AppState {
    let running = is_running(ctx);
    let mut accounts = BTreeSet::new();
    let mut pairs = BTreeSet::new();
    let mut sources = Vec::new();
    // What Desktop shows, for telling people: an account, and its organization when known.
    let mut open: Option<(String, Option<String>)> = None;
    if let Some(active) = &ctx.fake.active {
        for item in active {
            let (acct, org) = match item.split_once('/') {
                Some((a, o)) => (a.to_string(), Some(o.to_string())),
                None => (item.clone(), None),
            };
            if let Some(org) = &org {
                pairs.insert((acct.clone(), org.clone()));
            }
            accounts.insert(acct.clone());
            open.get_or_insert((acct, org));
        }
        sources.push("override");
    }
    let mut init_marker = None;
    if ctx.fake.active.is_none() {
        if let Some(acct) = last_known_account(ctx) {
            accounts.insert(acct.clone());
            open = Some((acct, None));
            sources.push("config.json");
        }
    }
    if let Some(init) = last_init(ctx) {
        init_marker = Some(init.marker);
        if ctx.fake.active.is_none() {
            // The newest line can predate the last sign-in (it may sit in an older log file), so
            // it only names the organization of the account signed in to.
            match &mut open {
                Some((acct, org)) if *acct == init.acct => *org = Some(init.org.clone()),
                Some(_) => {}
                None => open = Some((init.acct.clone(), Some(init.org.clone()))),
            }
            accounts.insert(init.acct.clone());
            pairs.insert((init.acct, init.org));
            sources.push("Desktop log");
        }
    }
    // Only while Claude runs: once it has quit there is nothing to sign in to.
    let code_relogin = running && relogin_logged(ctx);
    let (open_account, open_org) = match open.filter(|_| running) {
        Some((acct, org)) => (Some(acct), org),
        None => (None, None),
    };
    // Keep a just-left account read-only for a moment: Desktop flushes it after switching.
    let grace = Duration::from_secs_f64(ctx.config().switch_grace_seconds.max(0.0));
    let mut recent = ctx.caches.recent_accounts.lock().unwrap();
    if running {
        for a in &accounts {
            recent.insert(a.clone(), Instant::now());
        }
    }
    recent.retain(|_, t| t.elapsed() <= grace);
    accounts.extend(recent.keys().cloned());
    AppState {
        running,
        uncertain: accounts.is_empty(),
        accounts,
        pairs,
        source: if sources.is_empty() { "unknown".into() } else { sources.join(" + ") },
        init_marker,
        open_account,
        open_org,
        code_relogin,
    }
}

pub fn is_running(ctx: &Ctx) -> bool {
    if let Some(r) = ctx.fake.running {
        return r;
    }
    // If the process table cannot be read, assume Desktop runs: the safe side.
    process::desktop_running().unwrap_or(true)
}

/// Why Claude could not be made ready for a change to its sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotReady {
    /// Claude did not quit: it may be asking something, or a task keeps it open.
    StillOpen,
    /// Claude's updater is replacing the app.
    Updating,
    /// Whoever asked stopped waiting for Claude to quit.
    Stopped,
    /// AuthManager: Claude quit, but some of its own processes kept running; it was opened again.
    HelpersLeft,
}

impl std::fmt::Display for NotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NotReady::StillOpen => "Claude did not quit, so nothing was changed",
            NotReady::Updating => "Claude is updating; try again in a minute",
            NotReady::Stopped => "stopped waiting for Claude to quit, so nothing was changed",
            NotReady::HelpersLeft => {
                "Claude quit, but some of its processes kept running, so nothing was changed; Claude was opened again"
            }
        })
    }
}

impl std::error::Error for NotReady {}

/// How a request to quit is going, as Claude's log tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quitting {
    /// Asked; Claude is closing, or has said nothing yet.
    Asked,
    /// Claude is asking whether to stop its work in progress ("Claude is still working").
    Confirming,
    /// The answer was "Wait for Claude": it quits by itself once that work is done.
    AfterWork,
}

/// AuthManager: what a switch does once Claude has quit, for its progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Claude's updater is replacing the app; the switch waits for it.
    WaitingForUpdate,
    /// Claude's sign-in is being set aside and the target's put in its place.
    MovingSignIn,
    /// Claude is being started again.
    Launching,
}

/// How whoever asked Claude to quit follows along, and stops waiting.
#[derive(Default)]
pub struct Watch<'a> {
    pub progress: Option<&'a dyn Fn(Quitting)>,
    pub stop: Option<&'a AtomicBool>,
    /// AuthManager: the steps after Claude has quit.
    pub step: Option<&'a dyn Fn(Step)>,
}

impl Watch<'_> {
    fn tell(&self, quitting: Quitting) {
        if let Some(progress) = self.progress {
            progress(quitting);
        }
    }

    pub(crate) fn step(&self, step: Step) {
        if let Some(tell) = self.step {
            tell(step);
        }
    }

    fn stopped(&self) -> bool {
        self.stop.is_some_and(|s| s.load(Ordering::Relaxed))
    }
}

/// How long Claude may keep a "Claude is still working" question open: someone who chose Cancel
/// there may never stop waiting here.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Ask Claude to quit, the way the Dock's Quit does, and wait for it and its helpers to be gone:
/// up to `timeout` while it says nothing, up to ten minutes while it asks whether to stop its
/// work in progress, and for as long as that work takes when the answer was to wait. `watch`
/// hears how it goes, and can stop waiting.
pub fn quit(ctx: &Ctx, timeout: Duration, watch: &Watch) -> anyhow::Result<()> {
    if ctx.fake.running.is_some() {
        return Ok(());
    }
    let mut log = QuitLog::start(&ctx.paths.desktop_logs.join("main.log"));
    process::ask_to_quit();
    let waited = wait_for_quit(process::any_running, &mut log, (timeout, CONFIRM_TIMEOUT), watch);
    left_as_found(waited, || process::desktop_running() == Some(false) && !process::updating(), || launch(ctx))
}

/// AuthManager: a quit that did not go through changes nothing, so when Claude itself is `gone`
/// all the same (one of its own processes hung, or whoever asked stopped waiting), `reopen` it.
fn left_as_found(
    waited: anyhow::Result<()>,
    gone: impl FnOnce() -> bool,
    reopen: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let Err(e) = waited else { return Ok(()) };
    if !gone() {
        return Err(e);
    }
    reopen().context("opening Claude again")?;
    Err(match e.downcast_ref::<NotReady>() {
        Some(NotReady::StillOpen) => NotReady::HelpersLeft.into(),
        _ => e,
    })
}

/// Wait while `running`, following the quit in `log`: `limits` is how long Claude may say nothing,
/// then how long it may keep its question open.
fn wait_for_quit(
    running: impl Fn() -> bool,
    log: &mut QuitLog,
    limits: (Duration, Duration),
    watch: &Watch,
) -> anyhow::Result<()> {
    let mut quitting = Quitting::Asked;
    watch.tell(quitting);
    let mut deadline = Some(Instant::now() + limits.0);
    while running() {
        if let Some(news) = log.read().filter(|n| *n != quitting) {
            quitting = news;
            deadline = match quitting {
                Quitting::Asked => deadline,
                Quitting::Confirming => Some(Instant::now() + limits.1),
                Quitting::AfterWork => None,
            };
            watch.tell(quitting);
        }
        if watch.stopped() {
            return Err(NotReady::Stopped.into());
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(NotReady::StillOpen.into());
        }
        // Waiting for Claude's work can take hours: look less often then.
        let pause = if quitting == Quitting::AfterWork { 1000 } else { 250 };
        std::thread::sleep(Duration::from_millis(pause));
    }
    Ok(())
}

/// What Claude writes to `main.log` while it quits, read as it comes.
struct QuitLog {
    path: PathBuf,
    offset: u64,
}

impl QuitLog {
    fn start(path: &Path) -> QuitLog {
        let offset = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        QuitLog { path: path.to_path_buf(), offset }
    }

    /// The latest word on the quit in what was written since the last look.
    fn read(&mut self) -> Option<Quitting> {
        let len = fs::metadata(&self.path).ok()?.len();
        if len < self.offset {
            self.offset = 0; // a new log file
        }
        if len == self.offset {
            return None;
        }
        let mut f = fs::File::open(&self.path).ok()?;
        f.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut text = Vec::new();
        f.take(len - self.offset).read_to_end(&mut text).ok()?;
        // Only whole lines; a line still being written is read next time.
        let end = text.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        self.offset += end as u64;
        quit_news(&text[..end])
    }
}

/// The latest word on a quit in some of Claude's log: its quit guard vetoing the quit to ask,
/// then deferring it when the answer is to wait.
fn quit_news(text: &[u8]) -> Option<Quitting> {
    let has = |line: &[u8], needle: &[u8]| line.windows(needle.len()).any(|w| w == needle);
    text.split(|b| *b == b'\n').fold(None, |news, line| {
        if has(line, b"vetoed by before-quit interceptor") {
            Some(Quitting::Confirming)
        } else if has(line, b"[updater-guard] restart deferred") {
            Some(Quitting::AfterWork)
        } else {
            news
        }
    })
}

/// Wait up to `timeout` while Claude's updater replaces the app: starting Claude, or changing
/// its data, in the middle of that leaves it broken. `watch` hears when there is something to wait
/// for.
pub fn wait_for_update(ctx: &Ctx, timeout: Duration, watch: &Watch) -> anyhow::Result<()> {
    if ctx.fake.running.is_some() {
        return Ok(());
    }
    let deadline = Instant::now() + timeout;
    let mut told = false;
    while process::updating() {
        if !told {
            watch.step(Step::WaitingForUpdate);
            told = true;
        }
        if Instant::now() >= deadline {
            return Err(NotReady::Updating.into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}

/// Start Claude.
pub fn launch(ctx: &Ctx) -> anyhow::Result<()> {
    if ctx.fake.running.is_some() {
        return Ok(());
    }
    process::launch()
}

pub fn last_known_account(ctx: &Ctx) -> Option<String> {
    let Ok(Value::Object(cfg)) = fsx::read_json(&ctx.paths.desktop_config(), 16 * 1024 * 1024) else {
        return None;
    };
    cfg.get("lastKnownAccountUuid").and_then(Value::as_str).filter(|s| is_uuid(s)).map(str::to_string)
}

/// The newest "Initialization succeeded" line in Desktop's log.
pub struct InitLine {
    pub acct: String,
    pub org: String,
    /// `<log file name>@<byte offset>`: changes whenever Desktop loads a session list again.
    pub marker: String,
    /// When Desktop wrote it (Unix seconds), when its timestamp can be read.
    pub at: Option<f64>,
}

/// Desktop's four newest `main*.log` files, newest first.
fn log_files(ctx: &Ctx) -> Vec<PathBuf> {
    let Ok(dir) = fs::read_dir(&ctx.paths.desktop_logs) else {
        return Vec::new();
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = dir
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("main") && n.ends_with(".log")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.into_iter().take(4).map(|(_, path)| path).collect()
}

pub fn last_init(ctx: &Ctx) -> Option<InitLine> {
    let mut scans = ctx.caches.log_scan.lock().unwrap();
    for path in log_files(ctx) {
        let scan = scans.entry(path.clone()).or_default();
        if let Some((acct, org)) = scan_log(&path, scan) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return Some(InitLine { acct, org, marker: format!("{name}@{}", scan.found_at), at: scan.found_time });
        }
    }
    None
}

/// AuthManager: what the newest decisive line ([`RELOGIN`]) says, from the newest log file that has one.
fn relogin_logged(ctx: &Ctx) -> bool {
    let mut scans = ctx.caches.log_scan.lock().unwrap();
    for path in log_files(ctx) {
        let scan = scans.entry(path.clone()).or_default();
        scan_log(&path, scan);
        if let Some(relogin) = scan.relogin {
            return relogin;
        }
    }
    false
}

/// Account and org from the newest "Initialization succeeded" line in Desktop's log.
pub fn last_init_pair(ctx: &Ctx) -> Option<(String, String)> {
    last_init(ctx).map(|i| (i.acct, i.org))
}

fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i] == needle[0] && &hay[i..i + needle.len()] == needle {
            out.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    out
}

/// Re-read only what was appended since the last call (with some overlap).
fn scan_log(path: &Path, scan: &mut LogScan) -> Option<(String, String)> {
    let meta = fs::metadata(path).ok()?;
    let len = meta.len();
    if len < scan.offset || meta.ino() != scan.ino {
        *scan = LogScan { ino: meta.ino(), ..LogScan::default() }; // rotated or truncated
    }
    if scan.offset == 0 {
        scan.offset = len.saturating_sub(TAIL_BYTES);
    }
    let start = scan.offset.saturating_sub(512);
    let mut f = fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.take(len - start).read_to_end(&mut buf).ok()?;
    let needle = INIT_MARKER.as_bytes();
    for idx in find_all(&buf, needle) {
        let from = idx + needle.len();
        let tail = String::from_utf8_lossy(&buf[from..buf.len().min(from + 200)]);
        if let (Some(acct), Some(org)) = (value_after(&tail, "accountId="), value_after(&tail, "orgId=")) {
            scan.found = Some((acct, org));
            scan.found_at = start + idx as u64;
            let line = buf[..idx].iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
            scan.found_time = line_time(&buf[line..idx]);
        }
    }
    if let Some(relogin) = relogin_news(&buf, start == 0) {
        scan.relogin = Some(relogin);
    }
    scan.offset = start + buf.len() as u64;
    scan.found.clone()
}

/// AuthManager: what the newest decisive line ([`RELOGIN`]) in `buf` says: `true` sign in to Claude again. A line
/// that starts before `buf` is left out unless `buf` starts the file: it was read whole before, and here its
/// start may be cut off (`…the stored session_stale_relogin…` is not the line `dropped` begins).
fn relogin_news(buf: &[u8], from_start: bool) -> Option<bool> {
    let mut hits = find_all(buf, RELOGIN);
    hits.extend(find_all(buf, APP_START));
    hits.sort_unstable();
    hits.into_iter().rev().find_map(|idx| {
        let begin = match buf[..idx].iter().rposition(|b| *b == b'\n') {
            Some(n) => n + 1,
            None if from_start => 0,
            None => return None,
        };
        let end = buf[idx..].iter().position(|b| *b == b'\n').map_or(buf.len(), |n| idx + n);
        let line = &buf[begin..end];
        if has(line, APP_START) || has(line, RELOGIN_DROPPED) {
            Some(false)
        } else if has(line, RELOGIN_CLEARING) {
            None
        } else {
            Some(true)
        }
    })
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The local time a log line starts with, as electron-log writes it (`2026-09-30 11:57:01 …`,
/// or `[2026-09-30 11:57:01.123] …`), in Unix seconds.
fn line_time(line: &[u8]) -> Option<f64> {
    let text = String::from_utf8_lossy(line.get(..24.min(line.len()))?);
    let text = text.trim_start_matches('[');
    crate::localtime::parse_local(text.get(..19)?)
}

fn value_after(text: &str, key: &str) -> Option<String> {
    let at = text.find(key)? + key.len();
    let v = text.get(at..at + 36)?;
    is_uuid(v).then(|| v.to_string())
}

/// AuthManager: where Claude Desktop is installed, if it is (cc-same looked in `/Applications`
/// only).
pub fn app_bundle() -> Option<PathBuf> {
    let places = [PathBuf::from("/Applications/Claude.app"), crate::paths::home().join("Applications/Claude.app")];
    places.into_iter().find(|p| p.is_dir())
}

/// Desktop's version, where it can be read cheaply.
pub fn desktop_version() -> Option<String> {
    let plist = fs::read_to_string(app_bundle()?.join("Contents/Info.plist")).ok()?;
    let at = plist.find("<key>CFBundleShortVersionString</key>")?;
    let rest = &plist[at..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    Some(rest[start..start + end].trim().to_string())
}

mod process {
    //! A tiny process-table reader, just enough to spot Claude Desktop.

    /// Claude Desktop's main executable.
    const MAIN: &[u8] = b"Claude.app/Contents/MacOS/Claude";
    /// Where everything Claude Desktop runs lives: the app and its helpers.
    const BUNDLE: &[u8] = b"Claude.app/Contents/";
    /// Squirrel's installer, which replaces the app during an update.
    const UPDATER: &[u8] = b"Claude.app/Contents/Frameworks/Squirrel.framework/Resources/ShipIt";

    /// Process ids whose executable path `matches`; `None` when the table cannot be read.
    fn pids(matches: impl Fn(i32, &[u8]) -> bool) -> Option<Vec<i32>> {
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return None;
        }
        let mut pids = vec![0i32; count as usize + 256];
        let size = (pids.len() * std::mem::size_of::<i32>()) as i32;
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
        if count <= 0 {
            return None;
        }
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let mut found = Vec::new();
        for &pid in pids.iter().take(count as usize) {
            if pid <= 0 {
                continue;
            }
            let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            if n > 0 && matches(pid, &path[..n as usize]) {
                found.push(pid);
            }
        }
        Some(found)
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// AuthManager: the executable of `pid`.
    fn path_of(pid: i32) -> Option<Vec<u8>> {
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        (n > 0).then(|| {
            path.truncate(n as usize);
            path
        })
    }

    /// AuthManager: the parent of `pid`.
    fn parent_of(pid: i32) -> Option<i32> {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let n = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size)
        };
        (n == size).then_some(info.pbi_ppid as i32)
    }

    /// AuthManager: whether `pid`, running `path`, is Claude Desktop's own: its main program, or
    /// what runs from its bundle (but its updater) unless another app started it. Chrome runs
    /// `Contents/Helpers/chrome-native-host` for Claude's browser extension for as long as Chrome
    /// is open. Claude's helpers have Claude as parent, or launchd once Claude has gone (its crash
    /// reporter always); a parent that cannot be read counts as Claude's: the safe side.
    fn claudes(pid: i32, path: &[u8]) -> bool {
        if path.ends_with(MAIN) {
            return true;
        }
        if !contains(path, BUNDLE) || path.ends_with(UPDATER) {
            return false;
        }
        match parent_of(pid) {
            Some(parent) if parent > 1 => path_of(parent).is_none_or(|p| contains(&p, BUNDLE)),
            _ => true,
        }
    }

    pub fn desktop_running() -> Option<bool> {
        pids(|_, p| p.ends_with(MAIN)).map(|found| !found.is_empty())
    }

    /// Claude or any of its helpers, but not its updater, nor what another app started.
    pub fn any_running() -> bool {
        pids(claudes).is_none_or(|found| !found.is_empty())
    }

    pub fn updating() -> bool {
        pids(|_, p| p.ends_with(UPDATER)).is_some_and(|found| !found.is_empty())
    }

    /// SIGTERM: Electron quits the way it does from the Dock or the menu, without the
    /// "control Claude" permission prompt an Apple Event would bring.
    pub fn ask_to_quit() {
        for pid in pids(|_, p| p.ends_with(MAIN)).unwrap_or_default() {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }

    /// AuthManager: with an empty environment. `open` hands the caller's environment to the app
    /// it starts, and AuthManager's service must not pass its own on to Claude.
    pub fn launch() -> anyhow::Result<()> {
        use anyhow::Context as _;
        let status = std::process::Command::new("/usr/bin/open")
            .args(["-b", "com.anthropic.claudefordesktop"])
            .env_clear()
            .stdin(std::process::Stdio::null())
            .status()
            .context("starting Claude")?;
        anyhow::ensure!(status.success(), "could not start Claude ({status})");
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::path::Path;
        use std::process::Command;
        use std::time::{Duration, Instant};

        /// Kills what a test started, however it ends.
        #[derive(Default)]
        struct Started {
            children: Vec<std::process::Child>,
            others: Vec<i32>,
        }

        impl Drop for Started {
            fn drop(&mut self) {
                for &pid in &self.others {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                for child in &mut self.children {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }

        /// The one process running `exe`, once it has started.
        fn running(exe: &Path) -> i32 {
            let exe = std::fs::canonicalize(exe).unwrap();
            let exe = exe.as_os_str().as_encoded_bytes();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let [pid] = pids(|_, p| p == exe).unwrap()[..] {
                    return pid;
                }
                assert!(Instant::now() < deadline, "{} did not start", String::from_utf8_lossy(exe));
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// How a copy of this test binary runs as one of Claude's processes ([`stand_in`]).
        const STAND_IN: [&str; 5] =
            ["--exact", "desktop::process::tests::stand_in", "--ignored", "--test-threads=1", "-q"];

        /// A stand-in for one of Claude's processes, in a copy of this test binary started with
        /// `STAND_IN` set (Apple's own programs are killed when copied elsewhere): starts the copy
        /// `STAND_IN_CHILD` names, if any, then waits a minute.
        #[test]
        #[ignore]
        fn stand_in() {
            if std::env::var_os("STAND_IN").is_none() {
                return;
            }
            let child = std::env::var_os("STAND_IN_CHILD")
                .map(|child| Command::new(child).args(STAND_IN).env_remove("STAND_IN_CHILD").spawn().unwrap());
            std::thread::sleep(Duration::from_secs(60));
            if let Some(mut child) = child {
                let _ = child.wait();
            }
        }

        /// Real processes from a stand-in Claude.app.
        #[test]
        fn a_quit_waits_for_claudes_own_processes_only() {
            let dir = crate::testing::tempdir().unwrap();
            let contents = dir.path().join("Claude.app/Contents");
            let place = |at: &str| {
                let exe = contents.join(at);
                std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
                std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
                exe
            };
            let main = place("MacOS/Claude");
            let helper = place("Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper");
            let left = place("Frameworks/Claude Helper (GPU).app/Contents/MacOS/Claude Helper (GPU)");
            let host = place("Helpers/chrome-native-host");
            let mut started = Started::default();
            let stand_in = |exe: &Path| {
                let mut command = Command::new(exe);
                command.args(STAND_IN).env("STAND_IN", "1").stdout(std::process::Stdio::null());
                command
            };

            // Claude, started here, and a helper it starts.
            let claude = stand_in(&main).env("STAND_IN_CHILD", &helper).spawn().unwrap();
            let claude_pid = claude.id() as i32;
            started.children.push(claude);
            let helper = running(&helper);
            started.others.push(helper);
            // A helper whose parent has gone: launchd's now.
            let status = Command::new("/bin/sh")
                .args(["-c", "\"$@\" >/dev/null &", "sh"])
                .arg(&left)
                .args(STAND_IN)
                .env("STAND_IN", "1")
                .status()
                .unwrap();
            assert!(status.success());
            let left = running(&left);
            started.others.push(left);
            // Another app (this test, as Chrome does) starts the host of Claude's browser extension.
            let host = stand_in(&host).spawn().unwrap();
            let host_pid = host.id() as i32;
            started.children.push(host);

            let claudes_own = |pid: i32| claudes(pid, &path_of(pid).unwrap());
            assert!(claudes_own(claude_pid), "Claude's main program, whoever started it");
            assert_eq!(parent_of(helper), Some(claude_pid));
            assert!(claudes_own(helper), "a helper Claude started");
            assert_eq!(parent_of(left), Some(1));
            assert!(claudes_own(left), "a helper left behind");
            assert!(!claudes_own(host_pid), "what another app started from Claude's bundle");
        }

        /// What a quit would wait for on this Mac right now:
        /// `cargo test -p claude-desktop live_claude_processes -- --ignored --nocapture`.
        #[test]
        #[ignore]
        fn live_claude_processes() {
            for pid in pids(|_, p| contains(p, BUNDLE)).unwrap() {
                let path = path_of(pid).unwrap_or_default();
                let waits = claudes(pid, &path);
                println!("{pid} parent {:?} waited for {waits}: {}", parent_of(pid), String::from_utf8_lossy(&path));
            }
            println!("main program running: {:?}; a quit waits: {}", desktop_running(), any_running());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_asking_and_waiting_shows_in_its_log() {
        let asked = b"2026-10-01 20:00:00 [info] beforeQuit: handler fired, going down\n\
2026-10-01 20:00:00 [info] beforeQuit: vetoed by before-quit interceptor\n";
        assert_eq!(quit_news(asked), Some(Quitting::Confirming));
        let waiting =
            b"2026-10-01 20:00:09 [info] [updater-guard] restart deferred; 2 local session(s) still running\n";
        assert_eq!(quit_news(waiting), Some(Quitting::AfterWork));
        assert_eq!(quit_news(b"2026-10-01 20:00:00 [info] willQuit: handler is ready for quit, so quitting\n"), None);
    }

    /// A stand-in for Claude while it quits: whether it runs, and its log.
    struct Claude {
        _dir: crate::testing::TempDir,
        log: PathBuf,
        running: std::sync::Arc<AtomicBool>,
    }

    impl Claude {
        fn new() -> Claude {
            let dir = crate::testing::tempdir().unwrap();
            let log = dir.path().join("main.log");
            fs::write(&log, "2026-10-01 20:00:00 [info] started\n").unwrap();
            Claude { _dir: dir, log, running: std::sync::Arc::new(AtomicBool::new(true)) }
        }

        fn says(&self, line: &str) {
            use std::io::Write as _;
            let mut f = fs::OpenOptions::new().append(true).open(&self.log).unwrap();
            writeln!(f, "2026-10-01 20:00:01 [info] {line}").unwrap();
        }

        /// Its log from now on, as `quit` reads it right before asking Claude to quit.
        fn log(&self) -> QuitLog {
            QuitLog::start(&self.log)
        }

        /// Wait for it to quit as `quit` does, with `limits` in milliseconds; what was heard, and how
        /// it ended.
        fn wait(
            &self,
            mut log: QuitLog,
            stop: &AtomicBool,
            limits: (u64, u64),
        ) -> (Vec<Quitting>, Result<(), NotReady>) {
            let heard = std::sync::Mutex::new(Vec::new());
            let tell = |q: Quitting| heard.lock().unwrap().push(q);
            let watch = Watch { progress: Some(&tell), stop: Some(stop), step: None };
            let running = self.running.clone();
            let limits = (Duration::from_millis(limits.0), Duration::from_millis(limits.1));
            let result = wait_for_quit(|| running.load(Ordering::Relaxed), &mut log, limits, &watch)
                .map_err(|e| *e.downcast_ref::<NotReady>().unwrap());
            (heard.into_inner().unwrap(), result)
        }
    }

    #[test]
    fn cancelling_in_claude_then_stopping_here_changes_nothing() {
        let claude = Claude::new();
        let stop = AtomicBool::new(false);
        let log = claude.log();
        std::thread::scope(|s| {
            s.spawn(|| {
                claude.says("beforeQuit: vetoed by before-quit interceptor");
                // Cancel in Claude says nothing; the user stops waiting here instead.
                std::thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::Relaxed);
            });
            let (heard, result) = claude.wait(log, &stop, (5000, 5000));
            assert_eq!(heard, [Quitting::Asked, Quitting::Confirming]);
            assert_eq!(result, Err(NotReady::Stopped));
        });
    }

    #[test]
    fn waiting_for_claudes_work_waits_as_long_as_it_takes() {
        let claude = Claude::new();
        let stop = AtomicBool::new(false);
        let log = claude.log();
        std::thread::scope(|s| {
            s.spawn(|| {
                claude.says("beforeQuit: vetoed by before-quit interceptor");
                // The user reads the question for a moment (longer than one look at the log).
                std::thread::sleep(Duration::from_millis(400));
                claude.says("[updater-guard] restart deferred; 1 local session(s) still running");
                // Longer than either limit: the user chose to wait.
                std::thread::sleep(Duration::from_millis(1800));
                claude.says("[updater-guard] all local sessions idle; restarting");
                claude.running.store(false, Ordering::Relaxed);
            });
            let (heard, result) = claude.wait(log, &stop, (300, 1500));
            assert_eq!(heard, [Quitting::Asked, Quitting::Confirming, Quitting::AfterWork]);
            assert_eq!(result, Ok(()));
        });
    }

    #[test]
    fn claude_gets_a_limit_for_saying_nothing_and_for_asking() {
        let claude = Claude::new();
        let stop = AtomicBool::new(false);
        assert_eq!(claude.wait(claude.log(), &stop, (300, 5000)), (vec![Quitting::Asked], Err(NotReady::StillOpen)));
        // Asked, and nobody answers: the longer limit, then give up.
        claude.says("beforeQuit: vetoed by before-quit interceptor");
        let started = Instant::now();
        let mut log = QuitLog::start(&claude.log);
        log.offset = 0;
        let running = claude.running.clone();
        let result = wait_for_quit(
            || running.load(Ordering::Relaxed),
            &mut log,
            (Duration::from_millis(100), Duration::from_millis(400)),
            &Watch::default(),
        );
        assert_eq!(result.unwrap_err().downcast_ref::<NotReady>(), Some(&NotReady::StillOpen));
        assert!(started.elapsed() >= Duration::from_millis(400), "{:?}", started.elapsed());
    }

    #[test]
    fn the_quit_log_is_read_as_it_grows() {
        use std::io::Write as _;
        let dir = crate::testing::tempdir().unwrap();
        let path = dir.path().join("main.log");
        fs::write(&path, "an old veto: beforeQuit: vetoed by before-quit interceptor\n").unwrap();
        let mut log = QuitLog::start(&path);
        assert_eq!(log.read(), None, "only what comes after the request counts");
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        // Half a line is left for the next look.
        write!(f, "beforeQuit: vetoed by before-quit").unwrap();
        assert_eq!(log.read(), None);
        writeln!(f, " interceptor").unwrap();
        assert_eq!(log.read(), Some(Quitting::Confirming));
        writeln!(f, "[updater-guard] restart deferred; 1 local session(s) still running").unwrap();
        assert_eq!(log.read(), Some(Quitting::AfterWork));
        // Claude started a new log.
        fs::write(&path, "x\n").unwrap();
        assert_eq!(log.read(), None);
    }

    #[test]
    fn a_quit_that_did_not_go_through_leaves_claude_open() {
        let opened = std::cell::Cell::new(0);
        let reopen = || {
            opened.set(opened.get() + 1);
            Ok(())
        };
        let reason = |r: anyhow::Result<()>| *r.unwrap_err().downcast_ref::<NotReady>().unwrap();
        // Claude itself quit, but one of its processes did not.
        assert_eq!(reason(left_as_found(Err(NotReady::StillOpen.into()), || true, reopen)), NotReady::HelpersLeft);
        // The wait was stopped after Claude had gone.
        assert_eq!(reason(left_as_found(Err(NotReady::Stopped.into()), || true, reopen)), NotReady::Stopped);
        assert_eq!(opened.get(), 2);
        // Claude is still open (asking, or finishing its work), or quit fully: left as it is.
        assert_eq!(reason(left_as_found(Err(NotReady::StillOpen.into()), || false, reopen)), NotReady::StillOpen);
        assert_eq!(reason(left_as_found(Err(NotReady::Stopped.into()), || false, reopen)), NotReady::Stopped);
        assert!(left_as_found(Ok(()), || true, reopen).is_ok());
        assert_eq!(opened.get(), 2);
        // Opening it again fails: that is what is reported.
        let failed = left_as_found(Err(NotReady::StillOpen.into()), || true, || anyhow::bail!("no"));
        assert!(format!("{:#}", failed.unwrap_err()).starts_with("opening Claude again"));
    }

    /// Lines as Claude writes them to `main.log`.
    fn log(lines: &[&str]) -> Vec<u8> {
        lines.iter().map(|l| format!("2026-12-01 10:00:00 [info] {l}\n")).collect::<String>().into_bytes()
    }

    const STALE: &str =
        "Cannot start session local_x: OAuthError (session_stale_relogin detail=GET /authorize reports this sign-in as too old)";
    const RESTORED: &str = "[oauth] restored the stored session_stale_relogin failures: the sessionKey is unchanged, so the person must sign in again";
    const DROPPED: &str = "[oauth] dropped the stored session_stale_relogin failures: the sessionKey changed or is gone";
    const CLEARING: &str = "[oauth] clearing latched session_stale_relogin failures";
    const STARTING: &str = "Starting app {";

    #[test]
    fn the_newest_decisive_line_says_whether_claude_must_be_signed_in_to_again() {
        let news = |lines: &[&str]| relogin_news(&log(lines), true);
        assert_eq!(news(&["started", "[updater] nothing new"]), None);
        assert_eq!(news(&[STALE]), Some(true));
        assert_eq!(news(&["[oauth-v2] short-circuiting fresh /authorize on latched session_stale_relogin for cacheKey=acct:x"]), Some(true));
        assert_eq!(
            news(&["oauth: /authorize not sent: the server says this sign-in is too old (session_stale_relogin), so the person must sign in again"]),
            Some(true)
        );
        // Signed in again, or to another account. Clearing alone does not count: restored or dropped follows.
        assert_eq!(news(&[STALE, CLEARING, DROPPED]), Some(false));
        assert_eq!(news(&[STALE, CLEARING]), Some(true));
        assert_eq!(news(&[STALE, DROPPED, CLEARING]), Some(false));
        // A new run of Claude is fine, until Claude restores the refusals it kept.
        assert_eq!(news(&[STALE, STARTING, "  version: '6.28899.6',", "}"]), Some(false));
        assert_eq!(news(&[STALE, DROPPED, STARTING, CLEARING, RESTORED]), Some(true));
    }

    #[test]
    fn a_line_cut_off_at_the_start_of_a_read_does_not_count() {
        let whole = log(&[DROPPED]);
        // The read begins inside the line, after "dropped the ": what is left reads like a refusal.
        let cut = &whole[whole.windows(6).position(|w| w == b"stored").unwrap()..];
        assert_eq!(relogin_news(cut, false), None);
        assert_eq!(relogin_news(&whole, true), Some(false));
        // Lines that start within the read count.
        let mut more = cut.to_vec();
        more.extend(log(&[STALE]));
        assert_eq!(relogin_news(&more, false), Some(true));
    }

    /// Claude's log folder, with Claude running or not.
    struct Logs {
        _dir: crate::testing::TempDir,
        ctx: Ctx,
    }

    impl Logs {
        fn new(running: bool) -> Logs {
            let dir = crate::testing::tempdir().unwrap();
            let mut paths = crate::paths::Paths::new(dir.path().join("Claude"), dir.path().join("state"));
            paths.desktop_logs = dir.path().join("Logs");
            fs::create_dir_all(&paths.desktop_logs).unwrap();
            let fake = crate::ctx::FakeDesktop { running: Some(running), active: None };
            let ctx = Ctx::new(paths, crate::config::Config::default(), fake, crate::ctx::LogSink::Silent);
            Logs { _dir: dir, ctx }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.ctx.paths.desktop_logs.join(name)
        }

        /// A whole file, last written `age` seconds ago.
        fn write(&self, name: &str, content: &[u8], age: u64) {
            fs::write(self.path(name), content).unwrap();
            self.touch(name, age);
        }

        fn touch(&self, name: &str, age: u64) {
            let file = fs::File::options().write(true).open(self.path(name)).unwrap();
            file.set_modified(std::time::SystemTime::now() - Duration::from_secs(age)).unwrap();
        }

        /// What Claude writes to `main.log` now.
        fn append(&self, text: &[u8]) {
            use std::io::Write as _;
            fs::OpenOptions::new().append(true).open(self.path("main.log")).unwrap().write_all(text).unwrap();
        }

        fn relogin(&self) -> bool {
            detect(&self.ctx).code_relogin
        }
    }

    #[test]
    fn the_newest_log_with_a_say_decides_and_is_read_as_it_grows() {
        let logs = Logs::new(true);
        logs.write("main2.log", &log(&[DROPPED]), 7200);
        logs.write("main1.log", &log(&[STALE]), 3600);
        logs.write("main.log", &log(&["started"]), 0);
        // The newest file says nothing; the next one does, and the older one after it is not asked.
        assert!(logs.relogin());
        logs.append(&log(&[CLEARING]));
        assert!(logs.relogin(), "clearing alone changes nothing");
        logs.append(&log(&[DROPPED]));
        assert!(!logs.relogin());
        logs.append(&log(&[STARTING, CLEARING, RESTORED]));
        assert!(logs.relogin());
        // Half a line is read once it is whole.
        logs.append(b"2026-12-01 10:00:01 [info] [oauth] dropped the stored session_stale_relo");
        assert!(logs.relogin());
        logs.append(b"gin failures: the sessionKey changed or is gone\n");
        assert!(!logs.relogin());
        logs.append(&log(&[STALE]));
        assert!(logs.relogin());

        // Nothing is said while Claude is closed.
        let closed = Logs::new(false);
        closed.write("main.log", &log(&[STALE]), 0);
        assert!(!closed.relogin());
    }

    #[test]
    fn a_log_claude_rotated_is_read_afresh() {
        let logs = Logs::new(true);
        let noise = vec!["[updater] checked for updates, nothing new this time around"; 60];
        let mut old = log(&[STALE]);
        old.extend(log(&noise));
        logs.write("main1.log", &old, 3600);
        logs.write("main.log", &log(&["started"]), 60);
        assert!(logs.relogin());
        // Signed in again early on, then a longer stretch than the old main1.log.
        logs.append(&log(&[DROPPED]));
        logs.append(&log(&noise));
        logs.append(&log(&noise));
        assert!(!logs.relogin());
        // Claude starts a new main.log and renames the others: main1.log is another file now.
        fs::rename(logs.path("main1.log"), logs.path("main2.log")).unwrap();
        fs::rename(logs.path("main.log"), logs.path("main1.log")).unwrap();
        logs.touch("main1.log", 30);
        logs.write("main.log", &log(&["started"]), 0);
        assert!(!logs.relogin(), "main1.log is the one that was main.log");
    }
}
