use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::{Arc, Mutex};

fn token(name: &str) -> String {
    let claims =
        json!({"https://api.openai.com/auth":{"chatgpt_user_id":name,"chatgpt_account_id":name}});
    format!(
        "synthetic.{}.test",
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}
fn switch() -> Value {
    json!({"previousOwner":"codex:a:a","owner":"codex:b:b","auth":{"accessToken":token("b"),"chatgptAccountId":"b","chatgptPlanType":"pro"}})
}
fn thread(id: &str, kind: &str, turn: &str) -> Value {
    json!({"id":id,"status":{"type":kind,"activeFlags":[]},"turn":{"id":format!("turn-{id}"),"status":turn}})
}
fn active(id: &str) -> Value {
    thread(id, "active", "inProgress")
}

struct Server {
    notify: Vec<Value>,
    owner: &'static str,
    threads: Vec<Value>,
    requests: Vec<String>,
    refuse: Option<&'static str>,
    authorize: bool,
    duplicate: bool,
    refresh: bool,
    ack_only: bool,
}
impl Server {
    fn request(&mut self, socket: &mut Socket, m: Value) {
        let id = &m["id"];
        let method = m["method"].as_str().unwrap();
        if method == "initialized" {
            return;
        }
        self.requests.push(method.into());
        if self.refuse == Some(method) {
            send(
                socket,
                json!({"id":id,"error":{"code":-1,"message":"synthetic-private-detail"}}),
            )
            .unwrap();
            return;
        }
        let p = &m["params"];
        let result = match method {
            "initialize" => {
                assert_eq!(p["capabilities"]["experimentalApi"], true);
                json!({})
            }
            "getAuthStatus" => {
                assert_eq!(p["refreshToken"], false);
                for params in self.notify.drain(..) {
                    send(
                        socket,
                        json!({"method":"account/rateLimits/updated","params":params}),
                    )
                    .unwrap();
                }
                if self.owner.is_empty() {
                    json!({"authMethod":null,"requiresOpenaiAuth":true})
                } else {
                    json!({"authMethod":"chatgptAuthTokens","authToken":token(self.owner)})
                }
            }
            "account/read" => json!({"account":{"type":"chatgpt"}}),
            "thread/loaded/list" => {
                if self.duplicate {
                    json!({"data":["dup","dup"]})
                } else {
                    json!({"data":self.threads.iter().map(|t|&t["id"]).collect::<Vec<_>>()})
                }
            }
            "account/login/start" => {
                assert_eq!(p["type"], "chatgptAuthTokens");
                assert!(p.get("refreshToken").is_none());
                if self.refresh {
                    // The inbound request and the pending outbound RPC can have identical IDs.
                    send(socket,json!({"id":id,"method":REFRESH,"params":{"reason":"unauthorized","previousAccountId":"b"}})).unwrap();
                    let answer = read(socket).unwrap().unwrap();
                    assert_eq!(answer["id"], *id);
                    assert_eq!(answer["result"]["chatgptAccountId"], "b");
                }
                if self.authorize {
                    self.owner = "b"
                }
                let ok = !self.ack_only;
                send(socket,json!({"method":"account/login/completed","params":{"loginId":null,"success":ok}})).unwrap();
                send(
                    socket,
                    json!({"method":"account/updated","params":{"authMode":"chatgptAuthTokens"}}),
                )
                .unwrap();
                json!({"type":"chatgptAuthTokens"})
            }
            _ => {
                let t = self
                    .threads
                    .iter_mut()
                    .find(|t| t["id"] == p["threadId"])
                    .unwrap();
                match method {
                    "thread/read" => json!({"thread":t}),
                    "thread/turns/list" => json!({"data":[t["turn"]]}),
                    "turn/interrupt" => {
                        assert_eq!(t["turn"]["id"], p["turnId"]);
                        t["status"]["type"] = json!("idle");
                        t["turn"]["status"] = json!("interrupted");
                        json!({})
                    }
                    "turn/start" => {
                        assert_eq!(t["turn"]["status"], "interrupted");
                        assert!(crate::automation::valid_id(
                            p["clientUserMessageId"].as_str().unwrap()
                        ));
                        t["turn"] = json!({"id":"resumed-turn","status":"inProgress"});
                        t["status"]["type"] = json!("active");
                        json!({"turn":t["turn"]})
                    }
                    other => panic!("unexpected method {other}"),
                }
            }
        };
        send(socket, json!({"id":id,"result":result})).unwrap();
    }
}

struct Fixture {
    jobs: SyncSender<Job>,
    server: Arc<Mutex<Server>>,
    refresh: Receiver<Request>,
    instance: String,
}
impl Fixture {
    fn new(threads: Vec<Value>) -> Self {
        let (client, server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (jobs, rx) = mpsc::sync_channel(1);
        let (tx, refresh) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = serve(client, rx, tx);
        });
        let state = Arc::new(Mutex::new(Server {
            notify: vec![],
            owner: "a",
            threads,
            refuse: None,
            requests: vec![],
            authorize: true,
            duplicate: false,
            refresh: false,
            ack_only: false,
        }));
        let shared = state.clone();
        std::thread::spawn(move || {
            let mut ws = tungstenite::accept(server).unwrap();
            while let Ok(Some(m)) = read(&mut ws) {
                shared.lock().unwrap().request(&mut ws, m)
            }
        });
        let mut f = Self {
            jobs,
            server: state,
            refresh,
            instance: String::new(),
        };
        f.instance = f.call("poll", Value::Null)["instance"]
            .as_str()
            .unwrap()
            .into();
        f
    }
    fn start(&self, operation: &'static str, params: Value) -> Receiver<Value> {
        let (done, result) = mpsc::sync_channel(1);
        self.jobs
            .send(Job {
                operation,
                params,
                done,
                deadline: Instant::now() + Duration::from_secs(4),
            })
            .unwrap();
        result
    }
    fn call(&self, op: &'static str, params: Value) -> Value {
        self.start(op, params)
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
    }
    fn auto(&self, op: &'static str, id: &str) -> Value {
        self.call(op,json!({"owner":"codex:a:a","targetOwner":"codex:b:b","threadId":id,"batchId":"batch","instance":self.instance}))
    }
    fn count(&self, method: &str) -> usize {
        self.server
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|s| s.as_str() == method)
            .count()
    }
}

#[test]
fn renewal_during_login_has_its_own_reply_and_does_not_expose_tokens() {
    let f = Fixture::new(vec![]);
    f.server.lock().unwrap().refresh = true;
    let response = f.start("apply", switch());
    let request = f.refresh.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(request.workspace, "b");
    request
        .reply
        .send(Some(
            json!({"accessToken":token("b"),"chatgptAccountId":"b"}),
        ))
        .unwrap();
    let login = response.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(login["confirmed"], true);
    assert_eq!(login["boundOwner"], "codex:b:b");
    assert!(!login.to_string().contains("synthetic."));
    assert_eq!(f.call("apply", switch())["confirmed"], true);
    assert_eq!(f.count("account/login/start"), 1);
}

#[test]
fn invalid_or_wrong_workspace_refresh_cannot_receive_credentials() {
    let (tx, rx) = mpsc::sync_channel(1);
    for p in [
        json!({"reason":"other","previousAccountId":"a"}),
        json!({"reason":"unauthorized"}),
    ] {
        assert!(answer(&p, &tx).is_none());
    }
    assert!(rx.try_recv().is_err());
    let worker = std::thread::spawn(move || {
        answer(
            &json!({"reason":"unauthorized","previousAccountId":"a"}),
            &tx,
        )
    });
    let r = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    r.reply
        .send(Some(
            json!({"chatgptAccountId":"b","accessToken":"private"}),
        ))
        .unwrap();
    assert!(worker.join().unwrap().is_none());
    assert!(r.reply.try_send(None).is_err());
}

#[test]
fn a_login_ack_is_insufficient_and_unknown_errors_are_redacted() {
    let f = Fixture::new(vec![]);
    f.server.lock().unwrap().authorize = false;
    assert_eq!(f.call("apply", switch())["code"], "identity_changed");
    f.server.lock().unwrap().ack_only = true;
    assert_eq!(f.call("apply", switch())["code"], "login_unconfirmed");
    f.server.lock().unwrap().refuse = Some("getAuthStatus");
    assert_eq!(f.call("poll", Value::Null), failure("rpc_failed"));
}

#[test]
fn signed_out_is_reported_and_unrelated_owners_and_mislabelled_tokens_are_refused() {
    let f = Fixture::new(vec![]);
    let mut p = switch();
    p["auth"]["accessToken"] = json!(token("a"));
    assert_eq!(f.call("apply", p)["code"], "identity_mismatch");
    f.server.lock().unwrap().owner = "unrelated";
    assert_eq!(f.call("apply", switch())["code"], "identity_changed");
    assert_eq!(f.count("account/login/start"), 0);
    f.server.lock().unwrap().owner = "";
    assert_eq!(f.call("preflight", Value::Null)["signedOut"], true);
    assert_eq!(f.call("apply", switch())["confirmed"], true);
}

#[test]
fn a_sign_out_between_takeover_preflight_and_login_is_never_reversed() {
    let f = Fixture::new(vec![]);
    let mut p = switch();
    p["currentOnly"] = json!(true);
    p["previousOwner"] = p["owner"].clone();
    f.server.lock().unwrap().owner = "";
    assert_eq!(f.call("apply", p.clone())["code"], "identity_changed");
    f.server.lock().unwrap().owner = "a";
    assert_eq!(f.call("apply", p)["code"], "identity_changed");
    assert_eq!(f.count("account/login/start"), 0);
}

#[test]
fn preflight_rechecks_real_tasks_at_apply_and_ignores_only_known_background_threads() {
    let mut bg = active("prediction");
    bg["ephemeral"] = json!(true);
    bg["threadSource"] = json!("composer_predictions");
    let f = Fixture::new(vec![bg, thread("failed", "systemError", "failed")]);
    assert_eq!(f.call("preflight", Value::Null)["ok"], true);
    let mut side = active("side");
    side["ephemeral"] = json!(true);
    side["threadSource"] = json!("user");
    f.server.lock().unwrap().threads.push(side);
    let value = f.call("apply", switch());
    assert_eq!(value["code"], "tasks_active");
    assert_eq!(value["tasks"][0]["id"], "side");
    assert_eq!(f.count("account/login/start"), 0);
    f.server.lock().unwrap().duplicate = true;
    assert_eq!(
        f.call("preflight", Value::Null)["code"],
        "task_probe_failed"
    );
}

#[test]
fn active_approval_stops_auto_switch_before_any_interrupt() {
    let mut t = active("wait");
    t["status"]["activeFlags"] = json!(["waitingOnApproval"]);
    let f = Fixture::new(vec![active("other"), t]);
    assert_eq!(f.auto("auto_prepare", "")["code"], "tasks_waiting");
    assert_eq!(f.count("turn/interrupt"), 0);
}

#[test]
fn two_sessions_move_once_and_only_previously_running_turns_resume() {
    let f = Fixture::new(vec![
        active("first"),
        active("second"),
        thread("manual", "idle", "interrupted"),
        thread("done", "idle", "completed"),
    ]);
    let prepared = f.auto("auto_prepare", "");
    assert_eq!(prepared["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(f.auto("auto_prepare", "")["tasks"], prepared["tasks"]);
    assert_eq!(f.auto("auto_verify", "")["code"], "pause_unconfirmed");
    for id in ["first", "second"] {
        assert_eq!(f.auto("auto_pause", id)["ok"], true);
        assert_eq!(f.auto("auto_pause", id)["ok"], true);
    }
    assert_eq!(f.count("turn/interrupt"), 2);
    assert_eq!(f.auto("auto_verify", "")["owner"], "codex:a:a");
    assert_eq!(f.auto("auto_resume", "first")["code"], "identity_changed");
    assert_eq!(f.call("apply", switch())["confirmed"], true);
    for id in ["first", "second"] {
        assert_eq!(f.auto("auto_resume", id)["ok"], true);
        assert_eq!(f.auto("auto_resume", id)["ok"], true);
    }
    assert_eq!(f.count("turn/start"), 2);
    assert_eq!(f.auto("auto_cancel", "")["cancelled"], true);
    assert_eq!(f.auto("auto_resume", "first")["code"], "batch_unavailable");
}

#[test]
fn a_user_who_continues_first_wins_and_completed_tasks_are_skipped() {
    let f = Fixture::new(vec![active("manual"), active("completed")]);
    assert_eq!(f.auto("auto_prepare", "")["ok"], true);
    f.server.lock().unwrap().threads[1] = thread("completed", "idle", "completed");
    assert_eq!(
        f.auto("auto_pause", "completed")["tasks"][1]["state"],
        "skipped"
    );
    assert_eq!(
        f.auto("auto_pause", "manual")["tasks"][0]["state"],
        "paused"
    );
    assert_eq!(f.auto("auto_verify", "")["ok"], true);
    assert_eq!(f.call("apply", switch())["confirmed"], true);
    f.server.lock().unwrap().threads[0]["turn"]["id"] = json!("user-continued");
    assert_eq!(
        f.auto("auto_resume", "manual")["tasks"][0]["state"],
        "skipped"
    );
    assert_eq!(f.count("turn/interrupt"), 1);
    assert_eq!(f.count("turn/start"), 0);
}

#[test]
fn uncertain_pause_and_resume_are_never_replayed() {
    for method in ["turn/interrupt", "turn/start"] {
        let f = Fixture::new(vec![active("topic")]);
        assert_eq!(f.auto("auto_prepare", "")["ok"], true);
        let (op, intent) = if method == "turn/start" {
            assert_eq!(f.auto("auto_pause", "topic")["ok"], true);
            assert_eq!(f.auto("auto_verify", "")["ok"], true);
            assert_eq!(f.call("apply", switch())["confirmed"], true);
            ("auto_resume", "resume_sent")
        } else {
            ("auto_pause", "interrupt_sent")
        };
        f.server.lock().unwrap().refuse = Some(method);
        assert_eq!(f.auto(op, "topic")["code"], "rpc_failed");
        f.server.lock().unwrap().refuse = None;
        assert_eq!(f.auto(op, "topic")["tasks"][0]["state"], intent);
        assert_eq!(f.count(method), 1);
    }
}

#[test]
fn connection_identity_and_batch_id_are_both_required() {
    let f = Fixture::new(vec![active("topic")]);
    assert_eq!(f.auto("auto_prepare", "")["ok"], true);
    let params = json!({"instance":"replaced","batchId":"batch","threadId":"topic"});
    assert_eq!(f.call("auto_pause", params)["code"], "batch_unavailable");
    let wrong = json!({"instance":f.instance,"batchId":"different","threadId":"topic"});
    assert_eq!(f.call("auto_cancel", wrong)["code"], "batch_unavailable");
    assert_eq!(f.count("turn/interrupt"), 0);
    f.server.lock().unwrap().threads[0]["turn"]["id"] = json!("changed");
    assert_eq!(f.auto("auto_pause", "topic")["code"], "tasks_changed");
    assert_eq!(f.count("turn/interrupt"), 0);
}

#[test]
fn credit_only_desktop_updates_keep_their_owner_and_ignore_other_limits() {
    let f = Fixture::new(vec![]);
    f.server.lock().unwrap().notify = vec![
        json!({"rateLimits":{"limitId":"codex","credits":{"hasCredits":true,
            "unlimited":false,"balance":"5.2500","extra":"never-forward"}}}),
        json!({"rateLimits":{"limitId":"review","credits":{"hasCredits":false,"unlimited":false}}}),
        json!({"rateLimits":{"limitId":"codex","credits":null,"spendControlReached":false}}),
    ];
    let value = f.call("poll", Value::Null);
    assert!(!value.to_string().contains("never-forward"));
    let credits: crate::quota::CreditReadings =
        serde_json::from_value(value["creditObservation"].clone()).unwrap();
    let status = credits.status(crate::status::now()).unwrap();
    assert_eq!(json!(status)["balance"], "5.25");
    assert!(value["usageObservation"].is_null());
    f.server.lock().unwrap().owner = "b";
    assert!(f.call("poll", Value::Null)["creditObservation"]["funds"].is_null());
}

#[test]
fn quota_uses_only_current_valid_codex_windows() {
    let usage = |owner: &str, params: &Value, now| usage(owner, codex_bucket(params)?, now);
    let mut p = json!({"rateLimitsByLimitId":{"codex":{"limitId":"codex","primary":{"usedPercent":30,"resetsAt":250},"secondary":{"usedPercent":97,"resetsAt":350}}}});
    let v = usage("a", &p, 100).unwrap();
    assert_eq!(v["remaining"], 3.0);
    assert_eq!(v["expires_at"], 250);
    assert_eq!(v["owner"], "a");
    assert!(usage("a", &p, 250).is_none());
    p["rateLimitsByLimitId"]["codex"]["primary"]["usedPercent"] = json!(101);
    assert!(usage("a", &p, 100).is_none());
    assert!(
        usage(
            "a",
            &json!({"rateLimits":{"limitId":"review","primary":{"usedPercent":99,"resetsAt":250}}}),
            100
        )
        .is_none()
    );
}

#[test]
fn task_that_begins_after_verify_blocks_the_actual_login() {
    let f = Fixture::new(vec![]);
    assert_eq!(f.auto("auto_prepare", "")["tasks"], json!([]));
    assert_eq!(f.auto("auto_verify", "")["ok"], true);
    f.server.lock().unwrap().threads.push(active("late"));
    assert_eq!(f.call("apply", switch())["code"], "tasks_active");
    assert_eq!(f.count("account/login/start"), 0);
}
