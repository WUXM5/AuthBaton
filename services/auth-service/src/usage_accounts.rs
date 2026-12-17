use super::*;

/// Which account each client uses now, for the usage timeline (`crate::usage`).
impl Accounts {
    pub(super) fn tick_usage(&mut self, time: u64, desktop: Option<&DesktopIdentity>) {
        if self.usage.needs_note(time) {
            let current = self.usage_current(desktop);
            self.usage.note(time, &current);
        }
        if self.usage.due(time) {
            let codex = self.codex_identities();
            self.usage.sync(time, codex);
        }
    }

    pub fn usage_sync_soon(&mut self) {
        self.usage.sync_soon();
    }

    pub fn usage_snapshot(&self) -> Value {
        self.usage.snapshot()
    }

    pub fn relay_pace(&mut self, provider: &str) -> Result<Value> {
        let tool = match provider {
            "codex" => "codex",
            "claude" => "claude",
            "antigravity" => "agy",
            _ => return Err("不支持的工具"),
        };
        let codex = if tool == "codex" { self.codex_identities() } else { Vec::new() };
        Ok(self.usage.pace(tool, codex))
    }

    fn usage_current(
        &self,
        desktop: Option<&DesktopIdentity>,
    ) -> [(&'static str, Option<String>); 5] {
        let native = |provider: &str| self.signed_in(provider).map(|a| a.id.clone());
        // Claude Desktop's own sign-in ("Chat 在用"), when it is an account managed here.
        let chat = desktop.and_then(|desk| {
            self.local_claude_owners()
                .find(|(_, account, org)| {
                    *account == desk.account_uuid
                        && desk.org_uuid.as_deref().is_none_or(|o| o == *org)
                })
                .map(|(a, ..)| a.id.clone())
        });
        // The Code tab's requests carry the leased account while seamless switching is in
        // effect, the desktop's own sign-in otherwise.
        let desktop_code = self.claude_desktop_relay.leased_id().or(chat);
        let codex = native("codex");
        // The Codex app's live login when it reports one; without a fresh report, the default
        // file it starts from.
        let fresh = self.desktop.connected
            && self
                .desktop
                .observed_at
                .is_some_and(|t| now().saturating_sub(t) <= 30);
        let codex_desktop = if fresh {
            self.desktop.owner.as_deref().and_then(|owner| {
                self.db
                    .accounts
                    .iter()
                    .find(|a| a.metadata.as_ref().is_some_and(|m| m.owner == owner))
                    .map(|a| a.id.clone())
            })
        } else {
            codex.clone()
        };
        [
            (crate::usage::CLAUDE_CODE, native("claude")),
            (crate::usage::CLAUDE_DESKTOP_CODE, desktop_code),
            (crate::usage::CODEX, codex),
            (crate::usage::CODEX_DESKTOP, codex_desktop),
            (crate::usage::ANTIGRAVITY, self.antigravity.current_account()),
        ]
    }

    /// Each Codex account's `(chatgpt_user_id, chatgpt_account_id)` from its stored owner
    /// (`codex:<user>:<workspace>`); no credential is read.
    fn codex_identities(&self) -> Vec<Value> {
        self.db
            .accounts
            .iter()
            .filter(|a| a.provider == "codex")
            .filter_map(|a| {
                let owner = &a.metadata.as_ref()?.owner;
                let (user, workspace) = owner.strip_prefix("codex:")?.split_once(':')?;
                (!user.is_empty() && !workspace.is_empty())
                    .then(|| json!({"account": a.id, "user": user, "workspace": workspace}))
            })
            .collect()
    }
}
