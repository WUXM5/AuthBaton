use super::*;
use crate::habit::{self, Auto, Snap, Span};
use crate::warmup::{Plan, Step};

/// The hour the app offers first. A plan made to show a warm-up by hand starts off with it, and a
/// plan from before 0.40 still on it turned automatic (DB v11).
const DEFAULT_HOUR: u8 = 6;
const EXTERNAL_NO_WARMUP: &str = "这个外部账号加入接力后才能预热";

/// The plan a new account starts with: a Claude account's warm-up is on and automatic (12-01).
pub(super) fn new_warmup(provider: &str) -> Option<Plan> {
    (provider == "claude").then(|| Plan {
        hour: DEFAULT_HOUR,
        auto: true,
        ..Default::default()
    })
}

impl Accounts {
    /// `auto`: follow the person's habits; without it (views before 0.40) a plan switched on runs
    /// from `hour`.
    pub fn configure_warmup(
        &mut self,
        id: &str,
        enabled: bool,
        auto: Option<bool>,
        hour: Option<u8>,
    ) -> Result<()> {
        if self.storage_fault.get() {
            return Err("账号数据库保存失败，已暂停变更；修复存储后重新连接服务");
        }
        let index = self.index(id)?;
        self.transfer_guard(id, false)?;
        if self.external_apart(id) {
            return Err(EXTERNAL_NO_WARMUP);
        }
        let account = &mut self.db.accounts[index];
        if account.provider != "claude" {
            return Err("只有 Claude 账号有 5 小时窗口");
        }
        if enabled {
            let auto = auto.unwrap_or(false);
            let hour = if auto {
                None
            } else {
                Some(hour.filter(|h| *h < 24).ok_or("预热时间须为 0–23 点")?)
            };
            // A plan switched off keeps when it last sent, so switching it back on does not warm
            // the window that send started again.
            let mut plan = account
                .warmup
                .take()
                .or_else(|| account.warmup_off.take())
                .unwrap_or(Plan {
                    hour: DEFAULT_HOUR,
                    ..Default::default()
                });
            plan.auto = auto;
            if let Some(hour) = hour {
                plan.hour = hour;
            }
            plan.fixed = None;
            account.warmup = Some(plan);
        } else {
            if let Some(plan) = account.warmup.take() {
                account.warmup_off = Some(plan);
            }
            if let (Some(plan), Some(auto)) = (account.warmup_off.as_mut(), auto) {
                plan.auto = auto;
            }
        }
        self.warmup.recheck();
        self.save()?;
        self.warmup.board = self.warmup_board(now());
        Ok(())
    }
    /// One warm-up by hand: sent whatever the window and with the plan on or off, never retried.
    pub fn warmup_now(&mut self, id: &str) -> Result<()> {
        if self.quota_paused().is_some() {
            return Err("AuthBaton 有待处理的问题（数据库故障或换号恢复），暂不能预热");
        }
        let index = self.index(id)?;
        self.transfer_guard(id, false)?;
        if self.external_apart(id) {
            return Err(EXTERNAL_NO_WARMUP);
        }
        let account = &mut self.db.accounts[index];
        if account.provider != "claude" {
            return Err("只有 Claude 账号有 5 小时窗口");
        }
        if !quota_eligible(account) {
            return Err("账号认证状态待处理，暂不能预热");
        }
        // The result is shown with the plan; an account without one gets a switched-off plan.
        if account.warmup.is_none() && account.warmup_off.is_none() {
            account.warmup_off = Some(Plan {
                hour: DEFAULT_HOUR,
                auto: true,
                ..Default::default()
            });
            self.save()?;
        }
        self.warmup.request(id)
    }
    pub(super) fn warmup_view(&self, account: &Account) -> Option<Value> {
        // An external row outside the relay is not warmed, whatever plan it had while in it.
        if self.external_apart(&account.id) {
            return None;
        }
        let (plan, enabled) = match (&account.warmup, &account.warmup_off) {
            (Some(plan), _) => (plan, true),
            (None, Some(plan)) => (plan, false),
            (None, None) => return None,
        };
        let time = now();
        let resets_at = self
            .quota
            .warmup_reading(&account.id)
            .and_then(|r| r.resets_at);
        // Automatic and on: where its warm-ups start today (or next), and why.
        let auto = self
            .warmup
            .board
            .get(&account.id)
            .filter(|_| enabled && plan.auto);
        let shown = auto.and_then(|a| a.shown(time));
        let next = match (enabled, plan.auto) {
            (false, _) => None,
            (true, true) => auto.and_then(|a| a.next(time, resets_at)),
            (true, false) => plan.next(time, resets_at),
        };
        Some(json!({
            "enabled": enabled,
            "hour": plan.hour,
            "running": self.warmup.running(&account.id) || self.warmup.queued(&account.id),
            "last": plan.last,
            "next": next,
            "auto": plan.auto,
            "start": shown.map(|s| s.start),
            "rank": shown.map(|s| s.rank),
            "explain": auto.map(|a| a.explain.as_str()),
            "skipped": auto.is_some_and(|a| a.skipped),
        }))
    }
    pub(super) fn warmup_finish(&mut self) {
        let Some((id, day, record)) = self.warmup.poll(now()) else {
            return;
        };
        self.warmup.recheck();
        // The plan may have been switched off while the attempt ran; it still records the
        // result, so switching on again does not warm the same window twice.
        if let Some(plan) = self
            .db
            .accounts
            .iter_mut()
            .find(|a| a.id == id)
            .and_then(|a| a.warmup.as_mut().or(a.warmup_off.as_mut()))
        {
            if let Some(day) = day.filter(|_| record.ok) {
                plan.slot = Some(day);
                plan.sent = Some(record.at);
            }
            plan.last = Some(record);
            let _ = self.save();
        }
        // Shows the window the attempt may have started; the next decision waits for it.
        self.quota.request(&id, now());
    }
    pub(super) fn warmup_stop(&mut self) {
        self.warmup.wait();
        self.warmup_finish();
    }
    /// The account's 见底线 as set, whether or not the strategy runs; without a rule only an
    /// exhausted seven-day quota holds a warm-up back.
    fn warmup_line(&self, id: &str) -> f64 {
        self.db
            .automation
            .config
            .accounts
            .iter()
            .find(|r| r.id == id)
            .map_or(0.0, |r| f64::from(r.below))
    }
    /// The day `time` belongs to in the plan: from its hour by hand, from its span when automatic.
    fn warmup_day(&self, account: &Account, plan: &Plan, time: u64) -> Option<u64> {
        if plan.auto {
            let auto = self.warmup.board.get(&account.id);
            plan.auto_day(time, auto.and_then(|a| a.current(time)))
        } else {
            plan.day(time)
        }
    }
    fn warmup_step(&self, account: &Account, plan: &Plan, time: u64) -> Step {
        crate::warmup::decide(
            self.warmup_day(account, plan, time),
            time,
            self.warmup.tried(&account.id),
            self.quota.warmup_reading(&account.id).as_ref(),
            self.warmup_line(&account.id),
        )
    }
    /// Looks at each plan: asks for the reading that decides once a window has reset, and says
    /// why a due warm-up is not sent instead of leaving an older result on screen. Runs outside
    /// the quota admission, which is what holds sending back.
    pub(super) fn warmup_plan(&mut self) {
        let time = now();
        self.warmup_learn(time);
        let paused = self.quota_paused();
        let mut steps = Vec::new();
        for account in &self.db.accounts {
            let Some(plan) = &account.warmup else {
                continue;
            };
            if self.external_apart(&account.id) {
                continue;
            }
            let blocked =
                paused.or_else(|| (!quota_eligible(account)).then_some("账号认证状态待处理"));
            let step = match blocked {
                Some(reason) if self.warmup_day(account, plan, time).is_some() => Err(reason),
                _ => Ok(self.warmup_step(account, plan, time)),
            };
            steps.push((account.id.clone(), step));
        }
        let mut noted = false;
        for (id, step) in steps {
            let (ok, message) = match step {
                Ok(Step::Rest) => {
                    self.warmup.clear_failures(&id);
                    continue;
                }
                Ok(Step::Query(after)) => {
                    if self.quota.attempted(&id).is_none_or(|at| at < after) {
                        self.quota.request(&id, time);
                    }
                    continue;
                }
                Ok(Step::Hold) => (
                    true,
                    match self.warmup_line(&id) {
                        0.0 => "7 天额度已用完，暂不预热".to_string(),
                        line => format!("7 天额度已到见底线 {line}%，暂不预热"),
                    },
                ),
                Ok(Step::Wait | Step::Send(_)) => continue,
                Err(reason) => (false, format!("{reason}，暂不能预热；处理好后会接着预热")),
            };
            if let Some(plan) = self
                .db
                .accounts
                .iter_mut()
                .find(|a| a.id == id)
                .and_then(|a| a.warmup.as_mut())
                && plan
                    .last
                    .as_ref()
                    .is_none_or(|last| last.message != message)
            {
                plan.last = Some(crate::warmup::Record {
                    at: time,
                    ok,
                    message,
                });
                noted = true;
            }
        }
        if noted {
            let _ = self.save();
        }
    }
    /// Called under the quota admission, so no credential write is in flight. A warm-up by hand
    /// goes first.
    pub(super) fn warmup_start(&mut self) {
        let time = now();
        let manual = self
            .warmup
            .next_manual()
            .and_then(|id| self.db.accounts.iter().find(|a| a.id == id))
            .map(|a| (a, None));
        let Some((account, day)) = manual.or_else(|| {
            self.db.accounts.iter().find_map(|a| {
                if self.external_apart(&a.id) {
                    return None;
                }
                let Step::Send(day) = self.warmup_step(a, a.warmup.as_ref()?, time) else {
                    return None;
                };
                (quota_eligible(a) && self.warmup.ready(&a.id, time)).then_some((a, Some(day)))
            })
        }) else {
            return;
        };
        let prepared = if quota_eligible(account) {
            self.bundle(account)
        } else {
            Err("账号认证状态待处理")
        }
        .and_then(|b| crate::quota::ClaudeAccess::from_bundle(&b))
        .and_then(|access| {
            if access.expires_at.is_some_and(|e| e <= time + 60) {
                return Err("Access 已到期，等待认证维护续期");
            }
            let binary = self
                .sources
                .claude_bin
                .clone()
                .or_else(|| {
                    crate::desktop_claude(&self.home)
                        .into_iter()
                        .find(|p| p.is_file())
                })
                .ok_or("未找到 Claude CLI")?;
            Ok((binary, access.token))
        });
        let id = account.id.clone();
        // Only the person's use teaches the habit: a window this opens is ours.
        if prepared.is_ok() {
            self.db.activity.warmed(&id, time);
            self.activity_changed();
        }
        self.warmup
            .start(&id, day, prepared, self.root.join("claude-warmup"));
    }
}

/// Automatic warm-up (v0.40): the use it learns from, who takes part and when each starts.
impl Accounts {
    /// DB v11 (12-01, warm-up on by default): a Claude account without a plan gets one, on and
    /// automatic; one on turns automatic, an hour chosen by hand included (12-02, the person's call);
    /// one switched off stays off and is automatic once switched on. An external account gets its
    /// plan when it joins the relay (12-05), not here.
    pub(super) fn warmup_migrate(&mut self) {
        let external: Vec<String> = self
            .db
            .accounts
            .iter()
            .filter(|a| self.is_external(&a.id))
            .map(|a| a.id.clone())
            .collect();
        for a in &mut self.db.accounts {
            if a.provider != "claude" || external.contains(&a.id) {
                continue;
            }
            match (a.warmup.as_mut(), a.warmup_off.as_mut()) {
                (None, None) => a.warmup = new_warmup("claude"),
                (Some(plan), _) => plan.auto = true,
                (None, Some(plan)) => plan.auto = true,
            }
        }
    }
    /// Use is saved with the next save, and within 10 minutes however quiet the rest is.
    pub(super) fn activity_changed(&self) {
        if self.warmup.dirty.get().is_none() {
            self.warmup.dirty.set(Some(now()));
        }
    }
    pub(super) fn activity_flush(&self) {
        if !self.storage_fault.get() && self.warmup.dirty.get().is_some_and(|t| now() >= t + 600) {
            let _ = self.save();
        }
    }
    /// A companion-mod report: a Claude Code session (CLI or SDK; the mod reports nothing for
    /// Claude 桌面) on the default login is in use.
    pub(super) fn warmup_turn(&mut self, time: u64) {
        let id = self
            .db
            .accounts
            .iter()
            .find(|a| a.provider == "claude" && a.native)
            .map(|a| a.id.clone());
        self.db.activity.turn(id.as_deref(), time);
        self.activity_changed();
    }
    /// The relay moved the default login off `id` at its five-hour line.
    pub(super) fn warmup_exhausted(&mut self, id: &str, line: f64) {
        let time = now();
        if self
            .quota
            .order_reading(id, time)
            .and_then(|r| r.five)
            .is_some_and(|f| f.remaining <= line)
        {
            self.db.activity.exhausted(id, time);
            self.activity_changed();
        }
    }
    /// The Claude accounts in use on this Mac now: Claude Code's default login and Chat's.
    fn claude_in_use(&self) -> Vec<String> {
        let code = self
            .db
            .accounts
            .iter()
            .find(|a| a.provider == "claude" && a.native)
            .map(|a| a.id.clone());
        code.into_iter()
            .chain(self.desktop_claude_account())
            .collect()
    }
    /// Notes who is in use now, so a reading taken soon after a switch still counts for the account
    /// switched from.
    fn warmup_note_use(&mut self, time: u64) {
        for id in self.claude_in_use() {
            self.warmup.in_use.insert(id, time);
        }
    }
    /// Whether a reading taken at `at` may teach the habit: only while the account is in use on this
    /// Mac, or was within the 15 minutes before. A window or quota another Mac's warm-up or use
    /// moved (a cloud account shared by two Macs, an external one) is not this person's work here;
    /// learning it would pull the starts earlier day by day (12-01 review). An external account
    /// outside the relay never.
    fn used_here(&self, id: &str, at: u64) -> bool {
        !self.external_apart(id)
            && (self.claude_in_use().iter().any(|u| u == id)
                || self.warmup.in_use.get(id).is_some_and(|t| t + 900 >= at))
    }
    /// A successful reading of a Claude account, against the one before it. It is kept as the one
    /// to compare with either way; only an account in use here records use from it.
    pub(super) fn warmup_observe(&mut self, id: &str) {
        if self
            .db
            .accounts
            .iter()
            .find(|a| a.id == id)
            .is_none_or(|a| a.provider != "claude")
        {
            return;
        }
        let time = now();
        let Some(reading) = self.quota.order_reading(id, time) else {
            return;
        };
        let Some(five) = reading.five else {
            return;
        };
        self.warmup_note_use(time);
        let seen = habit::Seen {
            at: reading.checked_at,
            resets_at: five.resets_at,
            remaining: five.remaining,
        };
        let before = self.warmup.seen.insert(id.into(), seen);
        if let Some(before) = before.filter(|b| b.at < seen.at)
            && self.used_here(id, seen.at)
            && self.db.activity.reading(id, &before, &seen)
        {
            self.activity_changed();
        }
    }
    /// Keeps the use record tidy, works out the board, and keeps an account's span for a day once
    /// that day's first window started, by a warm-up or by the person: no reordering after that.
    pub(super) fn warmup_learn(&mut self, time: u64) {
        self.warmup_note_use(time);
        let ids: Vec<String> = self.db.accounts.iter().map(|a| a.id.clone()).collect();
        let pruned = self.db.activity.prune(time, &ids);
        if self.db.activity.zone(habit::offset(time), time) || pruned {
            self.activity_changed();
        }
        self.warmup.board = self.warmup_board(time);
        let started: Vec<(String, Span)> = self
            .db
            .accounts
            .iter()
            .filter_map(|a| {
                let plan = a.warmup.as_ref().filter(|p| p.auto)?;
                let span = self.warmup.board.get(&a.id)?.shown(time)?;
                if plan.fixed.as_ref().is_some_and(|f| f.day == span.day) {
                    return None;
                }
                let from = span.start.min(habit::at(span.day, 0));
                let opened = self.quota.warmup_reading(&a.id).is_some_and(|r| {
                    r.resets_at.is_some_and(|end| {
                        end > r.checked_at && end.saturating_sub(5 * 3600) >= from
                    })
                });
                (opened || plan.sent.is_some_and(|sent| sent >= from))
                    .then(|| (a.id.clone(), span.clone()))
            })
            .collect();
        if started.is_empty() {
            return;
        }
        for (id, span) in started {
            if let Some(plan) = self
                .db
                .accounts
                .iter_mut()
                .find(|a| a.id == id)
                .and_then(|a| a.warmup.as_mut())
            {
                plan.fixed = Some(span);
            }
        }
        let _ = self.save();
    }
    /// The account signed in to Claude 桌面, if AuthBaton has it.
    fn desktop_claude_account(&self) -> Option<String> {
        let desk = self.claude_desktop.desktop_identity()?;
        self.db
            .accounts
            .iter()
            .find(|a| {
                a.provider == "claude"
                    && !self.is_external(&a.id)
                    && a.metadata
                        .as_ref()
                        .and_then(|m| parse_claude_owner(&m.owner))
                        .is_some_and(|(account, org)| {
                            account == desk.account_uuid
                                && desk.org_uuid.as_deref().is_none_or(|o| o == org)
                        })
            })
            .map(|a| a.id.clone())
    }
    /// Why automatic warm-up leaves an account out now (spec 1.4), none when it takes part.
    fn warmup_skip(
        &self,
        account: &Account,
        time: u64,
        queue: &[String],
        in_use: [Option<&str>; 2],
    ) -> Option<String> {
        let id = account.id.as_str();
        let reading = self.quota.warmup_reading(id);
        // Warming would start the week counting, which the queue keeps for last (未验证: Claude may
        // give a seven-day reset time even at 0%, and then this never applies).
        if reading
            .as_ref()
            .is_some_and(|r| r.weekly.is_some() && r.week_resets_at.is_none())
        {
            return Some("本周 7 天额度还没开始计时，暂不自动预热，避免提前起算。".into());
        }
        let line = self.warmup_line(id);
        if reading
            .as_ref()
            .and_then(|r| r.weekly)
            .is_some_and(|w| w <= line)
        {
            return Some(if line == 0.0 {
                "7 天额度已用完，已跳过自动预热。".into()
            } else {
                format!("7 天额度已到见底线（{line}%），已跳过自动预热。")
            });
        }
        if !quota_eligible(account) || account.state == "reauth" {
            return Some("账号认证状态待处理，暂不自动预热。".into());
        }
        let recent = self
            .db
            .activity
            .used
            .get(id)
            .is_some_and(|t| *t + 7 * 86400 >= time);
        let part = queue.iter().any(|q| q == id) || in_use.contains(&Some(id)) || recent;
        (!part).then(|| "未加入接力且近 7 天未用，已跳过自动预热。".into())
    }
    /// What automatic warm-up makes of each automatic plan that is on (spec 1.4–1.5): who takes
    /// part, in what order, and each one's spans yesterday, today and tomorrow. Claude Code's
    /// account goes first, then the relay queue's order, then the others used in the last 7 days,
    /// the week resetting soonest first; an account only Claude 桌面 uses is placed on its own.
    pub(super) fn warmup_board(&self, time: u64) -> HashMap<String, Auto> {
        let mut board = HashMap::new();
        let autos: Vec<&Account> = self
            .db
            .accounts
            .iter()
            .filter(|a| {
                a.provider == "claude"
                    && !self.external_apart(&a.id)
                    && a.warmup.as_ref().is_some_and(|p| p.auto)
            })
            .collect();
        if autos.is_empty() {
            return board;
        }
        let today = habit::day_of(time).0;
        let habits = habit::learn(&self.db.activity, today);
        let idle = self.db.activity.idle_days(time);
        let queue = if self.db.automation.config.enabled.claude {
            self.relay_order("claude")
        } else {
            vec![]
        };
        let code = self
            .db
            .accounts
            .iter()
            .find(|a| a.provider == "claude" && a.native)
            .map(|a| a.id.clone());
        let desk = self.desktop_claude_account();
        let mut eligible = vec![];
        for a in autos {
            let skip = if idle >= habit::IDLE_DAYS {
                Some(format!(
                    "已连续 {idle} 天未使用 Claude，暂缓自动预热，下次使用时自动恢复。"
                ))
            } else {
                self.warmup_skip(a, time, &queue, [code.as_deref(), desk.as_deref()])
            };
            match skip {
                Some(why) => {
                    board.insert(a.id.clone(), Auto::skip(why));
                }
                None => eligible.push(a.id.clone()),
            }
        }
        let alone =
            desk.filter(|d| eligible.contains(d) && Some(d) != code.as_ref() && !queue.contains(d));
        let mut order: Vec<String> = code
            .iter()
            .filter(|c| eligible.contains(c) && !queue.contains(c))
            .cloned()
            .collect();
        order.extend(queue.iter().filter(|id| eligible.contains(id)).cloned());
        let mut rest: Vec<String> = eligible
            .iter()
            .filter(|id| !order.contains(id) && alone.as_ref() != Some(id))
            .cloned()
            .collect();
        rest.sort_by_key(|id| {
            self.quota
                .warmup_reading(id)
                .and_then(|r| r.week_resets_at)
                .unwrap_or(u64::MAX)
        });
        order.extend(rest);
        let place = |id: &str, rank: usize, count: usize, alone: bool| {
            let fixed = self
                .db
                .accounts
                .iter()
                .find(|a| a.id == id)
                .and_then(|a| a.warmup.as_ref()?.fixed.as_ref());
            let spans: Vec<Span> = (today - 1..=today + 1)
                .map(|day| {
                    if let Some(fixed) = fixed.filter(|f| f.day == day) {
                        return fixed.clone();
                    }
                    let habit = habits.of(day);
                    let layout = habit::layout(habit, count);
                    let next = habit::layout(habits.of(day + 1), count);
                    let start = layout.starts[rank];
                    Span {
                        day,
                        start: habit::at(day, start),
                        stop: habit::stop(day, habit, start, next.starts[rank]),
                        rank,
                        count,
                        step: if rank == 0 {
                            0
                        } else {
                            start - layout.starts[rank - 1]
                        },
                        snap: if rank == 0 { layout.snap } else { Snap::None },
                        alone,
                        queued: queue.iter().any(|q| q == id),
                    }
                })
                .collect();
            let explain = spans
                .iter()
                .find(|s| s.stop >= time)
                .map(|s| habit::explain(s, habits.of(s.day), time))
                .unwrap_or_default();
            Auto {
                spans,
                skipped: false,
                explain,
            }
        };
        for (rank, id) in order.iter().enumerate() {
            board.insert(id.clone(), place(id, rank, order.len(), false));
        }
        if let Some(id) = alone {
            board.insert(id.clone(), place(&id, 0, 1, true));
        }
        board
    }
}
