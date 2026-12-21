//! An authorized cloud row has the same quota, history and relay policy as
//! a native row. The only persisted login reference is the cloud binding.
use super::*;

impl Links {
    pub(in crate::grok) fn matches_cloud(&self, cfg: &cloud::Config) -> bool {
        self.cfg.as_ref().map(|c| &c.endpoint) == cfg.paired.then_some(&cfg.endpoint)
    }
}

impl State {
    pub(in crate::grok) fn linked(&self, links: &Links) -> bool {
        self.enabled
            && self.custody
            && links
                .cfg
                .as_ref()
                .is_some_and(|cfg| cfg.endpoint == self.endpoint)
    }

    pub(in crate::grok) fn cloud_binding(&self) -> Option<&str> {
        self.selection
            .as_ref()
            .filter(|s| !s.external)
            .map(|s| s.id.as_str())
    }

    pub(in crate::grok) fn reconcile(&mut self) {
        // Preserve the user's order, participation and samples only while
        // the same device may still read the same owner at this endpoint.
        if !self.enabled || !self.custody {
            self.deck.clear();
            return;
        }
        let mut previous: std::collections::BTreeMap<_, _> = self
            .deck
            .drain(..)
            .enumerate()
            .map(|(i, row)| (row.id.clone(), (i, row)))
            .collect();
        let mut next = Vec::new();
        for entry in self.rows.iter().filter(|a| a.granted && a.state == "ready") {
            if self.selection.as_ref().is_some_and(|b| {
                !b.external
                    && b.id == entry.id
                    && (b.endpoint != self.endpoint
                        || b.owner != entry.owner
                        || b.version > entry.version)
            }) {
                continue;
            }
            if let Some((index, mut row)) = previous.remove(&entry.id)
                && let Origin::Cloud {
                    cloud_owner,
                    version,
                    automatic,
                    ..
                } = &mut row.origin
                && *cloud_owner == entry.owner
                && *version <= entry.version
            {
                if *version != entry.version {
                    row.checked = 0;
                    row.error = None;
                }
                row.expires = entry.expires;
                *version = entry.version;
                *automatic = entry.automatic;
                next.push((index, row));
                continue;
            }
            let (label, team) = entry
                .label
                .split_once(" · ")
                .unwrap_or((&entry.label, "个人云端"));
            next.push((
                usize::MAX,
                Row {
                    id: entry.id.clone(),
                    label: label.to_owned(),
                    team: team.to_owned(),
                    origin: Origin::Cloud {
                        cloud_owner: entry.owner.clone(),
                        identity: None,
                        version: entry.version,
                        automatic: entry.automatic,
                    },
                    expires: entry.expires,
                    quota: None,
                    error: None,
                    checked: 0,
                    participate: true,
                    samples: Vec::new(),
                },
            ));
        }
        next.sort_by_key(|(index, _)| *index);
        self.deck = next.into_iter().map(|(_, row)| row).collect();
    }

    fn binding_for(&self, id: &str, links: &Links) -> Result<Binding> {
        if !self.linked(links) || self.transfer.is_some() {
            return Err("个人云端未连接或正在交接");
        }
        let a = self
            .rows
            .iter()
            .find(|a| a.id == id && a.granted && a.state == "ready")
            .ok_or("此设备未获授权或登录暂不可用")?;
        // The Worker's lease path may renew inside five minutes. Background
        // quota reads must leave that decision to scheduled maintenance.
        if a.expires
            .is_none_or(|end| end <= now() + CLOUD_QUOTA_MARGIN)
        {
            return Err(if a.automatic {
                "等待个人云端续期"
            } else {
                "登录即将到期，云端已暂停续期"
            });
        }
        Ok(Binding {
            id: a.id.clone(),
            owner: a.owner.clone(),
            version: a.version,
            external: false,
            endpoint: self.endpoint.clone(),
        })
    }

    pub(super) fn visible_rows(&self) -> Vec<Value> {
        self.rows
            .iter()
            .map(|s| {
                let mut item = json!(s);
                if let Some(row) = self.deck.iter().find(|r| r.id == s.id) {
                    item["quota"] = json!(row.quota);
                    item["error"] = json!(row.error);
                }
                item
            })
            .collect()
    }
}

impl Engine {
    pub(in crate::grok) fn check_cloud(&mut self, id: &str, links: &Links) -> Result<()> {
        let remote = &self.state.remote;
        let index = remote
            .deck
            .iter()
            .position(|r| r.id == id)
            .ok_or("云端账号不可用，请同步目录")?;
        let result = remote.binding_for(id, links).and_then(|b| {
            let grant = links.api(
                &self.platform,
                "grok.lease",
                json!({"id":b.id,"owner":b.owner,"consumer":"grokbuild"}),
            )?;
            let access = grant_access(&grant, &b)?;
            local::leased_quota(access, &b.owner)
        });
        let row = &mut self.state.remote.deck[index];
        let reading = result.map(|(owner, label, team, quota)| {
            if let Origin::Cloud { identity, .. } = &mut row.origin {
                *identity = Some(owner);
            }
            if let Some(label) = label {
                row.label = label;
            }
            if let Some(team) = team {
                row.team = team;
            }
            quota
        });
        let outcome = row.record_quota(reading);
        self.save()?;
        outcome
    }

    pub(super) fn prune_cloud_pending(&mut self) {
        let s = &mut self.state;
        if let Some(id) = s.remote.cloud_binding()
            && s.groups[1].pending.as_ref().is_some_and(|p| {
                p.from.as_deref() != Some(id)
                    || !s.remote.deck.iter().any(|r| r.id == id)
                    || !s.remote.deck.iter().any(|r| r.id == p.target)
            })
        {
            s.groups[1].pending = None;
        }
    }

    // The timer can only enqueue. A confirmed switch changes the binding,
    // never projects a cloud refresh token into a native login slot.
    pub(in crate::grok) fn apply_cloud(
        &mut self,
        target: &str,
        links: &Links,
    ) -> Result<&'static str> {
        let previous = self
            .state
            .remote
            .selection
            .clone()
            .ok_or("未选择云端账号")?;
        if previous.external || previous.id == target {
            return Err("请重新选择云端账号");
        }
        let leader = self.seen.leader;
        self.directory(links)?;
        let automatic = self.state.group().pending.as_ref().is_some_and(|p| p.auto);
        self.check_cloud(&previous.id, links)?;
        self.check_cloud(target, links)?;
        if !self
            .state
            .relay_row(&previous.id)?
            .same_boundary(self.state.relay_row(target)?)
        {
            return Err("团队不同，请使用新的独立组会话");
        }
        if automatic && self.state.candidate(now()).is_none_or(|r| r.id != target) {
            return Err("接力条件已变化，请取消排队并重新查询");
        }
        let next = self.state.remote.binding_for(target, links)?;
        let dir = self.dir();
        local::check_dir(&dir)?;
        let _config = local::lock(&dir, ".authbaton-config.lock")?;
        let _primary = local::lock(&dir, "auth.json.lock")?;
        let _commit = local::lock(&dir, "auth.json.commit.lock")?;
        if !self.owns_helper(&local::config(&dir)?.1)? {
            return Err("独立组登录助手已改变");
        }
        let observed = local::cli(&self.home).and_then(|bin| local::observe(&bin, &dir));
        if observed != leader || (observed.is_none() && dir.join("leader.sock").exists()) {
            return Err("窗口组已变化，请重新核对");
        }
        self.clear_leased_cache(&dir, &previous, true)?;
        self.state.remote.selection = Some(next);
        let group = self.state.group_mut();
        group.hold = now() + 36_000;
        group.pending = None;
        self.save()?;
        Ok(if leader.is_some() {
            "已切换云端账号，请在原窗口核对登录"
        } else {
            "已切换云端账号，下次启动使用"
        })
    }
}
