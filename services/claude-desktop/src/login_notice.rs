//! Desktop's stale sign-in and the outcome of starting a Code session are separate facts.
//! Retain only transitions, not log lines or credentials. Rotation can split a fallback across files.
use crate::desktop::{INIT_MARKER, value_after};
use crate::model::CodeLogin;

#[derive(Default)]
pub(crate) struct LoginLog {
    events: Vec<Event>,
}

#[derive(Debug)]
enum Event {
    Reset,
    Identity(String, String),
    Stale,
    Blocked,
    Trying,
    Sessions(String, String),
    Cached(String),
    Warmed,
    Other,
}

impl LoginLog {
    pub fn starts_fresh(&self) -> bool {
        matches!(self.events.first(), Some(Event::Reset))
    }

    /// The overlap also used for the account scan can contain a previously processed failure.
    /// Only consume newly completed lines. An incomplete final line is read again on the next poll.
    pub fn append(&mut self, buf: &[u8], overlap: usize, from_start: bool) {
        let start = match buf[..overlap].iter().rposition(|b| *b == b'\n') {
            Some(i) => i + 1,
            None if from_start => 0,
            None => match buf.iter().position(|b| *b == b'\n') {
                Some(i) => i + 1,
                None => return,
            },
        };
        for bytes in buf[start..].split_inclusive(|b| *b == b'\n') {
            if !bytes.ends_with(b"\n") {
                break;
            }
            // Only the two lines after the specific fallback can prove a cache hit. Keep the first
            // two lines too, in case the preceding file ended during that sequence.
            let probe =
                self.events.len() < 2 || matches!(self.events.last(), Some(Event::Trying | Event::Sessions(..)));
            let line = String::from_utf8_lossy(bytes);
            let event = classify(&line, probe);
            if matches!(event, Event::Reset) {
                self.events.clear();
            }
            if probe || !matches!(event, Event::Other) {
                self.events.push(event);
            }
        }
    }
}

fn classify(line: &str, probe: bool) -> Event {
    use Event::*;
    if line.contains("Starting app {") || line.contains("dropped the stored session_stale_relogin") {
        return Reset;
    }
    if line.contains(INIT_MARKER) {
        if let (Some(account), Some(org)) = (value_after(line, "accountId="), value_after(line, "orgId=")) {
            return Identity(account, org);
        }
    }
    if line.contains("session_stale_relogin") {
        if line.contains("clearing latched session_stale_relogin") {
            return Other;
        }
        if line.contains("Cannot start session ")
            || line.contains("Failed to warm session ")
            || line.contains("Cannot get base query config: oauth failed")
        {
            return Blocked;
        }
        if line.contains("[ccdCredential] everyday credential unavailable (session_stale_relogin); trying a held Remote Control credential") {
            return Trying;
        }
        return Stale;
    }
    if line.contains("[CCD] Session ") && line.contains(" warmed successfully") {
        return Warmed;
    }
    if probe && line.contains("[oauth-v2] lookup orgId=") && line.contains("user:sessions:claude_code") {
        if let (Some(account), Some(org)) = (value_after(line, "cacheKey=acct:"), value_after(line, "orgId=")) {
            return Sessions(account, org);
        }
    }
    if probe && let Some(org) = value_after(line, "[oauth-v2] using cached token for orgId=") {
        return Cached(org);
    }
    Other
}

pub(crate) fn resolve<'a>(
    logs: impl Iterator<Item = &'a LoginLog>,
    account: Option<&str>,
    org: Option<&str>,
) -> CodeLogin {
    use Event::*;
    let mut state = CodeLogin::Normal;
    let mut identity = None;
    let mut trying = false;
    let mut lookup = None;
    for event in logs.flat_map(|log| &log.events) {
        let prev_lookup = lookup.take();
        let prev_trying = std::mem::take(&mut trying);
        match event {
            Reset => {
                identity = None;
                state = CodeLogin::Normal;
            }
            Identity(a, o) => {
                if identity.is_some_and(|who| who != (a, o)) {
                    state = CodeLogin::Normal;
                }
                identity = Some((a, o));
            }
            Blocked => state = CodeLogin::Blocked,
            // A restored latch says nothing new about a fallback that already worked, or failed.
            Trying | Stale => {
                if state == CodeLogin::Normal {
                    state = CodeLogin::Stale;
                }
                trying = matches!(event, Trying);
            }
            Sessions(a, o) if prev_trying && account.is_none_or(|v| v == a) && org.is_none_or(|v| v == o) => {
                lookup = Some(o);
            }
            Cached(o) if prev_lookup == Some(o) => state = CodeLogin::Available,
            Warmed if state != CodeLogin::Normal => state = CodeLogin::Available,
            _ => {}
        }
    }
    if identity.is_some_and(|(a, o)| account.is_some_and(|v| v != a) || org.is_some_and(|v| v != o)) {
        return CodeLogin::Normal;
    }
    state
}
