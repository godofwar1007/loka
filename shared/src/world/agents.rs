#[allow(unused_imports)]
use super::*;

pub async fn display_name_on<'e>(executor: impl sqlx::PgExecutor<'e>, user_id: Uuid) -> Result<Option<String>> {
    Ok(sqlx::query_scalar::<_, Option<String>>("SELECT COALESCE(name, email) FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(executor)
        .await?
        .flatten())
}

pub(super) fn handle_collision(e: &sqlx::Error) -> bool {
    e.as_database_error().is_some_and(|d| {
        d.code().as_deref() == Some("23505") && matches!(d.constraint(), Some("agent_handle_taken" | "agent_profiles_slug_key"))
    })
}

pub(super) const RESERVED_HANDLES: &[&str] = &["channel", "here", "everyone", "all"];

pub fn normalize_handle(raw: &str) -> Option<String> {
    let handle = raw.trim().to_lowercase();
    let valid = !handle.is_empty()
        && handle.len() <= 64
        && handle.split('-').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()));
    valid.then_some(handle)
}

pub(super) fn event_type_patterns(types: &[String]) -> Vec<String> {
    types
        .iter()
        .map(|kind| kind.trim())
        .filter(|kind| !kind.is_empty())
        .map(|kind| match kind.strip_suffix('*') {
            Some(prefix) => format!("{}%", prefix.replace('%', "")),
            None if kind.ends_with('.') => format!("{}%", kind.replace('%', "")),
            None => kind.replace('%', ""),
        })
        .collect()
}

impl WorldStore {
    pub async fn create_agent(&self, new: NewAgent<'_>) -> Result<WorldAgent> {
        let revoked_powers = match new.revoked_powers {
            Some(list) => crate::powers::normalize(&list),
            None => crate::powers::default_revoked(),
        };
        let sql = format!(
            "INSERT INTO agent_profiles
               (slug, name, avatar_emoji, cli, model, persona, role, look, gear, visibility, owner_user_id, org_id, revoked_powers)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
             RETURNING {AGENT_COLUMNS}"
        );
        let mut agent = sqlx::query_as::<_, WorldAgent>(&sql)
            .bind(new.slug)
            .bind(new.name)
            .bind(new.avatar_emoji)
            .bind(new.cli)
            .bind(new.model)
            .bind(new.persona)
            .bind(new.role)
            .bind(new.look)
            .bind(new.gear)
            .bind(new.visibility)
            .bind(new.owner_user_id)
            .bind(new.org_id)
            .bind(&revoked_powers)
            .fetch_one(&self.pool)
            .await?;
        match crate::runners::RunnerStore::new(self.pool.clone()).assign_default_runner(agent.id).await {
            Ok(Some(runner_id)) => agent.runner_id = Some(runner_id),
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, agent_id = %agent.id, "could not pick a default device"),
        }
        Ok(agent)
    }

    pub async fn slug_taken(&self, org: Option<Uuid>, slug: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                 SELECT 1 FROM agent_profiles
                  WHERE org_id = COALESCE($2::uuid, world_only_org(), world_default_org())
                    AND world_handle_key(slug) = world_handle_key($1))
                OR EXISTS (
                 SELECT 1 FROM agent_slug_aliases
                  WHERE org_id = COALESCE($2::uuid, world_only_org(), world_default_org())
                    AND world_handle_key(slug) = world_handle_key($1))",
        )
        .bind(slug)
        .bind(org)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn can_adopt_legacy_home(&self, agent_id: Uuid, slug: &str, legacy_path: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT (
               EXISTS (SELECT 1 FROM agent_sessions WHERE agent_id = $1 AND working_dir = $3)
               OR NOT EXISTS (SELECT 1 FROM agent_profiles WHERE id <> $1 AND lower(slug) = lower($2))
             ) AND NOT EXISTS (
               SELECT 1 FROM agent_sessions WHERE agent_id <> $1 AND working_dir = $3
             )",
        )
        .bind(agent_id)
        .bind(slug)
        .bind(legacy_path)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn has_live_legacy_cli_session(&self, agent_id: Uuid, legacy_path: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
               SELECT 1 FROM agent_sessions
               WHERE agent_id = $1
                 AND status <> 'archived'
                 AND cli_session_id IS NOT NULL
                 AND (working_dir = $2 OR working_dir IS NULL)
             )",
        )
        .bind(agent_id)
        .bind(legacy_path)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn rewrite_session_working_dir(&self, agent_id: Uuid, from: &str, to: &str) -> Result<u64> {
        Ok(sqlx::query(
            "UPDATE agent_sessions SET working_dir = $3, updated_at = NOW()
             WHERE agent_id = $1 AND working_dir = $2",
        )
        .bind(agent_id)
        .bind(from)
        .bind(to)
        .execute(&self.pool)
        .await?
        .rows_affected())
    }

    pub async fn user_display_name(&self, user_id: Uuid) -> Result<Option<String>> {
        display_name_on(&self.pool, user_id).await
    }

    pub async fn notify_owner_runners(&self, owner: Option<Uuid>, org: Option<Uuid>) {
        let runners = sqlx::query_scalar::<_, Uuid>(
            "SELECT DISTINCT l.runner_id
             FROM runner_leases l
             JOIN session_runs r ON r.id = l.run_id
             JOIN agent_profiles a ON a.id = r.agent_id
             WHERE l.status = 'active'
               AND (($1::uuid IS NOT NULL AND a.owner_user_id = $1)
                 OR ($1::uuid IS NULL AND $2::uuid IS NOT NULL AND a.org_id = $2))",
        )
        .bind(owner)
        .bind(org)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        for runner_id in runners {
            let _ = sqlx::query("SELECT pg_notify('runner_jobs', $1)")
                .bind(runner_id.to_string())
                .execute(&self.pool)
                .await;
        }
    }

    pub async fn set_sent_context(&self, id: Uuid, sent: &crate::context::SentContext) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET context_sent = $2 WHERE id = $1")
            .bind(id)
            .bind(sent.to_value())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn forget_sent_context(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE agent_sessions SET context_sent = '{}'::jsonb WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn find_agent_in(&self, org: Option<Uuid>, name_or_slug: &str) -> Result<Option<WorldAgent>> {
        let name_or_slug = name_or_slug.trim().trim_start_matches('@').trim();
        let sql = format!(
            "SELECT {AGENT_COLUMNS} FROM agent_profiles
             WHERE ($2::uuid IS NULL OR agent_profiles.org_id = $2)
               AND (id::text = $1 OR lower(slug) = lower($1) OR lower(name) = lower($1)
                OR EXISTS (SELECT 1 FROM agent_slug_aliases aa
                           WHERE aa.agent_id = agent_profiles.id AND aa.org_id = agent_profiles.org_id AND lower(aa.slug) = lower($1)))
             ORDER BY (lower(slug) = lower($1)) DESC, (lower(name) = lower($1)) DESC,
                      (id::text = $1 OR lower(slug) = lower($1) OR lower(name) = lower($1)) DESC
             LIMIT 1"
        );
        let found = sqlx::query_as::<_, WorldAgent>(&sql)
            .bind(name_or_slug)
            .bind(org)
            .fetch_optional(&self.pool)
            .await?;
        if found.is_some() {
            return Ok(found);
        }
        self.main_agent_of_person(org, name_or_slug).await
    }

    async fn main_agent_of_person(&self, org: Option<Uuid>, name: &str) -> Result<Option<WorldAgent>> {
        let sql = format!(
            "SELECT {AGENT_COLUMNS} FROM agent_profiles
             WHERE ($2::uuid IS NULL OR agent_profiles.org_id = $2)
               AND agent_profiles.id IN (
                   SELECT om.main_agent_id FROM org_members om JOIN users u ON u.id = om.user_id
                   WHERE lower(u.name) = lower($1) AND om.main_agent_id IS NOT NULL
                     AND ($2::uuid IS NULL OR om.org_id = $2))
             LIMIT 2"
        );
        let mut found = sqlx::query_as::<_, WorldAgent>(&sql).bind(name).bind(org).fetch_all(&self.pool).await?;
        Ok(if found.len() == 1 { found.pop() } else { None })
    }

    pub async fn rename_handle(&self, id: Uuid, handle: &str) -> std::result::Result<HandleRename, RenameHandleError> {
        let handle = normalize_handle(handle).ok_or(RenameHandleError::Invalid)?;
        let mut tx = self.pool.begin().await?;
        let current: Option<(String, Uuid)> = sqlx::query_as("SELECT slug, org_id FROM agent_profiles WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((slug, org_id)) = current else {
            return Err(RenameHandleError::NotFound);
        };
        if slug.eq_ignore_ascii_case(&handle) {
            return Ok(HandleRename::Unchanged);
        }
        let key: String = handle.chars().filter(char::is_ascii_alphanumeric).collect();
        if RESERVED_HANDLES.contains(&key.as_str()) {
            return Err(RenameHandleError::Taken(handle));
        }
        let agent_taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM agent_profiles WHERE org_id = $3 AND world_handle_key(slug) = $1 AND id <> $2)
                OR EXISTS (SELECT 1 FROM agent_slug_aliases WHERE org_id = $3 AND world_handle_key(slug) = $1 AND agent_id <> $2)",
        )
        .bind(&key)
        .bind(id)
        .bind(org_id)
        .fetch_one(&mut *tx)
        .await?;
        if agent_taken {
            return Err(RenameHandleError::Taken(handle));
        }
        let people = crate::access::people_in_on(&mut *tx, org_id)
            .await
            .map_err(RenameHandleError::Internal)?;
        if !matches!(crate::channels::resolve_person(&people, &handle), Err(crate::channels::PersonMatchError::NotFound)) {
            return Err(RenameHandleError::Taken(handle));
        }
        if let Err(e) = sqlx::query("UPDATE agent_profiles SET slug = $2, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .bind(&handle)
            .execute(&mut *tx)
            .await
        {
            return Err(if handle_collision(&e) { RenameHandleError::Taken(handle) } else { e.into() });
        }
        sqlx::query("DELETE FROM agent_slug_aliases WHERE org_id = $1 AND agent_id = $2 AND world_handle_key(slug) = world_handle_key($3)")
            .bind(org_id)
            .bind(id)
            .bind(&handle)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO agent_slug_aliases (org_id, slug, agent_id) VALUES ($1, $2, $3)
             ON CONFLICT (org_id, slug) DO UPDATE SET agent_id = EXCLUDED.agent_id",
        )
        .bind(org_id)
        .bind(&slug)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(HandleRename::Renamed { from: slug, to: handle })
    }

    pub async fn main_agent_for(&self, owner: Uuid) -> Result<Option<WorldAgent>> {
        let sql = format!(
            "SELECT {AGENT_COLUMNS} FROM agent_profiles
             WHERE id = COALESCE(
               (SELECT m.main_agent_id FROM org_members m WHERE m.user_id = $1 AND m.org_id = world_active_org($1)),
               (SELECT u.main_agent_id FROM users u WHERE u.id = $1 AND world_active_org($1) IS NULL))"
        );
        Ok(sqlx::query_as::<_, WorldAgent>(&sql).bind(owner).fetch_optional(&self.pool).await?)
    }

    pub async fn main_agent_for_in_org(&self, owner: Uuid, org: Uuid) -> Result<Option<WorldAgent>> {
        let sql = format!(
            "SELECT {AGENT_COLUMNS} FROM agent_profiles
             WHERE org_id = $2 AND id = COALESCE(
               (SELECT m.main_agent_id FROM org_members m WHERE m.user_id = $1 AND m.org_id = $2),
               (SELECT u.main_agent_id FROM users u WHERE u.id = $1))"
        );
        Ok(sqlx::query_as::<_, WorldAgent>(&sql).bind(owner).bind(org).fetch_optional(&self.pool).await?)
    }

    pub async fn set_main_agent(&self, owner: Uuid, agent_id: Uuid) -> Result<()> {
        sqlx::query("UPDATE users SET main_agent_id = $2 WHERE id = $1")
            .bind(owner)
            .bind(agent_id)
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "UPDATE org_members m SET main_agent_id = $2
             FROM agent_profiles a WHERE a.id = $2 AND m.org_id = a.org_id AND m.user_id = $1",
        )
        .bind(owner)
        .bind(agent_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn has_subscriptions(&self, agent_id: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM agent_subscriptions WHERE agent_id = $1)")
            .bind(agent_id)
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn subscribe(&self, agent_id: Uuid, event_types: &[&str]) -> Result<()> {
        for t in event_types {
            sqlx::query(
                "INSERT INTO agent_subscriptions (agent_id, event_type) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(agent_id)
            .bind(t)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    pub async fn unsubscribe(&self, agent_id: Uuid, event_type: &str) -> Result<()> {
        sqlx::query("DELETE FROM agent_subscriptions WHERE agent_id = $1 AND event_type = $2")
            .bind(agent_id)
            .bind(event_type)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_subscriptions(&self, agent_id: Uuid, add: &[String], remove: &[String]) -> Result<Vec<String>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM agent_subscriptions WHERE agent_id = $1 AND event_type = ANY($2) AND match = '{}'::jsonb AND task_id IS NULL")
            .bind(agent_id)
            .bind(remove)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO agent_subscriptions (agent_id, event_type) SELECT $1, t FROM UNNEST($2::text[]) t ON CONFLICT DO NOTHING",
        )
        .bind(agent_id)
        .bind(add)
        .execute(&mut *tx)
        .await?;
        let current = sqlx::query_scalar::<_, String>(
            "SELECT event_type FROM agent_subscriptions WHERE agent_id = $1 AND match = '{}'::jsonb AND task_id IS NULL ORDER BY event_type",
        )
        .bind(agent_id)
        .fetch_all(&mut *tx)
        .await?;
        if current.len() > SUBSCRIPTIONS_MAX {
            anyhow::bail!("at most {SUBSCRIPTIONS_MAX} subscriptions per agent");
        }
        tx.commit().await?;
        Ok(current)
    }

    pub async fn inbox_settle_secs(&self, agent_id: Option<Uuid>, local_only: bool) -> Result<Option<f64>> {
        Ok(sqlx::query_scalar::<_, Option<f64>>(&format!(
            "SELECT MIN(wait)::float8 FROM (
               SELECT EXTRACT(EPOCH FROM LEAST(MAX(i.created_at) + make_interval(secs => {SLACK_SETTLE_SECS}),
                                               MIN(i.created_at) + make_interval(secs => {SLACK_SETTLE_MAX_SECS})) - NOW()) AS wait
               FROM agent_inbox i JOIN agent_profiles a ON a.id = i.agent_id
               WHERE i.status = 'pending' AND {SETTLING_KINDS}
                 AND ($1::uuid IS NULL OR i.agent_id = $1)
                 AND (NOT $2 OR a.runner_id IS NULL)
               GROUP BY i.agent_id
             ) w WHERE wait > 0"
        ))
        .bind(agent_id)
        .bind(local_only)
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn subscriptions(&self, agent_id: Uuid) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar::<_, String>(
            "SELECT event_type FROM agent_subscriptions WHERE agent_id = $1 AND match = '{}'::jsonb AND task_id IS NULL ORDER BY event_type",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn hidden_channels(&self, user: Option<Uuid>, agent: Option<Uuid>) -> Result<HashSet<Uuid>> {
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT c.id FROM channels c
             WHERE c.kind <> 'channel'
               AND NOT EXISTS (SELECT 1 FROM channel_members m WHERE m.channel_id = c.id
                               AND ((m.member_kind = 'user' AND m.member_id = $1) OR (m.member_kind = 'agent' AND m.member_id = $2)))",
        )
        .bind(user)
        .bind(agent)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect())
    }

    pub async fn hidden_channels_among(&self, user: Option<Uuid>, agent: Option<Uuid>, events: &[WorldEvent]) -> Result<HashSet<Uuid>> {
        let ids: Vec<Uuid> = events.iter().filter_map(WorldEvent::channel_id).collect::<HashSet<_>>().into_iter().collect();
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT c.id FROM channels c
             WHERE c.id = ANY($3) AND c.kind <> 'channel'
               AND NOT EXISTS (SELECT 1 FROM channel_members m WHERE m.channel_id = c.id
                               AND ((m.member_kind = 'user' AND m.member_id = $1) OR (m.member_kind = 'agent' AND m.member_id = $2)))",
        )
        .bind(user)
        .bind(agent)
        .bind(&ids)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect())
    }

    pub async fn runner_owner(&self, runner_id: Uuid) -> Result<Option<Uuid>> {
        Ok(sqlx::query_scalar::<_, Uuid>("SELECT owner_user_id FROM world_runners WHERE id = $1")
            .bind(runner_id)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn effort_catalog_for(&self, agent_id: Uuid, capabilities: Option<&Value>) -> Result<crate::effort::EffortCatalog> {
        let mut catalog = capabilities.map(crate::effort::EffortCatalog::from_capabilities).unwrap_or_default();
        if let Some(config) = self.omp_config(agent_id).await? {
            crate::omp_config::merge_efforts(&config, &mut catalog);
        }
        Ok(catalog)
    }

    pub async fn update_agent(&self, id: Uuid, u: &AgentUpdate) -> Result<Option<WorldAgent>> {
        let sql = format!(
            "UPDATE agent_profiles SET
               name = COALESCE($2, name), persona = COALESCE($3, persona), cli = COALESCE($4, cli),
               model = COALESCE($5, model), avatar_emoji = COALESCE($6, avatar_emoji),
               look = COALESCE($7, look), gear = COALESCE($8, gear), visibility = COALESCE($9, visibility),
               tags = COALESCE($10, tags), expertise = COALESCE($11, expertise),
               revoked_powers = COALESCE($12, revoked_powers),
               approval_mode = COALESCE($13, approval_mode),
               reviewer = CASE WHEN $14::jsonb IS NULL THEN reviewer WHEN $14::jsonb = 'null'::jsonb THEN NULL ELSE $14::jsonb END,
               daily_budget_usd = CASE WHEN $15::jsonb IS NULL THEN daily_budget_usd
                                       WHEN jsonb_typeof($15::jsonb) <> 'number' OR ($15::jsonb #>> '{{}}')::float8 <= 0 THEN NULL
                                       ELSE ($15::jsonb #>> '{{}}')::float8 END,
               daily_token_budget = CASE WHEN $16::jsonb IS NULL THEN daily_token_budget
                                         WHEN jsonb_typeof($16::jsonb) <> 'number' OR ($16::jsonb #>> '{{}}')::float8 < 1 THEN NULL
                                         ELSE round(($16::jsonb #>> '{{}}')::float8)::int8 END,
              quest_context = COALESCE($17, quest_context),
              asking = COALESCE($18, asking),
              crew_variants = COALESCE($19, crew_variants),
              reasoning_effort = CASE WHEN $20::jsonb IS NULL THEN reasoning_effort
                                      WHEN $20::jsonb = 'null'::jsonb THEN NULL
                                      ELSE $20::jsonb #>> '{{}}' END,
              updated_at = NOW()
            WHERE id = $1 RETURNING {AGENT_COLUMNS}"
        );
        let trim = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let visibility = trim(&u.visibility);
        let effort_patch = match &u.reasoning_effort {
            None => None,
            Some(serde_json::Value::Null) => Some(serde_json::Value::Null),
            Some(serde_json::Value::String(raw)) => {
                let trimmed = raw.trim().to_ascii_lowercase();
                if trimmed.is_empty() || matches!(trimmed.as_str(), "default" | "inherit" | "none" | "auto") {
                    Some(serde_json::Value::Null)
                } else if crate::backends::AGENT_REASONING_EFFORTS.contains(&trimmed.as_str()) {
                    Some(serde_json::Value::String(trimmed))
                } else {
                    None
                }
            }
            Some(_) => None,
        };
        let save = || {
            sqlx::query_as::<_, WorldAgent>(&sql)
                .bind(id)
                .bind(trim(&u.name))
                .bind(trim(&u.persona))
                .bind(trim(&u.cli))
                .bind(trim(&u.model))
                .bind(trim(&u.avatar_emoji))
                .bind(&u.look)
                .bind(&u.gear)
                .bind(visibility.clone())
                .bind(u.tags.as_ref().map(|t| crate::expertise::merge_tags(&[], t)))
                .bind(trim(&u.expertise))
                .bind(u.revoked_powers.as_ref().map(|p| crate::powers::normalize(p)))
                .bind(trim(&u.approval_mode))
                .bind(&u.reviewer)
                .bind(&u.daily_budget_usd)
                .bind(&u.daily_token_budget)
                .bind(u.quest_context.as_deref().and_then(|c| crate::context::QuestContext::parse(c).ok()).map(|c| c.as_str()))
                .bind(u.asking.as_deref().and_then(|a| crate::quest_questions::Asking::parse(a).ok()).map(|a| a.as_str()))
                .bind(u.crew_variants.as_deref().and_then(|v| crate::quest_questions::clean_crew_variants(v, None).ok()))
                .bind(&effort_patch)
        };
        let cli_or_model_changed = trim(&u.cli).is_some() || trim(&u.model).is_some();
        let clamp_needed = cli_or_model_changed || effort_patch.is_some();
        if visibility.is_none() && !clamp_needed {
            return Ok(save().fetch_optional(&self.pool).await?);
        }
        let mut tx = self.pool.begin().await?;
        if visibility.is_some() {
            if let Some(org) = sqlx::query_scalar::<_, Uuid>("SELECT org_id FROM agent_profiles WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
            {
                crate::orgs::lock_org_parent(&mut tx, org).await?;
            }
        }
        let mut updated = save().fetch_optional(&mut *tx).await?;
        if clamp_needed {
            if let Some(agent) = updated.as_mut() {
                agent.reasoning_effort = clamp_agent_efforts_in(&mut tx, id, &agent.cli, &agent.model, None).await?;
            }
        }
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn me(&self, user_id: Uuid) -> Result<Option<MeRow>> {
        Ok(sqlx::query_as::<_, MeRow>("SELECT id, name, email, main_agent_id, status_emoji, status_text, before_big_work FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn before_big_work(&self, user_id: Uuid) -> Result<BeforeBigWork> {
        let value = sqlx::query_scalar::<_, String>("SELECT before_big_work FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(value.as_deref().and_then(BeforeBigWork::parse).unwrap_or_default())
    }

    pub async fn agent_before_big_work(&self, agent: &WorldAgent) -> Result<BeforeBigWork> {
        match agent.owner_user_id {
            Some(owner) => self.before_big_work(owner).await,
            None => Ok(BeforeBigWork::default()),
        }
    }

    pub async fn set_before_big_work(&self, user_id: Uuid, value: BeforeBigWork) -> Result<()> {
        sqlx::query("UPDATE users SET before_big_work = $2 WHERE id = $1")
            .bind(user_id)
            .bind(value.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_user_status(&self, user_id: Uuid, emoji: Option<&str>, text: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE users SET status_emoji = $2, status_text = $3 WHERE id = $1")
            .bind(user_id)
            .bind(emoji)
            .bind(text)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_user_name(&self, user_id: Uuid, name: &str) -> Result<()> {
        sqlx::query("UPDATE users SET name = $2 WHERE id = $1")
            .bind(user_id)
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(crate) async fn wake_resumed_agents(&self, agents: &[Uuid]) -> Result<()> {
        if agents.is_empty() {
            return Ok(());
        }
        for id in agents {
            sqlx::query("SELECT pg_notify($1, $2), pg_notify($3, $2)")
                .bind(CHANNEL_INBOX)
                .bind(id.to_string())
                .bind(CHANNEL_RUNS)
                .execute(&self.pool)
                .await?;
        }
        let runners: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT runner_id FROM (
               SELECT runner_id FROM agent_profiles WHERE id = ANY($1) AND runner_id IS NOT NULL
               UNION
               SELECT runner_id FROM session_runs WHERE agent_id = ANY($1) AND status = 'queued' AND runner_id IS NOT NULL
             ) target",
        )
        .bind(agents)
        .fetch_all(&self.pool)
        .await?;
        for runner in runners {
            sqlx::query("SELECT pg_notify($1, $2)")
                .bind(crate::runners::CHANNEL_RUNNER_JOBS)
                .bind(runner.to_string())
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn set_paused(&self, id: Uuid, reason: Option<&str>) -> Result<bool> {
        let changed = sqlx::query(
            "UPDATE agent_profiles SET paused_reason = $2, updated_at = NOW()
             WHERE id = $1 AND paused_reason IS DISTINCT FROM $2",
        )
        .bind(id)
        .bind(reason)
        .execute(&self.pool)
        .await?
        .rows_affected()
            > 0;
        if changed && reason.is_none() {
            self.wake_resumed_agents(&[id]).await?;
        }
        Ok(changed)
    }

    pub async fn release_budget_pauses(&self, agent_id: Option<Uuid>) -> Result<Vec<Uuid>> {
        let released = sqlx::query_scalar::<_, Uuid>(
            "UPDATE agent_profiles SET paused_reason = NULL, budget_paused_on = NULL, updated_at = NOW()
             WHERE budget_paused_on IS NOT NULL AND ($1::uuid IS NULL OR id = $1)
               AND starts_with(COALESCE(paused_reason, ''), 'Daily budget of')
               AND (budget_paused_on < (NOW() AT TIME ZONE 'UTC')::date
                    OR world_agent_over_budget(id) IS NULL)
             RETURNING id",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?;
        self.wake_resumed_agents(&released).await?;
        for id in &released {
            self.emit(
                NewEvent::new("agent.resumed").agent(*id).payload(serde_json::json!({ "reason": "daily budget reset" })),
                None,
            )
            .await?;
        }
        Ok(released)
    }

    pub async fn pause_for_rejected_key(&self, agent: &WorldAgent, error: &str) -> Result<bool> {
        if !crate::cli_errors::is_rejected_key(error) {
            return Ok(false);
        }
        let config = if agent.cli == "omp" { self.omp_config(agent.id).await? } else { None };
        let key = crate::providers::model_key_label(&agent.cli, &agent.model, config.as_deref());
        let reason = format!("{KEY_REJECTED_PAUSE}: {key}");
        let paused = sqlx::query(
            "UPDATE agent_profiles SET paused_reason = $2, updated_at = NOW()
             WHERE id = $1 AND paused_reason IS NULL",
        )
        .bind(agent.id)
        .bind(&reason)
        .execute(&self.pool)
        .await?
        .rows_affected()
            > 0;
        if !paused {
            return Ok(false);
        }
        let text = format!(
            "Its model key was rejected ({key}), so it is paused with its schedules and heartbeat instead of retrying. Update or re-equip the key in Settings > Keys and it resumes on its own, or resume it by hand once the CLI login on its device is fixed."
        );
        self.emit(
            NewEvent::new("agent.paused").agent(agent.id).payload(serde_json::json!({ "name": agent.name, "reason": reason })),
            None,
        )
        .await?;
        self.emit(
            NewEvent::new("attention.requested").agent(agent.id).payload(serde_json::json!({
                "text": text,
                "agent": agent.name,
                "reason": KEY_REJECTED_REASON,
                "key": key,
                "choices": [],
            })),
            None,
        )
        .await?;
        Ok(true)
    }

    pub async fn release_key_pauses(&self, owner: Uuid, agent_id: Option<Uuid>, key: Option<&str>) -> Result<Vec<Uuid>> {
        let released = sqlx::query_scalar::<_, Uuid>(
            "UPDATE agent_profiles SET paused_reason = NULL, updated_at = NOW()
             WHERE owner_user_id = $1 AND ($2::uuid IS NULL OR id = $2)
               AND starts_with(COALESCE(paused_reason, ''), $3)
               AND ($4::text IS NULL OR strpos(paused_reason, $4) > 0)
             RETURNING id",
        )
        .bind(owner)
        .bind(agent_id)
        .bind(KEY_REJECTED_PAUSE)
        .bind(key)
        .fetch_all(&self.pool)
        .await?;
        self.wake_resumed_agents(&released).await?;
        for id in &released {
            self.emit(
                NewEvent::new("agent.resumed").agent(*id).payload(serde_json::json!({ "reason": "model key updated" })),
                None,
            )
            .await?;
        }
        Ok(released)
    }

    pub async fn delete_agent(&self, id: Uuid) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let Some(org) = sqlx::query_scalar::<_, Uuid>("SELECT org_id FROM agent_profiles WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            tx.commit().await?;
            return Ok(0);
        };
        crate::orgs::lock_org_parent(&mut tx, org).await?;
        sqlx::query(
            "SELECT world_quest_changed(id, 'details') FROM agent_tasks WHERE assigned_agent_id = $1 AND org_id = $2",
        )
        .bind(id)
        .bind(org)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM channel_members WHERE member_kind = 'agent' AND member_id = $1").bind(id).execute(&mut *tx).await?;
        let deleted = sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(id).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        Ok(deleted)
    }

    pub async fn list_agents(&self) -> Result<Vec<WorldAgent>> {
        let sql = format!("SELECT {AGENT_COLUMNS} FROM agent_profiles ORDER BY created_at");
        Ok(sqlx::query_as::<_, WorldAgent>(&sql).fetch_all(&self.pool).await?)
    }

    pub async fn list_agents_in(&self, org: Option<Uuid>) -> Result<Vec<WorldAgent>> {
        let sql = format!("SELECT {AGENT_COLUMNS} FROM agent_profiles WHERE agent_profiles.org_id = $1 ORDER BY created_at");
        Ok(sqlx::query_as::<_, WorldAgent>(&sql).bind(org).fetch_all(&self.pool).await?)
    }

    pub async fn get_agent(&self, id: Uuid) -> Result<Option<WorldAgent>> {
        let sql = format!("SELECT {AGENT_COLUMNS} FROM agent_profiles WHERE id = $1");
        Ok(sqlx::query_as::<_, WorldAgent>(&sql).bind(id).fetch_optional(&self.pool).await?)
    }

    pub async fn set_agent_status(&self, id: Uuid, status: &str, detail: Option<&str>) -> Result<()> {
        let changed = sqlx::query(
            "UPDATE agent_profiles SET status = $2, status_detail = $3, updated_at = NOW()
             WHERE id = $1 AND (status IS DISTINCT FROM $2 OR status_detail IS DISTINCT FROM $3)",
        )
        .bind(id)
        .bind(status)
        .bind(detail)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if changed > 0 {
            self.emit(
                NewEvent::new("agent.status")
                    .agent(id)
                    .payload(serde_json::json!({ "status": status, "detail": detail })),
                None,
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) async fn clear_clarification_waiting(&self, agents: &[Uuid]) -> Result<()> {
        if agents.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        clear_clarification_waiting_in(&mut tx, agents).await?;
        tx.commit().await?;
        Ok(())
    }

}

pub(crate) async fn clear_clarification_waiting_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    agents: &[Uuid],
) -> Result<()> {
    for agent_id in agents {
        let reset = sqlx::query_scalar::<_, Uuid>(
            "UPDATE agent_profiles SET status = 'idle', status_detail = NULL, updated_at = NOW()
             WHERE id = $1 AND status = 'waiting'
               AND NOT EXISTS (
                 SELECT 1 FROM agent_sessions
                 WHERE agent_id = $1 AND plan_state = 'clarifying' AND status <> 'archived'
               )
               AND NOT EXISTS (
                 SELECT 1 FROM world_notifications
                 WHERE agent_id = $1 AND kind = 'ask' AND cleared_at IS NULL
               ) RETURNING id",
        )
        .bind(agent_id)
        .fetch_optional(&mut **tx)
        .await?;
        if reset.is_some() {
            let event = NewEvent::new("agent.status")
                .agent(*agent_id)
                .payload(json!({ "status": "idle", "detail": null }));
            emit_in(tx, &event, None).await?;
        }
    }
    Ok(())
}
pub(crate) async fn clamp_agent_efforts_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    agent_id: Uuid,
    cli: &str,
    model: &str,
    catalog_override: Option<&crate::effort::EffortCatalog>,
) -> Result<Option<String>> {
    let mut catalog = match catalog_override {
        Some(existing) => existing.clone(),
        None => {
            let caps: Option<Value> = sqlx::query_scalar(
                "SELECT r.capabilities FROM agent_profiles a
                 JOIN world_runners r ON r.id = a.runner_id
                 WHERE a.id = $1 AND r.status <> 'revoked'",
            )
            .bind(agent_id)
            .fetch_optional(&mut **tx)
            .await?;
            caps.as_ref().map(crate::effort::EffortCatalog::from_capabilities).unwrap_or_default()
        }
    };
    if let Some(config) = sqlx::query_scalar::<_, String>("SELECT config FROM agent_omp_configs WHERE agent_id = $1")
        .bind(agent_id)
        .fetch_optional(&mut **tx)
        .await?
    {
        crate::omp_config::merge_efforts(&config, &mut catalog);
    }

    let current_profile_effort: Option<String> = sqlx::query_scalar(
        "SELECT reasoning_effort FROM agent_profiles WHERE id = $1",
    )
    .bind(agent_id)
    .fetch_optional(&mut **tx)
    .await?
    .flatten();
    let clamped_profile_effort = crate::effort::clamp_effort_with_catalog(cli, model, current_profile_effort.as_deref(), &catalog);
    if clamped_profile_effort != current_profile_effort {
        sqlx::query("UPDATE agent_profiles SET reasoning_effort = $2, updated_at = NOW() WHERE id = $1")
            .bind(agent_id)
            .bind(&clamped_profile_effort)
            .execute(&mut **tx)
            .await?;
    }

    let inbox_rows: Vec<(i64, serde_json::Value)> = sqlx::query_as(
        "SELECT id, payload FROM agent_inbox
         WHERE agent_id = $1 AND status = 'pending' AND jsonb_typeof(payload->'options') = 'object' AND payload->'options' ? 'effort'",
    )
    .bind(agent_id)
    .fetch_all(&mut **tx)
    .await?;
    for (row_id, mut payload) in inbox_rows {
        let current = payload
            .pointer("/options/effort")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let clamped = crate::effort::clamp_effort_with_catalog(cli, model, current.as_deref(), &catalog);
        if clamped != current {
            if let Some(options) = payload.get_mut("options").and_then(serde_json::Value::as_object_mut) {
                match clamped {
                    Some(next) => {
                        options.insert("effort".into(), serde_json::Value::String(next));
                    }
                    None => {
                        options.remove("effort");
                    }
                }
            }
            sqlx::query("UPDATE agent_inbox SET payload = $2 WHERE id = $1")
                .bind(row_id)
                .bind(&payload)
                .execute(&mut **tx)
                .await?;
        }
    }

    let session_rows: Vec<(Uuid, String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT id, backend, model, asked_by FROM agent_sessions
         WHERE agent_id = $1 AND status <> 'archived' AND asked_by IS NOT NULL AND asked_by ? 'effort'",
    )
    .bind(agent_id)
    .fetch_all(&mut **tx)
    .await?;
    for (session_id, backend, session_model, mut asked_by) in session_rows {
        let current = asked_by.get("effort").and_then(serde_json::Value::as_str).map(str::to_string);
        let clamped = crate::effort::clamp_effort_with_catalog(&backend, &session_model, current.as_deref(), &catalog);
        if clamped != current {
            if let Some(obj) = asked_by.as_object_mut() {
                match clamped {
                    Some(next) => {
                        obj.insert("effort".into(), serde_json::Value::String(next));
                    }
                    None => {
                        obj.remove("effort");
                    }
                }
            }
            sqlx::query("UPDATE agent_sessions SET asked_by = $2, updated_at = NOW() WHERE id = $1")
                .bind(session_id)
                .bind(&asked_by)
                .execute(&mut **tx)
                .await?;
        }
    }

    let task_rows: Vec<(Uuid, serde_json::Value, i16, serde_json::Value)> = sqlx::query_as(
        "SELECT id, persistent_config, attempts, attempt_variants FROM agent_tasks
         WHERE assigned_agent_id = $1 AND status NOT IN ('done', 'failed', 'cancelled')
           AND persistent_config ? 'reasoning_effort'",
    )
    .bind(agent_id)
    .fetch_all(&mut **tx)
    .await?;
    for (task_id, mut config, attempts, attempt_variants) in task_rows {
        let single_variant = (attempts == 1)
            .then(|| attempt_variants.as_array().and_then(|arr| arr.first()))
            .flatten();
        let task_cli = single_variant
            .and_then(|v| v.get("cli"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or(cli);
        let task_model = single_variant
            .and_then(|v| v.get("model"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or(model);
        let current = config.get("reasoning_effort").and_then(serde_json::Value::as_str).map(str::to_string);
        let clamped = crate::effort::clamp_effort_with_catalog(task_cli, task_model, current.as_deref(), &catalog);
        if clamped != current {
            if let Some(obj) = config.as_object_mut() {
                match clamped {
                    Some(next) => {
                        obj.insert("reasoning_effort".into(), serde_json::Value::String(next));
                    }
                    None => {
                        obj.remove("reasoning_effort");
                    }
                }
            }
            sqlx::query("UPDATE agent_tasks SET persistent_config = $2, updated_at = NOW() WHERE id = $1")
                .bind(task_id)
                .bind(&config)
                .execute(&mut **tx)
                .await?;
        }
    }
    Ok(clamped_profile_effort)
}
