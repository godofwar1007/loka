#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct BellQuery {
    #[serde(default)]
    cleared: bool,
}

pub async fn notifications(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Query(q): Query<BellQuery>,
) -> Result<Json<loka_shared::world::Notifications>, StatusCode> {
    Ok(Json(state.world.notifications(user.0, viewer.org, 60, q.cleared).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct AwayQuery {
    since: DateTime<Utc>,
}

pub async fn away_summary(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Query(q): Query<AwayQuery>,
) -> Result<Json<loka_shared::away::AwaySummary>, StatusCode> {
    let since = q.since.max(Utc::now() - chrono::Duration::days(7));
    Ok(Json(state.world.away_summary(user.0, viewer.org(), since).await.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct Seen {
    scope: Option<String>,
    id: Option<Uuid>,
    agent_id: Option<Uuid>,
    up_to_seq: Option<i64>,
    seq: Option<i64>,
}

pub async fn notifications_seen(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<Seen>,
) -> Result<StatusCode, StatusCode> {
    let scope = body.scope.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let up_to_seq = body.up_to_seq.or(body.seq);
    match scope {
        Some("agent") => {
            let id = body.id.or(body.agent_id).ok_or(StatusCode::BAD_REQUEST)?;
            state
                .world
                .mark_conversation_read(
                    user.0,
                    viewer.org,
                    loka_shared::world::ConversationScope::Agent,
                    id,
                    up_to_seq,
                )
                .await
                .map_err(internal)?;
        }
        Some("channel") => {
            let id = body.id.ok_or(StatusCode::BAD_REQUEST)?;
            state
                .world
                .mark_conversation_read(
                    user.0,
                    viewer.org,
                    loka_shared::world::ConversationScope::Channel,
                    id,
                    up_to_seq,
                )
                .await
                .map_err(internal)?;
        }
        Some("all") => {
            state
                .world
                .mark_all_fyi_read(user.0, viewer.org, up_to_seq)
                .await
                .map_err(internal)?;
        }
        Some(_) => return Err(StatusCode::BAD_REQUEST),
        None => {
            if let Some(id) = body.id.or(body.agent_id) {
                state
                    .world
                    .mark_conversation_read(
                        user.0,
                        viewer.org,
                        loka_shared::world::ConversationScope::Agent,
                        id,
                        up_to_seq,
                    )
                    .await
                    .map_err(internal)?;
            } else if body.seq.is_some() {
                return Ok(StatusCode::NO_CONTENT);
            } else {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct BellClearBody {
    #[serde(default)]
    ids: Vec<i64>,
    #[serde(default)]
    all: bool,
    agent_id: Option<Uuid>,
    up_to_seq: Option<i64>,
}

pub async fn notifications_clear(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(viewer): Extension<Viewer>,
    Json(body): Json<BellClearBody>,
) -> Result<StatusCode, StatusCode> {
    let which = if body.all {
        loka_shared::world::BellClear::All
    } else if !body.ids.is_empty() {
        loka_shared::world::BellClear::Items(body.ids)
    } else if let Some(agent_id) = body.agent_id {
        loka_shared::world::BellClear::Agent(agent_id)
    } else if let Some(up_to_seq) = body.up_to_seq {
        loka_shared::world::BellClear::UpTo(up_to_seq)
    } else {
        return Err(StatusCode::BAD_REQUEST);
    };
    state.world.clear_notifications(user.0, viewer.org, which).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
