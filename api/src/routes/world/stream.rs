#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct EventsQuery {
    pub(super) after: Option<i64>,
    pub(super) agent_id: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

pub async fn list_events(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Query(q): Query<EventsQuery>,
) -> Result<Json<Vec<WorldEvent>>, StatusCode> {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let events = match q.after {
        Some(after) => state.world.events_since_in(viewer.org(), after, limit).await,
        None => state.world.recent_events_in(Some(viewer.org()), q.agent_id, limit).await,
    }
    .map_err(internal)?;
    let hidden = state.world.hidden_agents(&viewer).await.map_err(internal)?;
    let owned = state.world.owned_agent_ids(user.0).await.map_err(internal)?;
    let channels = state.world.hidden_channels_among(Some(user.0), None, &events).await.map_err(internal)?;
    let room_ids: Vec<Uuid> = events.iter().filter_map(loka_shared::rooms::scoped_room).collect();
    let part_ids: Vec<Uuid> = events.iter().filter_map(loka_shared::rooms::scoped_part).collect();
    let open_rooms = state.world.open_rooms(&room_ids, &viewer).await.map_err(internal)?;
    let open_parts = state.world.open_tasks(&part_ids, &viewer).await.map_err(internal)?;
    Ok(Json(
        events
            .into_iter()
            .filter_map(|event| {
                visible_event(event, user.0, &hidden, &owned, viewer.role == Role::Admin, &channels, &open_rooms, &open_parts)
            })
            .collect(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn visible_event(
    event: WorldEvent,
    viewer: Uuid,
    hidden: &[Uuid],
    owned: &HashSet<Uuid>,
    admin: bool,
    channels: &HashSet<Uuid>,
    open_rooms: &HashSet<Uuid>,
    open_parts: &HashSet<Uuid>,
) -> Option<WorldEvent> {
    if loka_shared::signals::owner_only(&event) && !loka_shared::signals::owner_allows(&event, viewer, owned) {
        return None;
    }
    let room = loka_shared::rooms::scoped_room(&event);
    let part = loka_shared::rooms::scoped_part(&event);
    let hidden_subject = event.agent_id.is_some_and(|agent| hidden.contains(&agent)) && !loka_shared::event_scope::board_member(&event, viewer);
    let routes_card = loka_shared::event_scope::audience_scoped_card_invalidation(&event)
        && event.quest_scope.is_some()
        && loka_shared::event_scope::quest_scope_allows(&event, viewer);
    if (hidden_subject && room.is_none() && !routes_card && !loka_shared::event_scope::creator_can_refresh(&event, viewer))
        || room.is_some_and(|room| !open_rooms.contains(&room))
        || part.is_some_and(|part| !open_parts.contains(&part))
        || loka_shared::slack::hidden_from(&event, viewer)
        || loka_shared::loka::hidden_from(&event, viewer)
        || loka_shared::shell::hidden_from(&event, owned)
        || (room.is_none() && loka_shared::event_scope::private_from_admin(&event, viewer, owned, admin))
        || event.in_channel(channels)
    {
        return None;
    }
    Some(loka_shared::event_scope::card_invalidation_for_viewer(event, viewer, hidden_subject, admin))
}

pub(super) fn last_seen(after: Option<i64>, headers: &axum::http::HeaderMap) -> Option<i64> {
    let header: Option<i64> = headers.get("last-event-id").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
    match (after, header) {
        (Some(query), Some(header)) => Some(query.max(header)),
        (query, header) => query.or(header),
    }
}

pub(super) fn wire_event(event: &loka_shared::world::WorldEvent, replay_until: Option<i64>) -> Option<String> {
    let mut value = serde_json::to_value(event).ok()?;
    if replay_until.is_some_and(|head| event.seq <= head) {
        value["replayed"] = json!(true);
    }
    serde_json::to_string(&value).ok()
}

pub async fn stream(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(scope): Extension<Viewer>,
    Query(q): Query<EventsQuery>,
    headers: axum::http::HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
    let viewer = user.0;
    let org = scope.org();
    let mut resync = None;
    let mut replay_until = None;
    let mut cursor = match last_seen(q.after, &headers) {
        Some(after) => match state.world.replay_gap(org, after, loka_shared::world::REPLAY_MAX_EVENTS).await.map_err(internal)?.resume_from(after) {
            loka_shared::world::Resume::Replay(from) => {
                replay_until = state.world.recent_events_in(Some(org), None, 1).await.map_err(internal)?.last().map(|e| e.seq);
                from
            }
            loka_shared::world::Resume::Resync(head) => {
                resync = Some(head);
                head
            }
        },
        None => state
            .world
            .recent_events_in(Some(org), None, 1)
            .await
            .map_err(internal)?
            .last()
            .map(|e| e.seq)
            .unwrap_or(0),
    };
    let mut rx = state.world_tx.subscribe();
    let mut signals = state.signal_tx.subscribe();
    let store = state.world.clone();
    let stream = async_stream::stream! {
        let mut member_checked = tokio::time::Instant::now();
        let _open = crate::metrics::Open::new("world");
        if let Some(head) = resync {
            yield Ok::<Event, Infallible>(Event::default().event("resync").data(json!({ "head": head }).to_string()));
        }
        loop {
            match store.events_since_in(org, cursor, 500).await {
                Ok(events) if events.is_empty() => {}
                Ok(events) => {
                    let room_ids: Vec<Uuid> = events.iter().filter_map(loka_shared::rooms::scoped_room).collect();
                    let part_ids: Vec<Uuid> = events.iter().filter_map(loka_shared::rooms::scoped_part).collect();
                    let (role, active_org, channels, owned) = tokio::join!(
                        store.role_in_org(viewer, Some(org)),
                        store.active_org_of(viewer),
                        store.hidden_channels_among(Some(viewer), None, &events),
                        store.owned_agent_ids(viewer),
                    );
                    let current = match (role, active_org) {
                        (Ok(Some(role)), Ok(active)) if active == Some(org) => {
                            member_checked = tokio::time::Instant::now();
                            Viewer { role: role.ladder(), org_role: Some(role), ..scope.clone() }
                        }
                        (Ok(Some(_)), Ok(_)) => {
                            yield Ok::<Event, Infallible>(
                                Event::default().event("resync").data(json!({ "head": 0, "reason": "org_switched" }).to_string()),
                            );
                            break;
                        }
                        (Ok(None), _) => break,
                        (Err(e), _) | (_, Err(e)) => {
                            warn!(error = %e, "world stream membership check failed");
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            continue;
                        }
                    };
                    let (hidden, open_rooms, open_parts) = tokio::join!(
                        store.hidden_agents(&current),
                        store.open_rooms(&room_ids, &current),
                        store.open_tasks(&part_ids, &current),
                    );
                    let scoped = channels.and_then(|channels| Ok((channels, owned?, hidden?, open_rooms?, open_parts?)));
                    let (channels, owned, hidden, open_rooms, open_parts) = match scoped {
                        Ok(scoped) => scoped,
                        Err(e) => {
                            warn!(error = %e, "world stream scope failed");
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            continue;
                        }
                    };
                    for event in events {
                        cursor = event.seq;
                        let Some(event) = visible_event(
                            event,
                            viewer,
                            &hidden,
                            &owned,
                            current.role == Role::Admin,
                            &channels,
                            &open_rooms,
                            &open_parts,
                        ) else {
                            continue;
                        };
                        if let Some(data) = wire_event(&event, replay_until) {
                            yield Ok::<Event, Infallible>(
                                Event::default().event("world").id(event.seq.to_string()).data(data),
                            );
                        }
                    }
                }
                Err(e) => warn!(error = %e, "world stream read failed"),
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            let closed = loop {
                let next = tokio::select! {
                    woke = tokio::time::timeout_at(deadline, rx.recv()) => match woke {
                        Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => Waited::Closed,
                        Ok(Ok(wake)) if !wake.concerns(org) => continue,
                        _ => Waited::Woke,
                    },
                    signal = signals.recv() => match signal {
                        Ok(event) if loka_shared::signals::switches_viewer(&event, viewer, org) => Waited::OrgSwitched,
                        Ok(event) if loka_shared::signals::concerns(&event, org) => Waited::Signal(event),
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => Waited::Closed,
                    },
                };
                match next {
                    Waited::Closed => break true,
                    Waited::Woke => break false,
                    Waited::OrgSwitched => {
                        yield Ok::<Event, Infallible>(
                            Event::default().event("resync").data(json!({ "head": 0, "reason": "org_switched" }).to_string()),
                        );
                        break true;
                    }
                    Waited::Signal(event) => match live_signal(&store, &event, viewer, org, &scope, &mut member_checked).await {
                        Live::Send(data) => yield Ok::<Event, Infallible>(Event::default().event("world").data(data)),
                        Live::Skip => {}
                        Live::OrgSwitched => {
                            yield Ok::<Event, Infallible>(
                                Event::default().event("resync").data(json!({ "head": 0, "reason": "org_switched" }).to_string()),
                            );
                            break true;
                        }
                        Live::Gone => break true,
                    },
                }
            };
            if closed {
                break;
            }
            while !matches!(rx.try_recv(), Err(tokio::sync::broadcast::error::TryRecvError::Empty | tokio::sync::broadcast::error::TryRecvError::Closed)) {}
        }
    };
    Ok((
        [
            (axum::http::header::CACHE_CONTROL, "no-cache, no-transform"),
            (axum::http::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Sse::new(stream).keep_alive(KeepAlive::default()),
    ))
}

pub(super) enum Waited {
    Closed,
    Woke,
    OrgSwitched,
    Signal(std::sync::Arc<WorldEvent>),
}

pub(super) enum Live {
    Send(String),
    Skip,
    OrgSwitched,
    Gone,
}

pub(super) const MEMBER_RECHECK: Duration = Duration::from_secs(10);

pub(super) async fn live_signal(
    store: &loka_shared::world::WorldStore,
    event: &WorldEvent,
    viewer: Uuid,
    org: Uuid,
    scope: &Viewer,
    member_checked: &mut tokio::time::Instant,
) -> Live {
    let scoped = loka_shared::signals::needs_scope(event);
    let sensitive = loka_shared::signals::owner_only(event);
    let mut current = None;
    let mut send = event.clone();
    if loka_shared::signals::switches_viewer(event, viewer, org) {
        return Live::OrgSwitched;
    }
    if !loka_shared::signals::concerns(event, org) {
        return Live::Skip;
    }
    if scoped || sensitive || member_checked.elapsed() > MEMBER_RECHECK {
        let (role, active_org) = tokio::join!(
            store.role_in_org(viewer, Some(org)),
            store.active_org_of(viewer),
        );
        match (role, active_org) {
            (Ok(Some(role)), Ok(active)) if active == Some(org) => {
                *member_checked = tokio::time::Instant::now();
                current = Some(Viewer { role: role.ladder(), org_role: Some(role), ..scope.clone() });
            }
            (Ok(Some(_)), Ok(_)) => return Live::OrgSwitched,
            (Ok(None), _) => return Live::Gone,
            (Err(_), _) | (_, Err(_)) => return Live::Skip,
        }
    }
    if loka_shared::slack::hidden_from(event, viewer) || loka_shared::loka::hidden_from(event, viewer) {
        return Live::Skip;
    }
    if let (true, Some(current)) = (scoped, current) {
        if sensitive {
            let Ok(owned) = store.owned_agent_ids(viewer).await else {
                return Live::Skip;
            };
            if !loka_shared::signals::owner_allows(event, viewer, &owned) {
                return Live::Skip;
            }
            return serde_json::to_string(&send).map(Live::Send).unwrap_or(Live::Skip);
        }
        let (Ok(hidden), Ok(channels), Ok(owned)) = (
            store.hidden_agents(&current).await,
            store.hidden_channels_among(Some(viewer), None, std::slice::from_ref(event)).await,
            store.owned_agent_ids(viewer).await,
        ) else {
            return Live::Skip;
        };
        let rooms: Vec<Uuid> = loka_shared::rooms::scoped_room(event).into_iter().collect();
        let parts: Vec<Uuid> = loka_shared::rooms::scoped_part(event).into_iter().collect();
        let (Ok(open_rooms), Ok(open_parts)) = (store.open_rooms(&rooms, &current).await, store.open_tasks(&parts, &current).await) else {
            return Live::Skip;
        };
        let Some(visible) = visible_event(
            event.clone(),
            viewer,
            &hidden,
            &owned,
            current.role == Role::Admin,
            &channels,
            &open_rooms,
            &open_parts,
        ) else {
            return Live::Skip;
        };
        send = visible;
    }
    serde_json::to_string(&send).map(Live::Send).unwrap_or(Live::Skip)
}
