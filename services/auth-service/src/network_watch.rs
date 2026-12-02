//! Notices when the way to Claude's or Codex's servers comes back, so renewals and quota that
//! waited for it go again at once (the user, 11-29: after a restart AuthBaton often starts before
//! the proxy app). Each provider is watched on its own: a proxy may send the two through different
//! nodes, and one of them being cut off must not hold up the other. Signals: the system's network
//! or proxy settings change (for both); a request of its own gets through; or, while its
//! background requests do not, a probe of its host once a minute does. Read-only: no setting is
//! changed and the probe carries no credential.
use std::collections::hash_map::DefaultHasher;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// How often the settings are read; a read is a few calls into configd.
const LOOK: u64 = 5;
/// After a change the proxy app may still be opening its port.
const SETTLE: u64 = 3;
/// While nothing gets through, one probe a minute instead of each account backing off.
const PROBE: u64 = 60;

pub type Settings = Arc<dyn Fn() -> Option<u64> + Send + Sync>;
pub type Reach = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct Runtime {
    settings: Settings,
    seen: Option<u64>,
    next_look: u64,
    changed_at: Option<u64>,
    links: [Link; 2],
}

impl Runtime {
    /// Tests and anything built without the service: settings never change, every host answers.
    pub fn off() -> Self {
        Self::with(Arc::new(|| None), Arc::new(|_| true))
    }
    pub fn start() -> Self {
        Self::with(Arc::new(settings), Arc::new(reachable))
    }
    pub fn with(settings: Settings, reach: Reach) -> Self {
        Self {
            settings,
            seen: None,
            next_look: 0,
            changed_at: None,
            links: [
                Link::new("claude", reach.clone()),
                Link::new("codex", reach),
            ],
        }
    }
    /// This provider's background checks and quota queries wait; what a person asks for still goes.
    pub fn down(&self, provider: &str) -> bool {
        self.links
            .iter()
            .any(|link| link.provider == provider && link.down_since.is_some())
    }
    /// A background request to this provider failed in a way a missing network explains.
    pub fn suspect(&mut self, provider: &str, time: u64) {
        if let Some(link) = self.link(provider) {
            link.suspect(time);
        }
    }
    /// A request to this provider got an answer: the way there works, whatever a probe said.
    pub fn reached(&mut self, provider: &str, time: u64) {
        if let Some(link) = self.link(provider) {
            link.reached(time);
        }
    }
    /// The providers whose waiting work should go again now.
    pub fn tick(&mut self, time: u64) -> Vec<&'static str> {
        if time >= self.next_look {
            self.next_look = time + LOOK;
            if let Some(current) = (self.settings)() {
                if self.seen.is_some_and(|seen| seen != current) {
                    self.changed_at = Some(time);
                }
                self.seen = Some(current);
            }
        }
        if self.changed_at.is_some_and(|at| time >= at + SETTLE) {
            self.changed_at = None;
            for link in &mut self.links {
                link.renew();
            }
        }
        self.links
            .iter_mut()
            .filter_map(|link| link.tick(time).then_some(link.provider))
            .collect()
    }
    fn link(&mut self, provider: &str) -> Option<&mut Link> {
        self.links.iter_mut().find(|link| link.provider == provider)
    }
    #[cfg(test)]
    pub fn probing(&self, provider: &str) -> bool {
        self.links
            .iter()
            .any(|link| link.provider == provider && link.probe.is_some())
    }
    #[cfg(test)]
    pub fn wait(&self) {
        while self.links.iter().any(|link| {
            link.probe
                .as_ref()
                .is_some_and(|probe| !probe.is_finished())
        }) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// The way out to one provider's servers.
struct Link {
    provider: &'static str,
    reach: Reach,
    /// Its background requests have not got through since then; they wait for the probe.
    down_since: Option<u64>,
    /// When a request or probe last got through: a failure soon after is the account's own.
    reached_at: Option<u64>,
    next_probe: u64,
    /// Dropped when newer word overtakes it (a request got through, the settings changed): its
    /// thread ends on its own and its stale answer is never read.
    probe: Option<JoinHandle<bool>>,
    /// What waited for this way out goes again at the next tick.
    back: bool,
}

impl Link {
    fn new(provider: &'static str, reach: Reach) -> Self {
        Self {
            provider,
            reach,
            down_since: None,
            reached_at: None,
            next_probe: 0,
            probe: None,
            back: false,
        }
    }
    fn suspect(&mut self, time: u64) {
        if self.down_since.is_some()
            || self.probe.is_some()
            || self.reached_at.is_some_and(|at| time < at + PROBE)
        {
            return;
        }
        self.start_probe();
    }
    fn reached(&mut self, time: u64) {
        self.reached_at = Some(time);
        self.probe = None;
        self.back |= self.down_since.take().is_some();
    }
    /// New settings: what was known about the way out no longer holds, and what waited goes
    /// again; if nothing gets through yet, the first failure probes again.
    fn renew(&mut self) {
        self.down_since = None;
        self.reached_at = None;
        self.probe = None;
        self.back = true;
    }
    fn tick(&mut self, time: u64) -> bool {
        if self.probe.as_ref().is_some_and(|probe| probe.is_finished()) {
            let probe = self.probe.take().expect("probe checked above");
            if probe.join().unwrap_or(false) {
                self.reached(time);
            } else {
                self.down_since.get_or_insert(time);
                self.next_probe = time + PROBE;
            }
        }
        if self.down_since.is_some() && self.probe.is_none() && time >= self.next_probe {
            self.start_probe();
        }
        std::mem::take(&mut self.back)
    }
    fn start_probe(&mut self) {
        let (reach, url) = (self.reach.clone(), probe_url(self.provider));
        self.probe = Some(std::thread::spawn(move || reach(url)));
    }
}

/// An unauthenticated address on the provider's API host: any HTTP answer means the way there,
/// proxy included, works.
fn probe_url(provider: &str) -> &'static str {
    if provider == "claude" {
        "https://api.anthropic.com/api/oauth/profile"
    } else {
        "https://chatgpt.com/backend-api/wham/usage"
    }
}

/// Through the same proxy settings as every other request, and given as long as the longest of
/// them (Claude's: 20 seconds), so a slow way out that real requests still cross is not taken for
/// none; curl exits 0 on any HTTP status.
fn reachable(url: &str) -> bool {
    crate::network::curl_status(
        url,
        &[
            "-q",
            "--silent",
            "--max-time",
            "20",
            "--output",
            "/dev/null",
            "--url",
            url,
        ],
        b"",
        Duration::from_secs(23),
    )
    .is_ok_and(|(exit, _)| exit == Some(0))
}

type CFTypeRef = *const c_void;
// kCFStringEncodingUTF8, kCFPropertyListXMLFormat_v1_0 (writes dictionary keys in sorted order).
const UTF8: u32 = 0x0800_0100;
const XML: isize = 100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: u8,
    ) -> CFTypeRef;
    fn CFPropertyListCreateData(
        alloc: CFTypeRef,
        list: CFTypeRef,
        format: isize,
        options: usize,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
    fn CFDataGetLength(data: CFTypeRef) -> isize;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFRelease(value: CFTypeRef);
}

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCreate(
        alloc: CFTypeRef,
        name: CFTypeRef,
        callout: CFTypeRef,
        context: CFTypeRef,
    ) -> CFTypeRef;
    fn SCDynamicStoreCopyProxies(store: CFTypeRef) -> CFTypeRef;
    fn SCDynamicStoreCopyValue(store: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
}

/// A Core Foundation object this code created or copied, released on drop.
struct Owned(CFTypeRef);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

fn string(text: &str) -> Owned {
    Owned(unsafe { CFStringCreateWithBytes(null(), text.as_ptr(), text.len() as isize, UTF8, 0) })
}

/// A digest of what decides whether requests get out: the proxy settings (manual, PAC), the
/// primary network and the DNS servers, which proxy apps change in TUN mode.
fn settings() -> Option<u64> {
    let name = string("AuthBaton");
    let store = Owned(unsafe { SCDynamicStoreCreate(null(), name.0, null(), null()) });
    if name.0.is_null() || store.0.is_null() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    hash(
        &mut hasher,
        &Owned(unsafe { SCDynamicStoreCopyProxies(store.0) }),
    );
    for key in [
        "State:/Network/Global/IPv4",
        "State:/Network/Global/IPv6",
        "State:/Network/Global/DNS",
    ] {
        let key = string(key);
        if key.0.is_null() {
            return None;
        }
        hash(
            &mut hasher,
            &Owned(unsafe { SCDynamicStoreCopyValue(store.0, key.0) }),
        );
    }
    Some(hasher.finish())
}

fn hash(hasher: &mut DefaultHasher, value: &Owned) {
    if value.0.is_null() {
        0u8.hash(hasher);
        return;
    }
    let data = Owned(unsafe { CFPropertyListCreateData(null(), value.0, XML, 0, null_mut()) });
    if data.0.is_null() {
        1u8.hash(hasher);
        return;
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(CFDataGetBytePtr(data.0), CFDataGetLength(data.0) as usize)
    };
    bytes.hash(hasher);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    /// Lets every probe finish, then ticks.
    fn settle(runtime: &mut Runtime, time: u64) -> Vec<&'static str> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while runtime.links.iter().any(|link| {
            link.probe
                .as_ref()
                .is_some_and(|probe| !probe.is_finished())
        }) {
            assert!(std::time::Instant::now() < deadline, "probe did not finish");
            std::thread::sleep(Duration::from_millis(2));
        }
        runtime.tick(time)
    }

    #[test]
    fn changed_settings_wake_both_providers_once_they_settle() {
        let current = Arc::new(AtomicU64::new(1));
        let read = current.clone();
        let mut runtime = Runtime::with(
            Arc::new(move || Some(read.load(Ordering::SeqCst))),
            Arc::new(|_| true),
        );
        assert!(runtime.tick(100).is_empty(), "the first look only records");
        assert!(runtime.tick(105).is_empty());
        current.store(2, Ordering::SeqCst);
        assert!(runtime.tick(107).is_empty(), "looks every 5 seconds");
        assert!(
            runtime.tick(110).is_empty(),
            "seen the change; the proxy app may still be opening its port"
        );
        assert!(runtime.tick(112).is_empty());
        assert_eq!(runtime.tick(113), ["claude", "codex"]);
        assert!(runtime.tick(120).is_empty(), "once per change");
        // A read that fails is no change.
        let mut unread = Runtime::with(Arc::new(|| None), Arc::new(|_| true));
        assert!(unread.tick(0).is_empty() && unread.tick(10).is_empty());
    }

    #[test]
    fn without_a_way_to_one_provider_it_alone_waits_and_is_probed_once_a_minute() {
        // The proxy's OpenAI route is down, Anthropic's works.
        let open = Arc::new(AtomicBool::new(false));
        let (anthropic, chatgpt) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (reach_open, to_anthropic, to_chatgpt) =
            (open.clone(), anthropic.clone(), chatgpt.clone());
        let mut runtime = Runtime::with(
            Arc::new(|| None),
            Arc::new(move |url| {
                if url == probe_url("claude") {
                    to_anthropic.fetch_add(1, Ordering::SeqCst);
                    true
                } else {
                    assert_eq!(url, probe_url("codex"));
                    to_chatgpt.fetch_add(1, Ordering::SeqCst);
                    reach_open.load(Ordering::SeqCst)
                }
            }),
        );
        runtime.suspect("codex", 100);
        assert!(settle(&mut runtime, 101).is_empty());
        assert!(runtime.down("codex") && !runtime.down("claude"));
        // A Claude failure meanwhile is looked at on its own: Anthropic answers, Claude goes on.
        runtime.suspect("claude", 102);
        assert!(settle(&mut runtime, 103).is_empty());
        assert!(!runtime.down("claude") && runtime.down("codex"));
        // Further Codex failures, and the minute in between, send nothing.
        runtime.suspect("codex", 104);
        assert!(runtime.tick(150).is_empty() && !runtime.probing("codex"));
        assert_eq!(chatgpt.load(Ordering::SeqCst), 1);
        runtime.tick(161);
        assert!(runtime.probing("codex"));
        assert!(settle(&mut runtime, 162).is_empty() && runtime.down("codex"));
        open.store(true, Ordering::SeqCst);
        runtime.tick(222);
        assert_eq!(
            settle(&mut runtime, 223),
            ["codex"],
            "through again: what waited goes"
        );
        assert!(!runtime.down("codex") && runtime.tick(300).is_empty());
        assert_eq!(
            (
                anthropic.load(Ordering::SeqCst),
                chatgpt.load(Ordering::SeqCst)
            ),
            (1, 3)
        );
        // A failure within a minute of a probe that got through is the account's own.
        runtime.suspect("codex", 260);
        assert!(!runtime.probing("codex"));
        runtime.suspect("codex", 290);
        assert!(runtime.probing("codex"));
        assert!(settle(&mut runtime, 291).is_empty() && !runtime.down("codex"));
    }

    #[test]
    fn a_request_that_gets_through_ends_the_wait_without_waiting_for_the_probe() {
        let mut runtime = Runtime::with(Arc::new(|| None), Arc::new(|_| false));
        runtime.suspect("claude", 100);
        settle(&mut runtime, 101);
        assert!(runtime.down("claude"));
        runtime.reached("claude", 130);
        assert_eq!(runtime.tick(131), ["claude"]);
        assert!(!runtime.down("claude") && !runtime.probing("claude"));
        // And for a minute a failure is the account's own.
        runtime.suspect("claude", 180);
        assert!(!runtime.probing("claude"));
    }

    #[test]
    fn new_settings_end_waiting_without_a_probe() {
        let current = Arc::new(AtomicU64::new(1));
        let read = current.clone();
        let mut runtime = Runtime::with(
            Arc::new(move || Some(read.load(Ordering::SeqCst))),
            Arc::new(|_| false),
        );
        runtime.tick(0);
        runtime.suspect("claude", 1);
        settle(&mut runtime, 2);
        assert!(runtime.down("claude"));
        current.store(2, Ordering::SeqCst);
        runtime.tick(5);
        assert_eq!(runtime.tick(8), ["claude", "codex"]);
        assert!(!runtime.down("claude"));
    }

    #[test]
    fn a_probe_newer_word_overtook_is_never_read() {
        // A slow probe (DNS or proxy hanging) that ends in failure.
        let current = Arc::new(AtomicU64::new(1));
        let read = current.clone();
        let gate = Arc::new(AtomicBool::new(false));
        let wait = gate.clone();
        let mut runtime = Runtime::with(
            Arc::new(move || Some(read.load(Ordering::SeqCst))),
            Arc::new(move |_| {
                while !wait.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                false
            }),
        );
        runtime.tick(0);
        // The proxy app comes up while a probe hangs: settings change and settle.
        runtime.suspect("codex", 1);
        current.store(2, Ordering::SeqCst);
        runtime.tick(5);
        assert_eq!(runtime.tick(8), ["claude", "codex"]);
        // A request gets through while the next probe hangs.
        runtime.suspect("claude", 9);
        assert!(runtime.probing("claude"));
        runtime.reached("claude", 10);
        assert!(!runtime.probing("claude") && !runtime.probing("codex"));
        // The old probes end in failure; no one reads them.
        gate.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        assert!(settle(&mut runtime, 11).is_empty());
        assert!(!runtime.down("codex") && !runtime.down("claude"));
    }

    #[test]
    #[ignore = "unauthenticated public GET probes using current macOS system proxy"]
    fn probes_reach_both_providers_through_the_system_proxy() {
        assert!(reachable(probe_url("claude")) && reachable(probe_url("codex")));
        assert!(!reachable("https://localhost:9/"));
    }

    #[test]
    fn the_system_settings_read_the_same_twice() {
        let first = settings();
        assert!(first.is_some());
        assert_eq!(first, settings());
    }
}
