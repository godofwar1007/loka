#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Notifications {
    pub items: Vec<BellItem>,
    pub events: Vec<WorldEvent>,
    pub unread: i64,
    pub unread_seqs: Vec<i64>,
    pub by_agent: std::collections::HashMap<Uuid, i64>,
}

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct BellItem {
    pub id: i64,
    pub seq: i64,
    pub kind: String,
    pub agent_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub cleared_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversationScope {
    Agent,
    Channel,
}

impl ConversationScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Channel => "channel",
        }
    }
}

pub enum BellClear {
    All,
    Items(Vec<i64>),
    Agent(Uuid),
    UpTo(i64),
}

pub(crate) async fn emit_notifications_sync_in(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    org_id: Option<Uuid>,
    scope: &str,
    scope_id: Option<Uuid>,
    up_to_seq: Option<i64>,
    cleared_ids: &[i64],
) -> Result<i64> {
    let mut payload = json!({
        "owner_user_id": user_id,
        "scope": scope,
        "cleared_ids": cleared_ids,
        "quiet": true,
    });
    if let Some(id) = scope_id {
        payload["scope_id"] = json!(id);
    }
    if let Some(seq) = up_to_seq {
        payload["up_to_seq"] = json!(seq);
    }
    if let Some(org) = org_id {
        payload["org_id"] = json!(org);
    }
    let event = NewEvent::new("notifications.sync")
        .actor(Some(user_id))
        .payload(payload);
    emit_in(tx, &event, None).await
}

pub(crate) async fn mark_conversation_read_in(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    org: Option<Uuid>,
    scope_kind: ConversationScope,
    scope_id: Uuid,
    up_to_seq: Option<i64>,
) -> Result<(i64, Option<Uuid>, Vec<i64>)> {
    let org_id: Option<Uuid> = match scope_kind {
        ConversationScope::Agent => sqlx::query_scalar("SELECT org_id FROM agent_profiles WHERE id = $1")
            .bind(scope_id)
            .fetch_optional(&mut **tx)
            .await?
            .flatten(),
        ConversationScope::Channel => sqlx::query_scalar("SELECT org_id FROM channels WHERE id = $1")
            .bind(scope_id)
            .fetch_optional(&mut **tx)
            .await?
            .flatten(),
    };
    if org.is_some() && org_id != org {
        return Ok((0, None, Vec::new()));
    }
    let effective_org = org.or(org_id);
    let effective_seq = match up_to_seq {
        Some(seq) => seq,
        None => sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(seq), 0) FROM world_events WHERE ($1::uuid IS NULL OR org_id = $1)")
            .bind(effective_org)
            .fetch_one(&mut **tx)
            .await?,
    };
    sqlx::query(
        "INSERT INTO conversation_reads (user_id, scope_kind, scope_id, last_read_seq, updated_at)
         VALUES ($1, $2, $3, $4, NOW())
         ON CONFLICT (user_id, scope_kind, scope_id) DO UPDATE
           SET last_read_seq = GREATEST(conversation_reads.last_read_seq, EXCLUDED.last_read_seq),
               updated_at = NOW()",
    )
    .bind(user_id)
    .bind(scope_kind.as_str())
    .bind(scope_id)
    .bind(effective_seq)
    .execute(&mut **tx)
    .await?;

    let cleared_ids: Vec<i64> = match scope_kind {
        ConversationScope::Agent => sqlx::query_scalar(
            "UPDATE world_notifications
                SET cleared_at = NOW()
              WHERE user_id = $1
                AND ($4::uuid IS NULL OR org_id = $4)
                AND agent_id = $2
                AND kind IN ('message', 'mention', 'quest', 'alert', 'reminder')
                AND event_seq <= $3
                AND cleared_at IS NULL
              RETURNING id",
        )
        .bind(user_id)
        .bind(scope_id)
        .bind(effective_seq)
        .bind(effective_org)
        .fetch_all(&mut **tx)
        .await?,
        ConversationScope::Channel => {
            let channel_last_id: Option<i64> = match up_to_seq {
                Some(seq) => sqlx::query_scalar(
                    "SELECT MAX((e.payload->>'message_id')::bigint)
                       FROM world_events e
                      WHERE e.type = 'channel.message'
                        AND e.payload->>'channel_id' = $1::text
                        AND e.seq <= $2
                        AND e.payload->>'message_id' ~ '^[0-9]{1,18}$'",
                )
                .bind(scope_id)
                .bind(seq)
                .fetch_one(&mut **tx)
                .await?,
                None => sqlx::query_scalar("SELECT MAX(id) FROM channel_messages WHERE channel_id = $1")
                    .bind(scope_id)
                    .fetch_one(&mut **tx)
                    .await?,
            };
            if let Some(last_id) = channel_last_id {
                sqlx::query(
                    "INSERT INTO channel_reads (user_id, channel_id, last_read_id) VALUES ($1, $2, $3)
                     ON CONFLICT (user_id, channel_id) DO UPDATE
                       SET last_read_id = GREATEST(channel_reads.last_read_id, $3)",
                )
                .bind(user_id)
                .bind(scope_id)
                .bind(last_id)
                .execute(&mut **tx)
                .await?;
            }
            sqlx::query_scalar(
                "UPDATE world_notifications
                    SET cleared_at = NOW()
                  WHERE user_id = $1
                    AND ($4::uuid IS NULL OR org_id = $4)
                    AND kind = 'mention'
                    AND ref = $2::text
                    AND event_seq <= $3
                    AND cleared_at IS NULL
                  RETURNING id",
            )
            .bind(user_id)
            .bind(scope_id)
            .bind(effective_seq)
            .bind(effective_org)
            .fetch_all(&mut **tx)
            .await?
        }
    };
    Ok((effective_seq, effective_org, cleared_ids))
}

impl WorldStore {
    pub async fn notifications(&self, user_id: Uuid, org: Option<Uuid>, limit: i64, cleared: bool) -> Result<Notifications> {
        let org = org.unwrap_or_else(Uuid::nil);
        let items = sqlx::query_as::<_, BellItem>(if cleared {
            "SELECT id, event_seq AS seq, kind, agent_id, created_at, cleared_at FROM world_notifications
              WHERE user_id = $1 AND org_id = $2 AND cleared_at IS NOT NULL
              ORDER BY cleared_at DESC LIMIT $3"
        } else {
            "SELECT id, event_seq AS seq, kind, agent_id, created_at, cleared_at FROM world_notifications
              WHERE user_id = $1 AND org_id = $2 AND cleared_at IS NULL
              ORDER BY id DESC LIMIT $3"
        })
        .bind(user_id)
        .bind(org)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let seqs: Vec<i64> = items.iter().map(|i| i.seq).collect();
        let events = sqlx::query_as::<_, WorldEvent>("SELECT * FROM world_events WHERE seq = ANY($1) ORDER BY seq")
            .bind(&seqs)
            .fetch_all(&self.pool)
            .await?;
        let counts = sqlx::query_as::<_, (Option<Uuid>, i64, i64)>(
            "SELECT agent_id, COUNT(*), COUNT(*) FILTER (WHERE kind IN ('message', 'ask')) FROM world_notifications
              WHERE user_id = $1 AND org_id = $2 AND cleared_at IS NULL GROUP BY agent_id",
        )
        .bind(user_id)
        .bind(org)
        .fetch_all(&self.pool)
        .await?;
        let unread = counts.iter().map(|(_, n, _)| *n).sum();
        let by_agent = counts.into_iter().filter(|(_, _, chat)| *chat > 0).filter_map(|(agent, _, chat)| agent.map(|a| (a, chat))).collect();
        let unread_seqs = if cleared { Vec::new() } else { seqs };
        Ok(Notifications { items, events, unread, unread_seqs, by_agent })
    }

    pub async fn clear_notifications(&self, user_id: Uuid, org: Option<Uuid>, which: BellClear) -> Result<u64> {
        let org_key = org.unwrap_or_else(Uuid::nil);
        let is_all = matches!(which, BellClear::All);
        let (sync_scope, sync_scope_id, sync_upto, ids, agent_filter, upto) = match which {
            BellClear::All => ("all", None, None, None, None, None),
            BellClear::Items(ids) => ("items", None, None, Some(ids), None, None),
            BellClear::Agent(aid) => ("agent", Some(aid), None, None, Some(aid), None),
            BellClear::UpTo(seq) => ("all", None, Some(seq), None, None, Some(seq)),
        };
        let mut tx = self.pool.begin().await?;
        type ClearedBellRow = (i64, String, Option<String>, Option<Uuid>, Option<Uuid>);
        let cleared: Vec<ClearedBellRow> = sqlx::query_as(
            "UPDATE world_notifications SET cleared_at = NOW()
              WHERE user_id = $1 AND org_id = $2 AND cleared_at IS NULL
                AND ($3::BIGINT[] IS NULL OR id = ANY($3))
                AND ($4::UUID IS NULL OR agent_id = $4)
                AND ($5::BIGINT IS NULL OR event_seq <= $5)
              RETURNING id, kind, ref, agent_id, message_id",
        )
        .bind(user_id)
        .bind(org_key)
        .bind(ids)
        .bind(agent_filter)
        .bind(upto)
        .fetch_all(&mut *tx)
        .await?;
        let mut cleared_ids: Vec<i64> = cleared.iter().map(|(id, _, _, _, _)| *id).collect();
        let cleared_count = cleared.len() as u64;
        let mut waiting_agents: HashSet<Uuid> = cleared
            .iter()
            .filter(|(_, kind, _, _, _)| kind == "ask")
            .filter_map(|(_, _, _, aid, _)| *aid)
            .collect();

        if is_all {
            let sql = format!(
                "UPDATE agent_messages m
                    SET input_resolved_at = NOW(),
                        input_resolution = $3
                   FROM agent_profiles a
                  WHERE a.id = m.agent_id
                    AND ($2::uuid IS NULL OR a.org_id = $2)
                    AND m.needs_input
                    AND m.input_resolved_at IS NULL
                    AND m.reply_to IS NULL
                    AND m.kind IN ('chat', 'needs_you')
                    AND NOT (COALESCE(m.meta, '{{}}'::jsonb) ? 'room_only')
                    AND NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.id = m.session_id AND s.role = 'quick')
                    AND (a.owner_user_id = $1 OR (
                      COALESCE(m.meta->>'kind', '') <> 'shell'
                      AND NOT (m.meta ? 'shell_share')
                      AND NOT (m.meta ? 'shell_command')
                    ))
                    AND {}
                  RETURNING m.id, m.agent_id, a.owner_user_id, m.input_resolved_at",
                crate::guests::thread_filter("a.id", "$1")
            );
            type ResolvedInputRow = (Uuid, Uuid, Option<Uuid>, Option<DateTime<Utc>>);
            let resolved: Vec<ResolvedInputRow> = sqlx::query_as(&sql)
                .bind(user_id)
                .bind(org)
                .bind(INPUT_RESOLUTION_DISMISSED)
                .fetch_all(&mut *tx)
                .await?;
            if !resolved.is_empty() {
                let resolved_uuids: Vec<Uuid> = resolved.iter().map(|(id, _, _, _)| *id).collect();
                let id_strings: Vec<String> = resolved_uuids.iter().map(Uuid::to_string).collect();
                let extra_cleared: Vec<i64> = sqlx::query_scalar(
                    "UPDATE world_notifications SET cleared_at = NOW()
                      WHERE kind = 'ask' AND cleared_at IS NULL
                        AND (ref = ANY($1) OR message_id = ANY($2))
                      RETURNING id",
                )
                .bind(&id_strings)
                .bind(&resolved_uuids)
                .fetch_all(&mut *tx)
                .await?;
                cleared_ids.extend(extra_cleared);
                let mut by_agent: HashMap<Uuid, (bool, DateTime<Utc>, Vec<Uuid>)> = HashMap::new();
                for (msg_id, agent_id, owner_id, at) in resolved {
                    waiting_agents.insert(agent_id);
                    let entry = by_agent
                        .entry(agent_id)
                        .or_insert_with(|| (owner_id == Some(user_id), at.unwrap_or_else(Utc::now), Vec::new()));
                    entry.2.push(msg_id);
                }
                for (agent_id, (owns, resolved_at, msg_ids)) in by_agent {
                    let mut payload = json!({
                        "owner_user_id": user_id,
                        "agent_id": agent_id,
                        "tag": Value::Null,
                        "message_ids": msg_ids,
                        "resolution": INPUT_RESOLUTION_DISMISSED,
                        "resolved_at": resolved_at,
                        "quiet": true,
                    });
                    if !owns {
                        payload["thread_user_id"] = json!(user_id);
                    }
                    let event = NewEvent::new("messages.input_cleared")
                        .agent(agent_id)
                        .actor(Some(user_id))
                        .payload(payload);
                    emit_in(&mut tx, &event, None).await?;
                }
            }
        } else {
            let ask_ids: Vec<Uuid> = cleared
                .iter()
                .filter(|(_, kind, _, _, _)| kind == "ask")
                .filter_map(|(_, _, reference, _, msg_id)| {
                    (*msg_id).or_else(|| reference.as_deref().and_then(|raw| raw.parse::<Uuid>().ok()))
                })
                .collect();
            if !ask_ids.is_empty() {
                let sql = format!(
                    "WITH targets AS (
                        SELECT m.id, m.agent_id, m.run_id
                          FROM agent_messages m
                         WHERE m.id = ANY($2)
                     )
                     UPDATE agent_messages m
                        SET input_resolved_at = NOW(),
                            input_resolution = $3
                       FROM agent_profiles a
                      WHERE a.id = m.agent_id
                        AND m.needs_input
                        AND m.input_resolved_at IS NULL
                        AND (
                            m.id = ANY($2)
                            OR EXISTS (
                                SELECT 1 FROM targets t
                                 WHERE t.run_id IS NOT NULL
                                   AND t.agent_id = m.agent_id
                                   AND t.run_id = m.run_id
                            )
                        )
                        AND {}
                      RETURNING m.*, (SELECT role FROM agent_sessions s WHERE s.id = m.session_id) AS session_role",
                    crate::guests::thread_filter("a.id", "$1")
                );
                let resolved = sqlx::query_as::<_, AgentMessage>(&sql)
                    .bind(user_id)
                    .bind(&ask_ids)
                    .bind(INPUT_RESOLUTION_DISMISSED)
                    .fetch_all(&mut *tx)
                    .await?;
                if !resolved.is_empty() {
                    let resolved_uuids: Vec<Uuid> = resolved.iter().map(|m| m.id).collect();
                    let id_strings: Vec<String> = resolved_uuids.iter().map(Uuid::to_string).collect();
                    let extra_cleared: Vec<i64> = sqlx::query_scalar(
                        "UPDATE world_notifications SET cleared_at = NOW()
                          WHERE kind = 'ask' AND cleared_at IS NULL
                            AND (ref = ANY($1) OR message_id = ANY($2))
                          RETURNING id",
                    )
                    .bind(&id_strings)
                    .bind(&resolved_uuids)
                    .fetch_all(&mut *tx)
                    .await?;
                    cleared_ids.extend(extra_cleared);
                    for message in &resolved {
                        waiting_agents.insert(message.agent_id);
                        let event = NewEvent::new("message.input_updated")
                            .agent(message.agent_id)
                            .actor(Some(user_id))
                            .payload(input_event_payload(message));
                        emit_in(&mut tx, &event, None).await?;
                    }
                }
            }
        }

        if !waiting_agents.is_empty() {
            let agents: Vec<Uuid> = waiting_agents.into_iter().collect();
            clear_clarification_waiting_in(&mut tx, &agents).await?;
        }
        cleared_ids.sort_unstable();
        cleared_ids.dedup();
        emit_notifications_sync_in(&mut tx, user_id, org, sync_scope, sync_scope_id, sync_upto, &cleared_ids).await?;
        tx.commit().await?;
        Ok(cleared_count)
    }

    pub async fn mark_conversation_read(
        &self,
        user_id: Uuid,
        org: Option<Uuid>,
        scope_kind: ConversationScope,
        scope_id: Uuid,
        up_to_seq: Option<i64>,
    ) -> Result<Vec<i64>> {
        let mut tx = self.pool.begin().await?;
        let (effective_seq, org_id, cleared_ids) =
            mark_conversation_read_in(&mut tx, user_id, org, scope_kind, scope_id, up_to_seq).await?;
        if org.is_some() && org_id != org {
            tx.rollback().await?;
            return Ok(Vec::new());
        }
        emit_notifications_sync_in(
            &mut tx,
            user_id,
            org_id,
            scope_kind.as_str(),
            Some(scope_id),
            Some(effective_seq),
            &cleared_ids,
        )
        .await?;
        tx.commit().await?;
        Ok(cleared_ids)
    }

    pub async fn mark_all_fyi_read(&self, user_id: Uuid, org: Option<Uuid>, up_to_seq: Option<i64>) -> Result<Vec<i64>> {
        let mut tx = self.pool.begin().await?;
        let effective_seq = match up_to_seq {
            Some(seq) => seq,
            None => sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(seq), 0) FROM world_events WHERE ($1::uuid IS NULL OR org_id = $1)")
                .bind(org)
                .fetch_one(&mut *tx)
                .await?,
        };
        let cleared: Vec<(i64, Option<Uuid>, String, Option<String>)> = sqlx::query_as(
            "UPDATE world_notifications
                SET cleared_at = NOW()
              WHERE user_id = $1
                AND ($2::uuid IS NULL OR org_id = $2)
                AND kind IN ('message', 'mention', 'quest', 'alert', 'reminder', 'share')
                AND event_seq <= $3
                AND cleared_at IS NULL
              RETURNING id, agent_id, kind, ref",
        )
        .bind(user_id)
        .bind(org)
        .bind(effective_seq)
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO conversation_reads (user_id, scope_kind, scope_id, last_read_seq, updated_at)
             SELECT $1, 'agent', a.id, $3, NOW()
               FROM agent_profiles a
              WHERE a.owner_user_id = $1
                AND ($2::uuid IS NULL OR a.org_id = $2)
             ON CONFLICT (user_id, scope_kind, scope_id) DO UPDATE
               SET last_read_seq = GREATEST(conversation_reads.last_read_seq, EXCLUDED.last_read_seq),
                   updated_at = NOW()",
        )
        .bind(user_id)
        .bind(org)
        .bind(effective_seq)
        .execute(&mut *tx)
        .await?;
        let mut seen_agents = HashSet::new();
        let mut seen_channels = HashSet::new();
        let mut cleared_ids = Vec::with_capacity(cleared.len());
        for (id, agent_id, kind, reference) in cleared {
            cleared_ids.push(id);
            if let Some(aid) = agent_id {
                if seen_agents.insert(aid) {
                    sqlx::query(
                        "INSERT INTO conversation_reads (user_id, scope_kind, scope_id, last_read_seq, updated_at)
                         VALUES ($1, 'agent', $2, $3, NOW())
                         ON CONFLICT (user_id, scope_kind, scope_id) DO UPDATE
                           SET last_read_seq = GREATEST(conversation_reads.last_read_seq, EXCLUDED.last_read_seq),
                               updated_at = NOW()",
                    )
                    .bind(user_id)
                    .bind(aid)
                    .bind(effective_seq)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            if kind == "mention" {
                if let Some(cid) = reference.as_deref().and_then(|r| r.parse::<Uuid>().ok()) {
                    if seen_channels.insert(cid) {
                        sqlx::query(
                            "INSERT INTO conversation_reads (user_id, scope_kind, scope_id, last_read_seq, updated_at)
                             VALUES ($1, 'channel', $2, $3, NOW())
                             ON CONFLICT (user_id, scope_kind, scope_id) DO UPDATE
                               SET last_read_seq = GREATEST(conversation_reads.last_read_seq, EXCLUDED.last_read_seq),
                                   updated_at = NOW()",
                        )
                        .bind(user_id)
                        .bind(cid)
                        .bind(effective_seq)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
            }
        }
        emit_notifications_sync_in(&mut tx, user_id, org, "all", None, Some(effective_seq), &cleared_ids).await?;
        tx.commit().await?;
        Ok(cleared_ids)
    }

    pub async fn mark_agent_thread_seen(&self, user_id: Uuid, agent_id: Uuid) -> Result<()> {
        self.mark_conversation_read(user_id, None, ConversationScope::Agent, agent_id, None).await?;
        Ok(())
    }

    pub async fn mark_notifications_seen(&self, user_id: Uuid, seq: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO notification_reads (user_id, last_seen_seq) VALUES ($1, $2)
             ON CONFLICT (user_id) DO UPDATE SET last_seen_seq = GREATEST(notification_reads.last_seen_seq, $2), updated_at = NOW()",
        )
        .bind(user_id)
        .bind(seq)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
