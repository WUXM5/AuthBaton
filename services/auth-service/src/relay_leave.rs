//! Explicit relay removal. The service decides both who can take over and whether leaving
//! would interrupt work. No login is deleted, no reset is spent and no order hold is started.
use super::automation_accounts::BatchPurpose;
use super::*;
use crate::automation::{Config, Job, LeaveProbe};
use std::collections::HashSet;

const CHANGED: &str = "账号或队列已变化，请重新移出";
const UNKNOWN: &str = "无法确认当前对话状态，账号仍在队列里。请稍后重试";

fn reply(state: &str) -> Value {
    json!({"relay_leave":{"state":state}})
}

fn checking(token: &str) -> Value {
    json!({"relay_leave":{"state":"checking","token":token}})
}

impl Accounts {
    fn relay_current(&self, provider: &str) -> Option<&Account> {
        self.signed_in(provider).or_else(|| {
            if provider != "claude" || !self.claude_desktop.code_relay_enabled() {
                return None;
            }
            let primary = self.code_primary()?;
            (self.claude_desktop_relay.leased_id().as_deref() == Some(&primary.id))
                .then_some(primary)
        })
    }

    // A stale full-form save, including one from an older app, cannot bypass the handoff.
    pub fn check_relay_edit(&self, next: &Config) -> Result<()> {
        for provider in ["claude", "codex"] {
            if self.db.automation.config.enabled.on(provider)
                && let Some(a) = self.relay_current(provider)
                && self.rule(&a.id).is_some_and(|r| r.participate)
                && !next.accounts.iter().any(|r| r.id == a.id && r.participate)
            {
                return Err(CHANGED);
            }
        }
        Ok(())
    }

    pub(super) fn mark_relay_left(&mut self, id: &str) -> Result<()> {
        let rule = self
            .db
            .automation
            .config
            .accounts
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or(CHANGED)?;
        rule.participate = false;
        self.automation.account_messages.remove(id);
        self.automation.retry_after.remove(id);
        self.automation.next_check = 0;
        self.sync_claude_desktop_relay(true);
        Ok(())
    }

    fn finish_leave(&mut self, id: &str, state: &str) -> Result<Value> {
        self.mark_relay_left(id)?;
        self.save()?;
        Ok(reply(state))
    }

    pub fn leave_relay(&mut self, id: &str, token: Option<&str>, confirm: bool) -> Result<Value> {
        let current = self.db.accounts[self.index(id)?].clone();
        if !self.rule(id).is_some_and(|r| r.participate) {
            return Ok(reply("removed"));
        }
        if let Some(probe) = &self.automation.leave_probe
            && token == Some(&probe.id)
            && probe.source == id
            && probe.result.is_none()
            && now() <= probe.until
        {
            return Ok(checking(&probe.id));
        }
        self.ensure_idle()?;
        let enabled = self.db.automation.config.enabled.on(&current.provider);
        let selected = self
            .relay_current(&current.provider)
            .is_some_and(|a| a.id == id);
        if token.is_some() && (!selected || !enabled) {
            return Err(CHANGED);
        }
        if confirm
            && !self.automation.leave_probe.as_ref().is_some_and(|p| {
                token == Some(&p.id)
                    && p.source == id
                    && p.until >= now()
                    && self.desktop.instance.as_ref() == Some(&p.instance)
                    && self.desktop.owner.as_ref() == Some(&p.owner)
                    && matches!(&p.result, Some(Ok(tasks)) if !tasks.is_empty())
            })
        {
            return Err(CHANGED);
        }
        if !enabled || !selected {
            return self.finish_leave(id, "removed");
        }
        let codex = current.provider == "codex";
        if codex && self.db.automation.run.is_some() {
            return Err("请先核对上一次 Codex 换号的结果");
        }
        // A Code tab can take a new default login only within its Team. CLI-only users
        // retain the normal CLI switching range.
        let same_team = !codex
            && self.claude_desktop.code_relay_enabled()
            && self.claude_desktop.running() != Some(false);
        let desktop_org = if same_team {
            self.claude_desktop
                .desktop_identity()
                .and_then(|d| d.org_uuid)
        } else {
            None
        };
        let mut unread = vec![];
        let mut other_team = false;
        let mut target = None;
        for (candidate, above) in self.relay_candidates(&current, self.fable_in_use(&current)) {
            if above == Some(false) {
                continue;
            }
            if same_team {
                let a = &self.db.accounts[self.index(&candidate)?];
                let org = a
                    .metadata
                    .as_ref()
                    .and_then(|m| parse_claude_owner(&m.owner))
                    .map(|(_, org)| org);
                if org.is_none() || org != desktop_org.as_deref() {
                    other_team = true;
                    continue;
                }
            }
            if above.is_none() {
                unread.push(candidate);
                continue;
            }
            target = Some(candidate);
            break;
        }
        if let Some(to) = target {
            if codex {
                self.automation.leave_probe = None;
            }
            self.transfer_guard(&to, true)?;
            if codex && let Some(blocker) = self.strategy_switch_blocker(&current) {
                return Err(blocker);
            }
            if self.is_external(&to) {
                let key = self.external_key(&to).ok_or(CHANGED)?;
                if !self.external.use_ready(&key) {
                    if token != Some("lease") {
                        let result = self.external_use_gate(&to);
                        if !self.external.running(&format!("use:{key}")) {
                            result?;
                        }
                    }
                    if self.external.running(&format!("use:{key}")) {
                        return Ok(checking("lease"));
                    }
                    return Err("外部账号暂时无法接手，请稍后重试");
                }
            }
            if codex {
                self.prepare_automation(&current, &to, BatchPurpose::Handoff)?;
                return Ok(json!({"relay_leave":{"state":"switching","target":to}}));
            }
            self.activate_native(&to)?;
            if !self.signed_in("claude").is_some_and(|a| a.id == to) {
                return Err("尚未确认换号成功，账号仍在队列里");
            }
            return self.finish_leave(id, "switched");
        }
        if !unread.is_empty() {
            if codex {
                self.automation.leave_probe = None;
            }
            if token != Some("quota") {
                for candidate in unread {
                    self.request_quota(Some(&candidate))?;
                }
            }
            return Ok(checking("quota"));
        }
        if other_team {
            return Err("队列里没有同一 Team 的账号可接手，请先核对 Claude 桌面登录");
        }

        if codex {
            if self.desktop.connected {
                return self.leave_codex(&current, token, confirm);
            }
            if (self.client_running)("codex") {
                return Err(UNKNOWN);
            }
        } else {
            let live = self.network.live_sessions();
            let cli = (self.client_running)("claude");
            if cli || same_team || !live.is_empty() {
                let directory = self.native("claude")?.directory.join("sessions");
                let count = claude_activity(&directory, cli, same_team, &live)?;
                if count > 0 {
                    return Ok(json!({"relay_leave":{"state":"manual","count":count}}));
                }
            }
        }
        self.finish_leave(id, "retained")
    }

    fn leave_codex(
        &mut self,
        current: &Account,
        token: Option<&str>,
        confirm: bool,
    ) -> Result<Value> {
        if let Some(reason) = self.strategy_switch_blocker(current) {
            return Err(reason);
        }
        let instance = self.desktop.instance.clone().ok_or(UNKNOWN)?;
        let owner = self.desktop.owner.clone().ok_or(UNKNOWN)?;
        if let Some(key) = token.filter(|s| !matches!(*s, "quota" | "lease")) {
            let probe = self
                .automation
                .leave_probe
                .as_ref()
                .filter(|p| {
                    p.id == key
                        && p.source == current.id
                        && p.instance == instance
                        && p.owner == owner
                        && p.until >= now()
                })
                .ok_or(CHANGED)?;
            let tasks = probe.result.clone().ok_or(UNKNOWN)??;
            if !tasks.is_empty() && !confirm {
                return Ok(
                    json!({"relay_leave":{"state":"confirm","count":tasks.len(),"token":key}}),
                );
            }
            self.automation.leave_probe = None;
            if tasks.is_empty() {
                return self.finish_leave(&current.id, "retained");
            }
            // Re-plan on the very same server and check every (thread, turn) against this
            // approval before starting the first interrupt. Never resume a stop-only batch.
            self.prepare_automation(
                current,
                &current.id,
                BatchPurpose::Stop {
                    owner,
                    approved: tasks,
                },
            )?;
            return Ok(reply("stopping"));
        }
        if confirm {
            return Err(CHANGED);
        }
        let id = random_id()?;
        self.automation.leave_probe = Some(LeaveProbe {
            id: id.clone(),
            source: current.id.clone(),
            owner: owner.clone(),
            instance: instance.clone(),
            until: now() + 120,
            result: None,
        });
        // Preparing reads thread status only. Retire its receipt even if the UI disappears.
        let retired = self.db.automation.retired_batch.replace(id.clone());
        self.save()?;
        let client = self.desktop.client();
        let answer = checking(&id);
        self.automation.job = Some(Job {
            stage: "leave_probe",
            handle: std::thread::spawn(move || {
                let plan = client.call(
                    "auto_prepare",
                    json!({"batchId":id,"owner":owner,
                    "targetOwner":owner,"instance":instance,"retireBatch":retired}),
                );
                let cancelled =
                    client.call("auto_cancel", json!({"batchId":id,"instance":instance}));
                let value = plan?;
                cancelled?;
                Ok(value)
            }),
        });
        Ok(answer)
    }
}

// A Claude request may end while tools are still running. Read only the local process
// registry's status fields, never a transcript. A PID alone can have been recycled.
fn claude_activity(directory: &Path, cli: bool, desktop: bool, live: &[String]) -> Result<usize> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,lstart=,comm="])
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .output()
        .map_err(|_| UNKNOWN)?;
    if !output.status.success() {
        return Err(UNKNOWN);
    }
    claude_statuses(
        directory,
        cli,
        desktop,
        live,
        &String::from_utf8_lossy(&output.stdout),
    )
}

fn claude_statuses(
    directory: &Path,
    cli: bool,
    desktop: bool,
    live: &[String],
    ps: &str,
) -> Result<usize> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Status {
        pid: u32,
        proc_start: String,
        session_id: String,
        entrypoint: String,
        status: String,
    }
    let mut active = HashSet::new();
    let mut seen = HashSet::new();
    let mut found_cli = false;
    for row in ps.lines() {
        let mut fields = row.split_whitespace();
        let pid = fields.next();
        let start = fields.by_ref().take(5).collect::<Vec<_>>().join(" ");
        let executable = fields.collect::<Vec<_>>().join(" ");
        let terminal = crate::credentials::official_client("claude", &executable);
        let code = desktop && executable.ends_with("/claude.app/Contents/MacOS/claude");
        if !terminal && !code {
            continue;
        }
        found_cli |= terminal;
        let pid = pid.and_then(|s| s.parse::<u32>().ok()).ok_or(UNKNOWN)?;
        let path = directory.join(format!("{pid}.json"));
        let metadata = path.symlink_metadata().map_err(|_| UNKNOWN)?;
        if !metadata.is_file() || metadata.len() > 64 * 1024 {
            return Err(UNKNOWN);
        }
        let status: Status = serde_json::from_slice(&std::fs::read(path).map_err(|_| UNKNOWN)?)
            .map_err(|_| UNKNOWN)?;
        if status.pid != pid
            || status
                .proc_start
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                != start
            || status.session_id.is_empty()
            || (terminal && !matches!(status.entrypoint.as_str(), "cli" | "sdk-cli"))
            || (code && status.entrypoint != "claude-desktop")
        {
            return Err(UNKNOWN);
        }
        if live.contains(&status.session_id)
            || matches!(status.status.as_str(), "working" | "busy" | "running")
        {
            active.insert(status.session_id.clone());
        } else if status.status != "idle" {
            return Err(UNKNOWN);
        }
        seen.insert(status.session_id);
    }
    if cli != found_cli || live.iter().any(|id| !seen.contains(id)) {
        return Err(UNKNOWN);
    }
    Ok(active.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_leave_claude_counts_conversations_across_requests_and_tool_gaps() {
        let dir = std::env::temp_dir().join(random_id().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let ps = "7 Tue Dec 15 01:02:03 2026 /bin/claude\n8 Tue Dec 15 01:02:03 2026 /bin/Claude";
        let save = |pid: u32, session: &str, status: &str| {
            let row = json!({"pid":pid,"procStart":"Tue Dec 15 01:02:03 2026","sessionId":session,
                "entrypoint":"cli","status":status});
            std::fs::write(dir.join(format!("{pid}.json")), row.to_string()).unwrap();
        };
        let active = |ids: &[String]| claude_statuses(&dir, true, false, ids, ps);
        assert!(active(&[]).is_err());
        save(7, "a", "idle");
        save(8, "b", "idle");
        assert_eq!(active(&[]), Ok(0));
        assert_eq!(active(&["a".into(), "a".into()]), Ok(1));
        save(8, "b", "working");
        assert_eq!(active(&[]), Ok(1));
        assert_eq!(active(&["a".into()]), Ok(2));
        assert!(active(&["unknown".into()]).is_err());
        save(7, "a", "unrecognized");
        assert!(active(&[]).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
