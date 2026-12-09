//! Live steps against the real desktop, run by hand: a Runtime on a throwaway root with the real
//! keychain item, the running desktop's language server and private copies of it. The vault items
//! it adds are real (`antigravity-<id>`); the `cleanup` step deletes them.
//!
//! AUTHMANAGER_LIVE_AG_ROOT=<private dir> AUTHMANAGER_LIVE_AG_STEPS='[{"action":"import"},{"settle":60},
//! {"snapshot":true}]' cargo test --offline antigravity::live_tests -- --ignored --nocapture
//!
//! Steps: `{"seed":"<auth.json>"}` keeps a sign-in as signing in would; `{"action":..}` sends one
//! window command (`account` may be an email); `{"settle":secs}` ticks until idle; `{"snapshot":true}`;
//! `{"who":true}` prints the desktop's account; `{"raw":email}` its quota as Google sends it;
//! `{"converse":email,"prompt"?:..}` one conversation in a private server and how the quota moves;
//! `{"probe":email}` what a private server answers after taking it; `{"cleanup":true}`;
//! `{"share":"<account id>","hold":secs}` one saved sign-in in three private servers at once (each
//! renews it on its own), then checked every five minutes for `hold` seconds: what personal cloud
//! sync relies on. It reads that account's Vault item from the service's real state and writes nothing.
//! `{"signout":secs}` what 移除 does to the account the desktop is signed in with: the shared sign-in
//! deleted and the desktop told (`sign_out`), what the desktop says for `secs`, then the sign-in it
//! had written back, kept in memory only, and the desktop on it again.
//! Nothing prints a credential.
use super::*;
use crate::status::now;

#[test]
#[ignore = "real keychain and desktop; run by hand"]
fn live_steps() {
    let Some(root) = std::env::var_os("AUTHMANAGER_LIVE_AG_ROOT") else {
        eprintln!("skipped: set AUTHMANAGER_LIVE_AG_ROOT and AUTHMANAGER_LIVE_AG_STEPS");
        return;
    };
    let root = PathBuf::from(root);
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    assert!(
        !root.starts_with(home.join("Library/Application Support/AuthManager")),
        "never the service's own folder"
    );
    platform::private_dir(&root).unwrap();
    let steps: Vec<Value> =
        serde_json::from_str(&std::env::var("AUTHMANAGER_LIVE_AG_STEPS").unwrap()).unwrap();
    let platform = Platform {
        // The pinned helper that owns the vault items, so reading them never prompts.
        helper: home.join("Library/Application Support/AuthManager/credential-store-v1"),
        recovery_wait: None,
        fixture_keychain: false,
    };
    let mut runtime = Runtime::start(&root, &home, platform);
    let shared = runtime.shared.clone().expect("the Antigravity file reads");
    settle(&mut runtime, 30);
    for step in steps {
        println!("STEP {step}");
        if let Some(path) = step["seed"].as_str() {
            let credential = login::decode(&std::fs::read(path).unwrap()).unwrap();
            let email = login::email(&credential).unwrap();
            println!("SEED {:?}", upsert(&shared, &email, &credential, now()));
        } else if let Some(action) = step["action"].as_str() {
            let account = step["account"].as_str().map(|a| {
                let state = shared.state.lock().unwrap();
                state.by_email(a).map_or(a.to_string(), |x| x.id.clone())
            });
            let ids: Option<Vec<String>> = step
                .get("ids")
                .map(|v| serde_json::from_value(v.clone()).unwrap());
            let result = runtime.command(
                Command {
                    action,
                    account: account.as_deref(),
                    label: step["label"].as_str(),
                    enabled: step["enabled"].as_bool(),
                    auto: step["auto"].as_bool(),
                    hour: step["hour"].as_u64().map(|h| h as u8),
                    ids: ids.as_deref(),
                    rule: step
                        .get("rule")
                        .map(|v| serde_json::from_value(v.clone()).unwrap()),
                    reset_id: step["reset_id"].as_str(),
                    drag: step["drag"].as_bool().unwrap_or(false),
                    confirm: step["confirm"].as_bool().unwrap_or(false),
                },
                now(),
            );
            println!("COMMAND {result:?}");
        } else if let Some(secs) = step["settle"].as_u64() {
            settle(&mut runtime, secs);
        } else if step["snapshot"] == true {
            println!("SNAPSHOT {}", runtime.snapshot(now()));
        } else if step["who"] == true {
            let who = shared
                .system
                .desktop()
                .ok_or("desktop not running")
                .and_then(|at| email_of(&*shared.system, &at));
            println!("WHO {who:?}");
        } else if let Some(who) = step["converse"].as_str() {
            let prompt = step["prompt"].as_str().unwrap_or(WARM_PROMPT);
            converse(
                &shared,
                who,
                step["group"].as_str().unwrap_or("gemini"),
                prompt,
            );
        } else if let Some(who) = step["raw"].as_str() {
            let id = shared
                .state
                .lock()
                .unwrap()
                .by_email(who)
                .unwrap()
                .id
                .clone();
            let (email, given) = credential(&shared, &id).unwrap();
            let mut server = shared.system.isolate(Some(&given)).unwrap();
            take(&*shared.system, &mut *server, &email, &given).unwrap();
            let raw = shared.system.call(
                &server.endpoint(),
                "RetrieveUserQuotaSummary",
                &json!({"forceRefresh": true}),
                SHORT,
            );
            println!("RAW {raw:?}");
            keep_renewed(&shared, &*server, &id, &given);
        } else if let Some(who) = step["probe"].as_str() {
            probe(&shared, who);
        } else if let Some(secs) = step["signout"].as_u64() {
            signout(&shared, secs);
        } else if let Some(id) = step["share"].as_str() {
            share(&shared, id, step["hold"].as_u64().unwrap_or(0));
        } else if step["cleanup"] == true {
            let state = shared.state.lock().unwrap().clone();
            for account in &state.accounts {
                println!(
                    "CLEANUP {} {:?}",
                    account.email,
                    shared.system.vault_delete(&account.vault_key())
                );
            }
            let _ = std::fs::remove_file(store::path(&root));
        }
    }
    runtime.stop();
}

/// The desktop signed out as 移除 does it, watched for `secs`, then given back the sign-in it had.
fn signout(shared: &Shared, secs: u64) {
    let system = &*shared.system;
    let at = system.desktop().expect("the desktop runs");
    assert!(
        !system.agy_running(),
        "agy runs: it would write its sign-in back"
    );
    let had = system
        .read_login()
        .unwrap()
        .expect("the desktop is signed in");
    let email = login::email(&login::decode(&had).unwrap()).unwrap();
    println!("SIGNOUT before {:?}", email_of(system, &at));
    println!("SIGNOUT sign_out {:?}", sign_out(shared));
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed() < Duration::from_secs(secs) {
        let has = system.call(&at, "HasAuthToken", &json!({}), SHORT);
        let said = format!(
            "has {has:?} user {:?} keychain {}",
            email_of(system, &at),
            if system.read_login().ok().flatten().is_some() {
                "back"
            } else {
                "empty"
            }
        );
        if said != last {
            println!("SIGNOUT {:>5.1}s {said}", started.elapsed().as_secs_f32());
            last = said;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    system.write_login(&had).unwrap();
    let _ = system.call(&at, "HasAuthToken", &json!({}), SHORT);
    println!("SIGNOUT restored {:?}", wait_for(system, &at, &email, TAKE));
}

/// One conversation (the warm-up prompt unless `prompt`) on `group` in a private server signed in
/// as `email`, and how the group's windows move: what a warm-up costs.
fn converse(shared: &Shared, email: &str, group: &str, prompt: &str) {
    let system = &*shared.system;
    let id = shared
        .state
        .lock()
        .unwrap()
        .by_email(email)
        .unwrap()
        .id
        .clone();
    let (email, given) = credential(shared, &id).unwrap();
    let mut server = system.isolate(Some(&given)).unwrap();
    take(system, &mut *server, &email, &given).unwrap();
    let at = server.endpoint();
    let status = system
        .call(&at, "GetUserStatus", &json!({}), SHORT)
        .unwrap();
    let raw = system
        .call(
            &at,
            "RetrieveUserQuotaSummary",
            &json!({"forceRefresh": true}),
            SHORT,
        )
        .unwrap();
    println!("CONVERSE raw {raw}");
    let before = summary::parse(&raw).unwrap().group(group).unwrap().clone();
    let model = model_for(&status, &before).unwrap();
    println!("CONVERSE model {model} before {}", json!(before.windows));
    let started = Instant::now();
    println!("CONVERSE sent {:?}", server.converse(&model, prompt));
    let mut last = before.windows.clone();
    let mut seen = String::new();
    while started.elapsed() < Duration::from_secs(150) {
        std::thread::sleep(Duration::from_secs(3));
        if let Ok(all) = system.call(&at, "GetAllCascadeTrajectories", &json!({}), SHORT) {
            let runs: Vec<String> = all["trajectorySummaries"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.values())
                .map(|s| format!("{} steps {} {}", s["status"], s["stepCount"], s["summary"]))
                .collect();
            let text = runs.join("; ");
            if text != seen {
                println!(
                    "CONVERSE {:>5.1}s runs {text}",
                    started.elapsed().as_secs_f32()
                );
                seen = text;
            }
        }
        if let Ok(now) = quota_call(system, &at)
            && let Some(g) = now.group(group)
            && g.windows != last
        {
            last = g.windows.clone();
            println!(
                "CONVERSE {:>5.1}s {}",
                started.elapsed().as_secs_f32(),
                json!(last)
            );
        }
    }
    keep_renewed(shared, &*server, &id, &given);
}

/// A private server given one account's sign-in: what it answers over a minute and a half.
fn probe(shared: &Shared, email: &str) {
    let id = shared
        .state
        .lock()
        .unwrap()
        .by_email(email)
        .unwrap()
        .id
        .clone();
    let (_, given) = credential(shared, &id).unwrap();
    let started = Instant::now();
    let mut server = shared.system.isolate(Some(&given)).unwrap();
    let at = server.endpoint();
    println!("PROBE started in {:?}", started.elapsed());
    server.put(&given).unwrap();
    let has = shared.system.call(&at, "HasAuthToken", &json!({}), SHORT);
    println!("PROBE HasAuthToken {:?}", has);
    for _ in 0..30 {
        let who = email_of(&*shared.system, &at);
        let auth = shared
            .system
            .call(&at, "GetAuthStatus", &json!({}), SHORT)
            .map(|v| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()));
        println!(
            "PROBE {:>5.1}s who {who:?} auth {auth:?}",
            started.elapsed().as_secs_f32()
        );
        if who.as_deref() == Ok(email) {
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    let saved = server.saved().ok().flatten();
    println!(
        "PROBE saved access {:?} expiry {:?} same refresh {}",
        saved
            .as_ref()
            .and_then(|s| s.pointer("/token/access_token")?.as_str().map(str::len)),
        saved
            .as_ref()
            .and_then(|s| s.pointer("/token/expiry")?.as_str().map(str::to_string)),
        saved.as_ref().and_then(login::refresh_token) == login::refresh_token(&given)
    );
}

/// One saved sign-in, its access made stale, given to three private servers one after another: each
/// renews from the same refresh token. Then whether each still reads quota after the others renewed,
/// and every five minutes for `hold` seconds while each renews again on its own (about hourly).
/// Prints only flags and short hashes; writes nothing back.
fn share(shared: &Shared, id: &str, hold: u64) {
    let given = shared
        .system
        .vault_read(&store::vault_key(id))
        .unwrap()
        .filter(|c| login::refresh_token(c).is_some())
        .expect("a saved sign-in with a refresh token");
    let email = login::email(&given).unwrap();
    let refresh = login::refresh_token(&given).map(str::to_string);
    let mut stale = given.clone();
    stale["token"]["access_token"] = json!("stale-for-share-test");
    stale["token"]["expiry"] = json!("2000-01-01T00:00:00Z");
    let short = |v: &Value| -> String {
        v.pointer("/token/access_token")
            .and_then(Value::as_str)
            .map(|a| format!("{:x}", Sha256::digest(a.as_bytes()))[..8].to_string())
            .unwrap_or_default()
    };
    let started = Instant::now();
    let report = |label: &str, server: &dyn Isolated| {
        let saved = server.saved().ok().flatten().unwrap_or(Value::Null);
        let quota = quota_call(&*shared.system, &server.endpoint());
        let who = email_of(&*shared.system, &server.endpoint());
        println!(
            "SHARE {:>6.0}s {label} quota {} who-ok {} access {} same-refresh {} expiry {:?}",
            started.elapsed().as_secs_f32(),
            match &quota {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("err {e}"),
            },
            who.as_deref() == Ok(email.as_str()),
            short(&saved),
            login::refresh_token(&saved).map(str::to_string) == refresh,
            saved.pointer("/token/expiry").and_then(Value::as_str),
        );
    };
    let mut servers: Vec<(&str, Box<dyn Isolated>)> = Vec::new();
    for label in ["A", "B", "C"] {
        let mut server = shared.system.isolate(Some(&stale)).unwrap();
        let took = take(&*shared.system, &mut *server, &email, &stale);
        println!("SHARE {label} took {took:?}");
        servers.push((label, server));
        for (label, server) in &servers {
            report(label, &**server);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(hold);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(300).min(deadline - Instant::now()));
        for (label, server) in &servers {
            report(label, &**server);
        }
    }
    println!("SHARE done");
}

/// Ticks until nothing runs, nothing is pending and no sign-in waits, or `secs` pass.
fn settle(runtime: &mut Runtime, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    std::thread::sleep(Duration::from_millis(200));
    loop {
        runtime.tick(now(), || {
            habit::learn(&habit::Activity::default(), habit::day_of(now()).0)
        });
        std::thread::sleep(Duration::from_millis(200));
        let idle = [&runtime.look, &runtime.work, &runtime.login]
            .iter()
            .all(|slot| slot.as_ref().is_none_or(JoinHandle::is_finished));
        if idle && runtime.pending.is_none() && runtime.work.is_none() && runtime.login.is_none() {
            return;
        }
        if Instant::now() >= deadline {
            println!("SETTLE still busy after {secs}s");
            return;
        }
    }
}
