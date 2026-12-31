use anyhow::{ensure, Result};
use chrono::Utc;
use uuid::Uuid;

use crate::world::{NewEvent, WorldEvent, WorldStore};

pub const CHANNEL: &str = "world_signals";
pub const ORG_SWITCHED: &str = "org.switched";
pub const KINDS: [&str; 3] = [crate::typing::EVENT, crate::canvas::PRESENCE_EVENT, "run.live"];
pub const MAX_BYTES: usize = 7_000;

pub fn ephemeral(event_type: &str) -> bool {
    KINDS.contains(&event_type)
}

pub fn control(event_type: &str) -> bool {
    event_type == ORG_SWITCHED
}
pub fn owner_only(event: &WorldEvent) -> bool {
    event.event_type == crate::live_stream::EVENT
}

pub fn owner_allows(event: &WorldEvent, viewer: Uuid, owned: &std::collections::HashSet<Uuid>) -> bool {
    if !owner_only(event) {
        return true;
    }
    if event.payload.get("guest").and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    let Some(agent_id) = event.agent_id else {
        return false;
    };
    if !owned.contains(&agent_id) {
        return false;
    }
    event.actor_user_id.is_none_or(|owner| owner == viewer)
}

pub fn wire(event: NewEvent, org: Option<Uuid>) -> Result<WorldEvent> {
    ensure!(ephemeral(&event.event_type) || control(&event.event_type), "{} is not a live-only signal", event.event_type);
    Ok(WorldEvent {
        seq: 0,
        event_type: event.event_type,
        agent_id: event.agent_id,
        session_id: event.session_id,
        run_id: event.run_id,
        task_id: event.task_id,
        actor_user_id: event.actor_user_id,
        payload: event.payload,
        created_at: Utc::now(),
        org_id: org,
        quest_scope: None,
    })
}

pub fn encode(event: &WorldEvent) -> Result<String> {
    let text = serde_json::to_string(event)?;
    ensure!(text.len() <= MAX_BYTES, "{} signal is {} bytes, over {MAX_BYTES}", event.event_type, text.len());
    Ok(text)
}

pub fn decode(raw: &str) -> Option<WorldEvent> {
    let event = serde_json::from_str::<WorldEvent>(raw).ok()?;
    ((ephemeral(&event.event_type) || control(&event.event_type)) && event.seq == 0).then_some(event)
}

pub fn concerns(event: &WorldEvent, org: Uuid) -> bool {
    event.org_id == Some(org)
}

pub fn switches_viewer(event: &WorldEvent, viewer: Uuid, org: Uuid) -> bool {
    event.event_type == ORG_SWITCHED && event.actor_user_id == Some(viewer) && event.org_id != Some(org)
}
pub fn needs_scope(event: &WorldEvent) -> bool {
    owner_only(event)
        || event.agent_id.is_some()
        || event.payload.get("channel_id").is_some_and(|id| !id.is_null())
        || event.payload.get("thread_user_id").is_some_and(|id| !id.is_null())
}

pub async fn send<'e>(executor: impl sqlx::PgExecutor<'e>, event: NewEvent, org: Option<Uuid>) -> Result<()> {
    let text = encode(&wire(event, org)?)?;
    sqlx::query("SELECT pg_notify($1, $2)").bind(CHANNEL).bind(text).execute(executor).await?;
    Ok(())
}

pub async fn notify_org_switched<'e>(executor: impl sqlx::PgExecutor<'e>, user: Uuid, org: Uuid) -> Result<()> {
    send(
        executor,
        NewEvent::new(ORG_SWITCHED)
            .actor(Some(user))
            .payload(serde_json::json!({ "user_id": user, "org_id": org })),
        Some(org),
    )
    .await
}

impl WorldStore {
    pub async fn signal(&self, event: NewEvent, org: Option<Uuid>) -> Result<()> {
        send(self.pool(), event, org).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signals_round_trip_and_stay_live_only() {
        let org = Uuid::new_v4();
        let event = wire(NewEvent::new(crate::canvas::PRESENCE_EVENT).payload(json!({ "report_id": "r", "x": 1.0 })), Some(org)).unwrap();
        let back = decode(&encode(&event).unwrap()).unwrap();
        assert_eq!((back.seq, back.event_type.as_str(), back.org_id), (0, crate::canvas::PRESENCE_EVENT, Some(org)));
        assert!(concerns(&back, org) && !concerns(&back, Uuid::new_v4()));
        assert!(!needs_scope(&back));
        assert!(wire(NewEvent::new("report.updated"), None).is_err());
        let mut stored = back.clone();
        stored.seq = 9;
        assert!(decode(&serde_json::to_string(&stored).unwrap()).is_none());
        let typing = wire(NewEvent::new(crate::typing::EVENT).agent(Uuid::new_v4()), None).unwrap();
        assert!(needs_scope(&typing) && !concerns(&typing, org));
        let typed_org = wire(NewEvent::new(crate::typing::EVENT).agent(Uuid::new_v4()), Some(org)).unwrap();
        assert!(needs_scope(&typed_org) && concerns(&typed_org, org) && !concerns(&typed_org, Uuid::new_v4()));
        let viewer = Uuid::new_v4();
        let other_org = Uuid::new_v4();
        let switched = decode(&encode(&wire(NewEvent::new(ORG_SWITCHED).actor(Some(viewer)).payload(json!({ "user_id": viewer, "org_id": other_org })), Some(other_org)).unwrap()).unwrap()).unwrap();
        assert!(switches_viewer(&switched, viewer, org));
        assert!(!switches_viewer(&switched, viewer, other_org));
        assert!(!switches_viewer(&switched, Uuid::new_v4(), org));
        let in_thread = wire(NewEvent::new(crate::typing::EVENT).payload(json!({ "thread_user_id": org })), None).unwrap();
        assert!(needs_scope(&in_thread));
        let huge = wire(NewEvent::new(crate::typing::EVENT).payload(json!({ "agent": "x".repeat(MAX_BYTES) })), None).unwrap();
        assert!(encode(&huge).is_err());
    }

    #[test]
    fn run_live_signals_are_strictly_owner_only() {
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let agent = Uuid::new_v4();
        let org = Uuid::new_v4();
        let owned = std::collections::HashSet::from([agent]);
        let empty = std::collections::HashSet::new();

        let live = wire(
            NewEvent::new(crate::live_stream::EVENT)
                .agent(agent)
                .actor(Some(owner))
                .payload(json!({ "kind": "thinking", "delta": "step 1" })),
            Some(org),
        )
        .unwrap();
        assert!(needs_scope(&live));
        assert!(owner_allows(&live, owner, &owned));
        assert!(!owner_allows(&live, other, &empty));
        assert!(!owner_allows(&live, other, &owned));

        let guest = wire(
            NewEvent::new(crate::live_stream::EVENT)
                .agent(agent)
                .actor(Some(owner))
                .payload(json!({ "kind": "thinking", "delta": "step 1", "guest": true })),
            Some(org),
        )
        .unwrap();
        assert!(!owner_allows(&guest, owner, &owned));

        let no_agent = wire(
            NewEvent::new(crate::live_stream::EVENT)
                .actor(Some(owner))
                .payload(json!({ "kind": "thinking", "delta": "step 1" })),
            Some(org),
        )
        .unwrap();
        assert!(!owner_allows(&no_agent, owner, &owned));
    }
}
