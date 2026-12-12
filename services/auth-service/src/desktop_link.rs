//! The app-server's second client handles only identity checks and renewal.
//! It must answer a 401 while a renderer RPC is waiting on that very answer.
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
const FAILED: &str = "桌面续期通道已断开，正在重新连接";
pub const MISMATCH: &str = "桌面与专用服务的登录不一致，已暂停接管";
const REFRESH: &str = "account/chatgptAuthTokens/refresh";
const WAIT: Duration = Duration::from_secs(7);
// A read issued just before a 401 can be held until app-server's 10 s deadline.
const VERIFY: Duration = Duration::from_secs(11);

// One reply channel per request. The request ID never leaves this connection.
// A reply returned after the deadline, or to a previous socket, is discarded.
pub struct Request {
    pub workspace: String,
    pub deadline: Instant,
    pub reply: SyncSender<Option<Value>>,
}

struct Check {
    mode: Option<String>,
    hash: Option<String>,
    done: SyncSender<bool>,
}

#[derive(Clone)]
pub struct Peer {
    pub endpoint: Endpoint,
    check: SyncSender<Check>,
}

impl Peer {
    pub fn verify(&self, seen: &Value) -> Result<()> {
        let (done, rx) = mpsc::sync_channel(1);
        let check = Check {
            mode: seen["mode"].as_str().map(str::to_owned),
            hash: seen["hash"].as_str().map(str::to_owned),
            done,
        };
        self.check.try_send(check).map_err(|_| FAILED)?;
        match rx.recv_timeout(VERIFY) {
            Ok(true) => Ok(()),
            Ok(false) => Err(MISMATCH),
            Err(_) => Err(FAILED),
        }
    }
}

pub struct Connection {
    pub peer: Peer,
    requests: Receiver<Request>,
    worker: JoinHandle<()>,
}
impl Connection {
    pub fn connect(endpoint: Endpoint) -> Result<Self> {
        let stream = endpoint.connect()?;
        let (tx, requests) = mpsc::sync_channel(1);
        let (check, rx) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let _ = serve(stream, rx, tx);
        });
        Ok(Self {
            peer: Peer { endpoint, check },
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
fn serve(stream: UnixStream, checks: Receiver<Check>, tx: SyncSender<Request>) -> Result<()> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|_| FAILED)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| FAILED)?;
    let (mut ws, _) = tungstenite::client("ws://localhost/rpc", stream).map_err(|_| FAILED)?;
    send(
        &mut ws,
        json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"authbaton","title":"AuthBaton","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }}),
    )?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if Instant::now() >= until {
            return Err(FAILED);
        }
        if let Some(m) = read(&mut ws)?
            && m.get("method").is_none()
            && m["id"] == 1
        {
            if !m["result"].is_object() {
                return Err(FAILED);
            }
            break;
        }
    }
    send(&mut ws, json!({"method":"initialized"}))?;
    ws.get_ref()
        .set_read_timeout(Some(Duration::from_millis(80)))
        .map_err(|_| FAILED)?;
    let mut serial = 1u64;
    let mut pending: Option<(Check, Instant)> = None;
    loop {
        if let Some((_, deadline)) = &pending {
            if Instant::now() >= *deadline {
                return Err(FAILED);
            }
        } else {
            match checks.try_recv() {
                Ok(check) => {
                    serial += 1;
                    send(
                        &mut ws,
                        json!({"id":serial,"method":"getAuthStatus",
                        "params":{"includeToken":true,"refreshToken":false}}),
                    )?;
                    pending = Some((check, Instant::now() + VERIFY));
                }
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(m) = read(&mut ws)? else { continue };
        if m["method"] == REFRESH && (m["id"].is_number() || m["id"].is_string()) {
            let response = answer(&m["params"], &tx);
            let reply = match response {
                Some(auth) => json!({"id":m["id"],"result":auth}),
                None => {
                    json!({"id":m["id"],"error":{"code":-32000,"message":"AuthBaton renewal unavailable"}})
                }
            };
            send(&mut ws, reply)?;
        } else if m.get("method").is_none()
            && m["id"] == serial
            && let Some((check, _)) = pending.take()
        {
            let v = &m["result"];
            let hash = v["authToken"]
                .as_str()
                .map(|v| format!("{:x}", Sha256::digest(v.as_bytes())));
            let ok = v.is_object()
                && v["authMethod"].as_str() == check.mode.as_deref()
                && hash == check.hash
                && (check.mode.is_some() || v["requiresOpenaiAuth"] == true);
            let _ = check.done.send(ok);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn next(socket: &mut Socket) -> Value {
        read(socket).unwrap().unwrap()
    }

    // A read can be queued just as an account check starts. Waiting only for
    // its result would deadlock the very renewal that unblocks the check.
    #[test]
    fn handles_a_refresh_while_verifying_the_desktop_even_with_the_same_id() {
        let (client, server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (checks, rx) = mpsc::sync_channel(1);
        let (tx, requests) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || serve(client, rx, tx));
        let mut ws = tungstenite::accept(server).unwrap();
        let init = next(&mut ws);
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["capabilities"]["experimentalApi"], true);
        send(&mut ws, json!({"id":init["id"],"result":{}})).unwrap();
        assert_eq!(next(&mut ws)["method"], "initialized");
        let status = json!({"authToken":"fresh", "authMethod":"chatgptAuthTokens"});
        for (token, expected) in [("fresh", true), ("other", false)] {
            let (done, result) = mpsc::sync_channel(1);
            checks
                .send(Check {
                    mode: Some("chatgptAuthTokens".to_owned()),
                    hash: Some(format!("{:x}", Sha256::digest(token.as_bytes()))),
                    done,
                })
                .unwrap();
            let request = next(&mut ws);
            assert_eq!(request["method"], "getAuthStatus");
            assert_eq!(request["params"]["refreshToken"], false);
            if expected {
                send(
                    &mut ws,
                    json!({"id":request["id"],"method":REFRESH,
                   "params":{"reason":"unauthorized","previousAccountId":"a"}}),
                )
                .unwrap();
                let refresh = requests.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_eq!(refresh.workspace, "a");
                refresh
                    .reply
                    .send(Some(json!({"accessToken":"fresh","chatgptAccountId":"a"})))
                    .unwrap();
                let reply = next(&mut ws);
                assert_eq!(reply["id"], request["id"]);
                assert_eq!(reply["result"]["accessToken"], "fresh");
            }
            send(&mut ws, json!({"id":request["id"],"result":status})).unwrap();
            assert_eq!(
                result.recv_timeout(Duration::from_secs(2)).unwrap(),
                expected
            );
        }
        drop(checks);
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn a_refresh_is_scoped_to_one_request_and_one_workspace() {
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(answer(&json!({"reason":"other","previousAccountId":"a"}), &tx).is_none());
        assert!(answer(&json!({"reason":"unauthorized"}), &tx).is_none());
        assert!(rx.try_recv().is_err());
        let worker = std::thread::spawn(move || {
            answer(
                &json!({"reason":"unauthorized","previousAccountId":"a"}),
                &tx,
            )
        });
        let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        request
            .reply
            .send(Some(json!({"accessToken":"other","chatgptAccountId":"b"})))
            .unwrap();
        assert!(worker.join().unwrap().is_none());
        assert!(request.reply.try_send(None).is_err());
    }
}
