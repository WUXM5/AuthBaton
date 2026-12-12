//! Session-local receipts supplement the durable intent recorded by Accounts.
//! A window replacement must not lose a batch. A new connection must not replay it.
use super::{Duration, Instant, Result, Session, Value, json};
use crate::automation::{Task, valid_id};
use std::collections::HashSet;

pub(super) struct Batch {
    id: String,
    owner: String,
    target: String,
    tasks: Vec<Task>,
}

fn background(thread: &Value) -> bool {
    thread["ephemeral"] == true
        && (thread["threadSource"].is_null()
            || matches!(
                thread["threadSource"].as_str(),
                Some(
                    "ambient_suggestions"
                        | "ambient_suggestion_safety"
                        | "safety_recourse"
                        | "mcp_extension_host"
                        | "composer_predictions"
                        | "thread_title"
                        | "thread_description"
                        | "thread_summary"
                        | "commit_message"
                        | "commit_pull_request_message"
                        | "pull_request_message"
                        | "dictation_cleanup"
                        | "inline_edit"
                        | "scheduled_setup_advice"
                        | "ads_manager_performance_summary"
                )
            ))
}

const PROBE: &str = "task_probe_failed";
const CHANGED: &str = "tasks_changed";
const LOST: &str = "batch_unavailable";

impl Session {
    fn loaded(&mut self) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = Value::Null;
        for _ in 0..100 {
            let page = self.rpc("thread/loaded/list", json!({"cursor":cursor,"limit":100}))?;
            for id in page["data"].as_array().ok_or(PROBE)? {
                let id = id.as_str().filter(|s| valid_id(s)).ok_or(PROBE)?;
                if !seen.insert(id.to_owned()) {
                    return Err(PROBE);
                }
                ids.push(id.to_owned());
            }
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                return Ok(ids);
            }
            if !cursor.is_string() {
                return Err(PROBE);
            }
        }
        Err(PROBE)
    }
    fn thread(&mut self, id: &str) -> Result<Value> {
        let mut reply = self.rpc("thread/read", json!({"threadId":id,"includeTurns":false}))?;
        let thread = reply["thread"].take();
        if thread["id"].as_str() != Some(id) || !thread["status"]["type"].is_string() {
            return Err(PROBE);
        }
        Ok(thread)
    }
    fn last_turn(&mut self, id: &str) -> Result<Value> {
        let mut reply = self.rpc(
            "thread/turns/list",
            json!({"threadId":id,"limit":1,"sortDirection":"desc","itemsView":"notLoaded"}),
        )?;
        Ok(reply["data"]
            .as_array_mut()
            .ok_or(PROBE)?
            .first_mut()
            .map(Value::take)
            .unwrap_or_default())
    }
    fn running(&mut self, id: &str, thread: &Value) -> Result<bool> {
        if background(thread) {
            return Ok(false);
        }
        match thread["status"]["type"].as_str() {
            Some("idle" | "notLoaded") => Ok(false),
            Some("systemError") => Ok(self.last_turn(id)?["status"] == "inProgress"),
            Some("active") => Ok(true),
            _ => Err(PROBE),
        }
    }
    pub(super) fn busy(&mut self) -> Result<Vec<Value>> {
        let mut blockers = vec![];
        for id in self.loaded()? {
            let t = self.thread(&id)?;
            if !self.running(&id, &t)? {
                continue;
            }
            let name = t["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .or_else(|| t["preview"].as_str())
                .unwrap_or("")
                .chars()
                .take(40)
                .collect::<String>();
            blockers.push(json!({"id":id,"name":name,"status":t["status"]["type"],"flags":t["status"]["activeFlags"],"source":t["threadSource"]}));
            if blockers.len() == 3 {
                break;
            }
        }
        Ok(blockers)
    }
    fn plan(&mut self) -> Result<Vec<Task>> {
        let mut tasks = vec![];
        for id in self.loaded()? {
            let t = self.thread(&id)?;
            if !self.running(&id, &t)? {
                continue;
            }
            if !active(&t) {
                return Err("tasks_waiting");
            }
            let turn = self.last_turn(&id)?;
            if turn["status"] != "inProgress" || tasks.len() >= 256 {
                return Err(PROBE);
            }
            let turn_id = turn["id"].as_str().filter(|s| valid_id(s)).ok_or(PROBE)?;
            tasks.push(Task {
                thread_id: id,
                turn_id: turn_id.into(),
                resume_key: crate::platform::random_id().map_err(|_| PROBE)?,
                state: "planned".into(),
                resumed_turn_id: None,
            });
        }
        Ok(tasks)
    }
    fn check_task(&mut self, t: &Task) -> Result<(Value, Value)> {
        let thread = self.thread(&t.thread_id)?;
        let turn = self.last_turn(&t.thread_id)?;
        if turn["id"] != t.turn_id || background(&thread) {
            return Err(CHANGED);
        }
        Ok((thread, turn))
    }
    fn pause(&mut self, t: &mut Task) -> Result<()> {
        if t.state != "planned" {
            return Ok(());
        }
        let (thread, turn) = self.check_task(t)?;
        if thread["status"]["type"] == "idle" && turn["status"] != "inProgress" {
            t.state = "skipped".into();
            return Ok(());
        }
        if !active(&thread) || turn["status"] != "inProgress" {
            return Err(CHANGED);
        }
        t.state = "interrupt_sent".into();
        self.rpc(
            "turn/interrupt",
            json!({"threadId":t.thread_id,"turnId":t.turn_id}),
        )?;
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            let (thread, turn) = self.check_task(t)?;
            if thread["status"]["type"] == "idle" && turn["status"] != "inProgress" {
                t.state = if turn["status"] == "interrupted" {
                    "paused"
                } else {
                    "skipped"
                }
                .into();
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("pause_unconfirmed")
    }
    fn resume(&mut self, t: &mut Task) -> Result<()> {
        if t.state != "paused" {
            return Ok(());
        }
        let thread = self.thread(&t.thread_id)?;
        let turn = self.last_turn(&t.thread_id)?;
        if background(&thread)
            || turn["id"] != t.turn_id
            || thread["status"]["type"] != "idle"
            || turn["status"] != "interrupted"
        {
            t.state = "skipped".into();
            return Ok(());
        }
        t.state = "resume_sent".into();
        let response=self.rpc("turn/start",json!({
            "threadId":t.thread_id,"clientUserMessageId":t.resume_key,
            "input":[{"type":"text","text":"AuthBaton 已按你启用的低额度策略暂停本轮并切换账号。请保留此会话的原目标、约束和权限，先核对中断前工具操作的实际结果，避免重复已完成的操作，然后继续尚未完成的任务。"}]
        }))?;
        let next = response["turn"]["id"]
            .as_str()
            .filter(|id| valid_id(id) && *id != t.turn_id)
            .ok_or("resume_unconfirmed")?;
        t.resumed_turn_id = Some(next.into());
        t.state = "resumed".into();
        Ok(())
    }
    pub(super) fn automatic(&mut self, operation: &str, p: &Value) -> Result<Value> {
        let id = p["batchId"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or("invalid_batch")?;
        if p["instance"] != self.instance {
            return Err(LOST);
        }
        if operation == "auto_cancel" {
            if self.batch.as_ref().is_some_and(|b| b.id != id) {
                return Err(LOST);
            }
            self.batch = None;
            return Ok(json!({"ok":true,"cancelled":true,"instance":self.instance}));
        }
        if operation == "auto_prepare" {
            let owner = p["owner"].as_str().ok_or("invalid_batch")?;
            let target = p["targetOwner"].as_str().ok_or("invalid_batch")?;
            if self
                .batch
                .as_ref()
                .is_some_and(|b| b.id == p["retireBatch"])
            {
                self.batch = None
            }
            if let Some(b) = &self.batch {
                if b.id != id || b.owner != owner || b.target != target {
                    return Err("batch_busy");
                }
            } else {
                self.identity(owner)?;
                let tasks = self.plan()?;
                self.identity(owner)?;
                self.batch = Some(Batch {
                    id: id.into(),
                    owner: owner.into(),
                    target: target.into(),
                    tasks,
                });
            }
        }
        let mut batch = self.batch.take().ok_or(LOST)?;
        let result = (|| {
            if batch.id != id {
                return Err(LOST);
            }
            let expected = if operation == "auto_resume" {
                &batch.target
            } else {
                &batch.owner
            };
            self.identity(expected)?;
            match operation {
                "auto_prepare" => {}
                "auto_pause" | "auto_resume" => {
                    let task = batch
                        .tasks
                        .iter_mut()
                        .find(|t| p["threadId"] == t.thread_id)
                        .ok_or("invalid_batch")?;
                    if operation == "auto_pause" {
                        self.pause(task)?
                    } else {
                        self.resume(task)?
                    }
                }
                "auto_verify" => {
                    for task in &batch.tasks {
                        if !matches!(task.state.as_str(), "paused" | "skipped") {
                            return Err("pause_unconfirmed");
                        }
                        let (thread, turn) = self.check_task(task)?;
                        if thread["status"]["type"] != "idle"
                            || (task.state == "paused" && turn["status"] != "interrupted")
                        {
                            return Err(CHANGED);
                        }
                    }
                    if !self.busy()?.is_empty() {
                        return Err("tasks_active");
                    }
                }
                _ => return Err("invalid_batch"),
            }
            let mut v = self.identity(expected)?;
            v["tasks"] = json!(batch.tasks);
            Ok(v)
        })();
        // Retain sent states even when the server never confirms the command.
        self.batch = Some(batch);
        result
    }
}

fn active(t: &Value) -> bool {
    t["status"]["type"] == "active"
        && t["status"]["activeFlags"]
            .as_array()
            .is_some_and(Vec::is_empty)
}
