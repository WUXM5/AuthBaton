//! One connection per desktop session. Every request uses this worker, which
//! also answers renewal requests while a login or status read is blocked.
use crate::desktop_host::Endpoint;
use crate::platform::Result;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

type Socket = WebSocket<UnixStream>;
const FAILED: &str = "rpc_delivery_failed";
const REFRESH: &str = "account/chatgptAuthTokens/refresh";
const WAIT: Duration = Duration::from_secs(7);
const TIMEOUT: &str = "rpc_timeout";

pub struct Request {
    pub workspace: String,
    pub deadline: Instant,
    pub reply: SyncSender<Option<Value>>,
}

struct Job {
    operation: &'static str,
    params: Value,
    deadline: Instant,
    done: SyncSender<Value>,
}

#[derive(Clone)]
pub struct Peer {
    pub endpoint: Endpoint,
    jobs: SyncSender<Job>,
}

pub struct Connection {
    pub peer: Peer,
    requests: Receiver<Request>,
    worker: JoinHandle<()>,
}
impl Peer {
    pub fn execute(&self, operation: &'static str, params: Value) -> Value {
        if !self.endpoint.live() {
            return failure("shared_server_missing");
        }
        let (done, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + Duration::from_secs(45);
        if self
            .jobs
            .try_send(Job {
                operation,
                params,
                deadline,
                done,
            })
            .is_err()
        {
            return failure(FAILED);
        }
        match rx.recv_timeout(Duration::from_secs(46)) {
            Ok(value) if self.endpoint.live() => value,
            Err(mpsc::RecvTimeoutError::Timeout) => failure(TIMEOUT),
            _ => failure(FAILED),
        }
    }
}
impl Connection {
    pub fn connect(endpoint: Endpoint) -> Result<Self> {
        let stream = endpoint.connect()?;
        let (tx, requests) = mpsc::sync_channel(1);
        let (jobs, rx) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let _ = serve(stream, rx, tx);
        });
        Ok(Self {
            peer: Peer { endpoint, jobs },
            requests,
            worker,
        })
    }
    pub fn live(&self) -> bool {
        !self.worker.is_finished() && self.peer.endpoint.live()
    }
    pub fn take_request(&self) -> Option<Request> {
        self.requests.try_recv().ok()
    }
}
fn failure(code: &str) -> Value {
    json!({"ok":false,"code":code})
}
fn send(ws: &mut Socket, value: Value) -> Result<()> {
    ws.send(Message::Text(value.to_string().into()))
        .map_err(|_| FAILED)
}
fn read(ws: &mut Socket) -> Result<Option<Value>> {
    match ws.read() {
        Ok(Message::Text(text)) => serde_json::from_str(&text).map(Some).map_err(|_| FAILED),
        Ok(Message::Ping(_) | Message::Pong(_)) => Ok(None),
        Err(tungstenite::Error::Io(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            Ok(None)
        }
        _ => Err(FAILED),
    }
}
fn answer(params: &Value, tx: &SyncSender<Request>) -> Option<Value> {
    if params["reason"] != "unauthorized" {
        return None;
    }
    let workspace = params["previousAccountId"]
        .as_str()
        .filter(|v| !v.is_empty())?;
    let (reply, response) = mpsc::sync_channel(1);
    let deadline = Instant::now() + WAIT;
    tx.try_send(Request {
        workspace: workspace.to_owned(),
        deadline,
        reply,
    })
    .ok()?;
    let auth = response
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()??;
    (auth["chatgptAccountId"] == workspace && Instant::now() < deadline).then_some(auth)
}

struct Session {
    ws: Socket,
    refresh: SyncSender<Request>,
    instance: String,
    serial: u64,
    deadline: Instant,
    observed: Option<String>,
    bound: Option<String>,
    usage: Option<Value>,
    credits: crate::quota::CreditReadings,
    login: Option<bool>,
    updated: bool,
    batch: Option<tasks::Batch>,
}

fn serve(stream: UnixStream, jobs: Receiver<Job>, refresh: SyncSender<Request>) -> Result<()> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|_| FAILED)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| FAILED)?;
    let (mut ws, _) = tungstenite::client("ws://localhost/rpc", stream).map_err(|_| FAILED)?;
    ws.get_mut()
        .set_read_timeout(Some(Duration::from_millis(75)))
        .map_err(|_| FAILED)?;
    let mut session = Session {
        ws,
        refresh,
        instance: crate::platform::random_id()?,
        serial: 0,
        deadline: Instant::now() + Duration::from_secs(6),
        observed: None,
        bound: None,
        usage: None,
        credits: Default::default(),
        login: None,
        updated: false,
        batch: None,
    };
    let init=session.rpc("initialize",json!({
        "clientInfo":{"name":"authbaton","title":"AuthBaton","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}
    }))?;
    if !init.is_object() {
        return Err(FAILED);
    }
    send(&mut session.ws, json!({"method":"initialized"}))?;
    loop {
        match jobs.try_recv() {
            Ok(job) => {
                session.deadline = job.deadline;
                let result = session.execute(job.operation, &job.params);
                let disconnected = matches!(result, Err(FAILED | TIMEOUT));
                let _ = job.done.send(result.unwrap_or_else(failure));
                // An unacknowledged request is never replayed on the next connection.
                if disconnected {
                    return Err(FAILED);
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            Err(mpsc::TryRecvError::Empty) => {
                if let Some(message) = read(&mut session.ws)? {
                    session.event(&message)?;
                }
            }
        }
    }
}

impl Session {
    fn event(&mut self, msg: &Value) -> Result<()> {
        let p = &msg["params"];
        match msg["method"].as_str() {
            Some(REFRESH) if msg["id"].is_number() || msg["id"].is_string() => {
                let response = match answer(p, &self.refresh) {
                    Some(auth) => json!({"id":msg["id"],"result":auth}),
                    None => {
                        json!({"id":msg["id"],"error":{"code":-32000,"message":"AuthBaton renewal unavailable"}})
                    }
                };
                send(&mut self.ws, response)?;
            }
            Some("account/login/completed") if p["loginId"].is_null() => {
                self.login = p["success"].as_bool()
            }
            Some("account/updated") => {
                self.updated = true;
                self.observed = None;
                self.bound = None;
                self.usage = None;
                self.credits = Default::default();
            }
            Some("account/rateLimits/updated") => {
                if let Some(owner) = &self.observed
                    && let Some(bucket) = codex_bucket(p)
                {
                    let now = crate::status::now();
                    self.credits.observe(bucket, now);
                    if let Some(usage) = usage(owner, bucket, now) {
                        self.usage = Some(usage);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let until = self.deadline.min(Instant::now() + Duration::from_secs(12));
        if Instant::now() >= until {
            return Err(TIMEOUT);
        }
        self.serial += 1;
        send(
            &mut self.ws,
            json!({"method":method,"params":params,"id":self.serial}),
        )?;
        while Instant::now() < until {
            let Some(msg) = read(&mut self.ws)? else {
                continue;
            };
            if msg.get("method").is_some() {
                self.event(&msg)?;
            } else if msg["id"] == self.serial {
                if let Some(error) = msg.get("error") {
                    return Err(if error["code"] == -32601 {
                        "protocol_incompatible"
                    } else if error["message"]
                        .as_str()
                        .is_some_and(|s| s.contains("unauthorized (401)"))
                    {
                        "account_unauthorized"
                    } else {
                        "rpc_failed"
                    });
                }
                return msg.get("result").cloned().ok_or("rpc_failed");
            }
        }
        Err(TIMEOUT)
    }
    fn status(&mut self) -> Result<Value> {
        let result = self.rpc(
            "getAuthStatus",
            json!({"includeToken":true,"refreshToken":false}),
        )?;
        let mut value = json!({"ok":true,"instance":self.instance});
        let owner = match result["authMethod"].as_str() {
            None if result["requiresOpenaiAuth"] == true && result["authToken"].is_null() => {
                value["signedOut"] = json!(true);
                None
            }
            Some(mode @ ("chatgpt" | "chatgptAuthTokens")) => {
                let token = result["authToken"].as_str().ok_or("unsupported_auth")?;
                let owner =
                    crate::credentials::access_owner(token).map_err(|_| "unsupported_auth")?;
                if owner.split(':').any(str::is_empty) {
                    return Err("unsupported_auth");
                }
                value["mode"] = json!(mode);
                value["hash"] = json!(format!("{:x}", Sha256::digest(token.as_bytes())));
                value["owner"] = json!(owner);
                if mode != "chatgptAuthTokens" {
                    self.bound = None
                }
                Some(owner)
            }
            _ => return Err("unsupported_auth"),
        };
        if owner != self.observed {
            self.usage = None;
            self.credits = Default::default();
            self.bound = None;
            self.observed = owner;
        }
        value["boundOwner"] = json!(self.bound);
        value["usageObservation"] = json!(self.usage);
        if self.observed.is_some() {
            value["creditObservation"] = json!(self.credits);
        }
        Ok(value)
    }
    fn identity(&mut self, owner: &str) -> Result<Value> {
        let current = self.status()?;
        if current["owner"] != owner || current["mode"] != "chatgptAuthTokens" {
            return Err("identity_changed");
        }
        Ok(current)
    }
    fn bind(&mut self, owner: &str) -> Result<Value> {
        self.identity(owner)?;
        let account = match self.rpc("account/read", json!({"refreshToken":false})) {
            Ok(v) if v["account"]["type"] == "chatgpt" => "ok",
            Err("account_unauthorized") => "unauthorized",
            Err(FAILED | TIMEOUT) => return Err(FAILED),
            _ => "unknown",
        };
        let mut current = self.identity(owner)?;
        self.bound = Some(owner.to_owned());
        current["boundOwner"] = json!(owner);
        current["confirmed"] = json!(true);
        current["account"] = json!(account);
        Ok(current)
    }
    fn apply(&mut self, p: &Value) -> Result<Value> {
        let owner = p["owner"].as_str().ok_or("identity_mismatch")?;
        let auth = &p["auth"];
        let token = auth["accessToken"].as_str().ok_or("identity_mismatch")?;
        if crate::credentials::access_owner(token).ok().as_deref() != Some(owner)
            || auth["chatgptAccountId"].as_str() != owner.rsplit(':').next()
        {
            return Err("identity_mismatch");
        }
        let busy = self.busy()?;
        if !busy.is_empty() {
            return Ok(json!({"ok":false,"code":"tasks_active","tasks":busy}));
        }
        let before = self.status()?;
        if p["currentOnly"] == true && before["owner"] != owner {
            return Err("identity_changed");
        }
        if !before["owner"].is_null()
            && before["owner"] != p["previousOwner"]
            && before["owner"] != owner
        {
            return Err("identity_changed");
        }
        if before["owner"] == owner && before["mode"] == "chatgptAuthTokens" {
            return self.bind(owner);
        }
        self.login = None;
        self.updated = false;
        self.bound = None;
        let ack = self.rpc(
            "account/login/start",
            json!({"type":"chatgptAuthTokens","accessToken":token,
            "chatgptAccountId":auth["chatgptAccountId"],"chatgptPlanType":auth["chatgptPlanType"]}),
        )?;
        if ack["type"] != "chatgptAuthTokens" {
            return Err("protocol_incompatible");
        }
        let until = self.deadline.min(Instant::now() + Duration::from_secs(13));
        while self.login.is_none() || (self.login == Some(true) && !self.updated) {
            if Instant::now() >= until {
                return Err(TIMEOUT);
            }
            if let Some(msg) = read(&mut self.ws)? {
                self.event(&msg)?
            }
        }
        if self.login != Some(true) {
            return Err("login_unconfirmed");
        }
        let login = self.bind(owner)?;
        if login["account"] != "ok" {
            return Err(if login["account"] == "unauthorized" {
                "account_unauthorized"
            } else {
                "login_unconfirmed"
            });
        }
        Ok(login)
    }
    fn execute(&mut self, op: &str, p: &Value) -> Result<Value> {
        match op {
            "poll" => self.status(),
            "preflight" => {
                let busy = self.busy()?;
                if !busy.is_empty() {
                    return Ok(json!({"ok":false,"code":"tasks_active","tasks":busy}));
                }
                self.status()
            }
            "apply" => self.apply(p),
            "bind" => self.bind(p["owner"].as_str().ok_or("identity_changed")?),
            _ => self.automatic(op, p),
        }
    }
}

fn codex_bucket(p: &Value) -> Option<&Value> {
    let bucket = p["rateLimitsByLimitId"]
        .get("codex")
        .filter(|b| !b.is_null())
        .unwrap_or(&p["rateLimits"]);
    (bucket.is_object() && (bucket["limitId"].is_null() || bucket["limitId"] == "codex"))
        .then_some(bucket)
}

fn usage(owner: &str, bucket: &Value, now: u64) -> Option<Value> {
    let mut remaining = 100.0f64;
    let mut expires = u64::MAX;
    for w in [&bucket["primary"], &bucket["secondary"]]
        .into_iter()
        .filter(|v| !v.is_null())
    {
        let used = w["usedPercent"].as_f64()?;
        let reset = w["resetsAt"].as_u64()?;
        if !(0.0..=100.0).contains(&used) || reset <= now {
            return None;
        }
        remaining = remaining.min(100.0 - used);
        expires = expires.min(reset);
    }
    (expires < u64::MAX)
        .then(|| json!({"owner":owner,"checked_at":now,"remaining":remaining,"expires_at":expires}))
}

mod tasks;
#[cfg(test)]
mod tests;
