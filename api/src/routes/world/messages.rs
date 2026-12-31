#[allow(unused_imports)]
use super::*;

#[derive(Deserialize)]
pub struct Limit {
    pub(super) limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct MessagePage {
    limit: Option<i64>,
    after: Option<DateTime<Utc>>,
    before: Option<DateTime<Utc>>,
    around: Option<Uuid>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum MessagesResponse {
    List(Vec<AgentMessage>),
    Window(loka_shared::world::MessageWindow),
}

pub async fn list_replies(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path((id, message_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<AgentMessage>>, StatusCode> {
    let root = state.world.agent_thread_root(id, message_id, user.0).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    if let Some(session) = state.world.quick_thread_session(id, root).await.map_err(internal)? {
        crate::routes::quick::deliver_lost_replies(&state, session.id).await;
    }
    let mut rows = state
        .world
        .message_replies_with_reply(id, root, user.0, loka_shared::replies::REPLY_LIMIT, (message_id != root).then_some(message_id))
        .await
        .map_err(internal)?;
    let owner = state.world.get_agent(id).await.map_err(internal)?.and_then(|agent| agent.owner_user_id);
    if owner != Some(user.0) {
        rows.retain(|m| {
            m.meta.get("kind").and_then(Value::as_str) != Some("shell")
                && m.meta.get("shell_share").is_none()
                && m.meta.get("shell_command").is_none()
        });
        for message in &mut rows {
            if message.meta.get("clarify_request").is_some_and(Value::is_object) {
                message.meta["clarify_request"] = Value::Bool(true);
            }
        }
    }
    Ok(Json(rows))
}

pub async fn list_messages(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path(id): Path<Uuid>,
    Query(q): Query<MessagePage>,
) -> Result<Json<MessagesResponse>, StatusCode> {
    if let Some(around) = q.around {
        let limit = q.limit.unwrap_or(60).clamp(1, 200);
        let (mut window, owner) = state
            .world
            .messages_around_with_owner(id, user.0, around, limit)
            .await
            .map_err(internal)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if owner != Some(user.0) {
            for message in &mut window.messages {
                if message.meta.get("clarify_request").is_some_and(Value::is_object) {
                    message.meta["clarify_request"] = Value::Bool(true);
                }
            }
        }
        return Ok(Json(MessagesResponse::Window(window)));
    }
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let (mut rows, owner) = state
        .world
        .messages_page_with_owner(id, user.0, limit, q.after, q.before)
        .await
        .map_err(internal)?;
    if owner != Some(user.0) {
        rows.retain(|m| {
            m.meta.get("kind").and_then(Value::as_str) != Some("shell")
                && m.meta.get("shell_share").is_none()
                && m.meta.get("shell_command").is_none()
        });
        for message in &mut rows {
            if message.meta.get("clarify_request").is_some_and(Value::is_object) {
                message.meta["clarify_request"] = Value::Bool(true);
            }
        }
    }
    Ok(Json(MessagesResponse::List(rows)))
}

#[derive(Deserialize)]
pub struct PostMessage {
    pub(super) body: String,
    #[serde(default)]
    pub(super) attachments: Vec<Uuid>,
    pub(super) options: Option<TurnOptions>,
    pub(super) answers: Option<Uuid>,
    #[serde(default)]
    pub(super) spoken: bool,
    #[serde(default)]
    pub(super) task_id: Option<Uuid>,
    #[serde(default)]
    pub(super) reply_to: Option<Uuid>,
    #[serde(default)]
    pub(super) share_output: bool,
    #[serde(default)]
    pub(super) run_on: Option<Uuid>,
    #[serde(default)]
    pub(super) shell: Option<String>,
    #[serde(default)]
    pub(super) quote: Option<Value>,
    #[serde(default)]
    pub(super) changes: Option<Uuid>,
}

#[derive(Deserialize, Serialize, Default)]
pub struct TurnOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(default)]
    fast: bool,
}

pub(crate) async fn attachment_meta(state: &AppState, viewer: &Viewer, ids: &[Uuid]) -> Result<Value, StatusCode> {
    if ids.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    if ids.len() > 8 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let found = state.world.own_uploads(ids, viewer.user, viewer.org).await.map_err(internal)?;
    if found.len() != ids.len() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(json!(found
        .into_iter()
        .map(|u| json!({ "id": u.id, "mime": u.mime, "name": u.name, "size": u.size, "url": format!("/api/world/uploads/{}", u.id) }))
        .collect::<Vec<_>>()))
}

pub(super) async fn can_open_link(state: &AppState, viewer: &Viewer, link: &LinkedMessage) -> Result<bool, StatusCode> {
    if let Some(agent_id) = link.agent_id {
        let Ok(id) = link.reference.parse::<Uuid>() else {
            return Ok(false);
        };
        if !state.world.sees_message_as(id, viewer).await.map_err(internal)? {
            return Ok(false);
        }
        if link.task_id.is_some() {
            return Ok(true);
        }
        return Ok(state
            .world
            .get_agent(agent_id)
            .await
            .map_err(internal)?
            .is_some_and(|agent| access::can_use(viewer, &agent)));
    }
    let Some(channel) = link.channel_id else { return Ok(false) };
    let Some(found) = state.world.get_channel(channel).await.map_err(internal)? else { return Ok(false) };
    if !viewer.in_org(found.org_id) {
        return Ok(false);
    }
    match link.channel_kind.as_deref() {
        Some(kind) if kind != "channel" => state.world.is_member(channel, "user", viewer.user).await.map_err(internal),
        _ => Ok(viewer.role >= Role::Read),
    }
}

pub(super) async fn visible_links(state: &AppState, viewer: &Viewer, text: &str) -> Result<Value, StatusCode> {
    let mut out = Vec::new();
    for link in state.world.linked_messages(text, None).await.map_err(internal)? {
        if can_open_link(state, viewer, &link).await? {
            out.push(link);
        }
    }
    Ok(json!(out))
}

pub(super) fn private_clarification_handoff(source: &Value) -> Option<&Value> {
    source.get("clarification_continuation")?.as_str()?.parse::<Uuid>().ok()?;
    let handoff = source.get("clarification_handoff")?;
    let fields = handoff.as_object()?;
    fields.get("request")?.as_str()?;
    fields.get("question")?.as_str()?;
    fields.get("answer")?.as_str()?;
    Some(handoff)
}

pub(super) async fn clarification_source_resources(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    origin: &Value,
    agent_id: Uuid,
    user_id: Uuid,
    org_id: Option<Uuid>,
    task_id: Option<Uuid>,
) -> Result<Value, sqlx::Error> {
    let inbox_id = origin.get("source_inbox_id").and_then(Value::as_i64);
    let supplied_message_id = origin.get("message_id").filter(|value| !value.is_null());
    let message_reference = supplied_message_id.and_then(|value| match value {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    });
    let invalid_message_reference = supplied_message_id.is_some() && message_reference.is_none();
    let message_id = message_reference.as_deref().and_then(|id| Uuid::parse_str(id).ok());
    let channel_route = origin.get("clarification_channel").filter(|route| route.is_object());
    let source = if invalid_message_reference {
        None
    } else if let (Some(inbox_id), Some(route)) = (inbox_id, channel_route) {
        if !loka_shared::world::clarification_channel_allowed(tx, agent_id, route).await? {
            None
        } else {
            sqlx::query_scalar::<_, Value>(
                "SELECT i.payload
                 FROM agent_inbox i
                 JOIN world_events e ON e.seq = i.event_seq
                 WHERE i.id = $1 AND i.agent_id = $2 AND e.actor_user_id = $3
                   AND e.org_id IS NOT DISTINCT FROM $4
                   AND i.payload->>'task_id' IS NULL
                   AND ($6::text IS NULL OR i.payload->>'message_id' = $6)
                   AND (
                     (i.kind = 'channel.mention'
                       AND i.payload->>'channel_id' = ($5::jsonb)->>'channel_id'
                       AND i.payload->>'message_id' = ($5::jsonb)->>'message_id'
                       AND COALESCE(i.payload->>'reply_to', i.payload->>'message_id') = ($5::jsonb)->>'root_id')
                     OR
                     (i.kind = 'message'
                       AND i.payload->'clarification_channel' = $5::jsonb
                       AND world_safe_uuid(i.payload->>'clarification_continuation') IS NOT NULL
                       AND jsonb_typeof(i.payload->'clarification_handoff') = 'object'
                       AND jsonb_typeof(i.payload->'clarification_handoff'->'request') = 'string'
                       AND jsonb_typeof(i.payload->'clarification_handoff'->'question') = 'string'
                       AND jsonb_typeof(i.payload->'clarification_handoff'->'answer') = 'string')
                   )",
            )
            .bind(inbox_id)
            .bind(agent_id)
            .bind(user_id)
            .bind(org_id)
            .bind(route)
            .bind(message_reference)
            .fetch_optional(&mut **tx)
            .await?
        }
    } else if channel_route.is_some() {
        None
    } else if let Some(inbox_id) = inbox_id {
        sqlx::query_scalar::<_, Value>(
            "SELECT i.payload
             FROM agent_inbox i
             JOIN world_events e ON e.seq = i.event_seq
             WHERE i.id = $1 AND i.agent_id = $2 AND e.actor_user_id = $3
               AND e.org_id IS NOT DISTINCT FROM $4
               AND i.kind IN ('message', 'task.assigned')
               AND i.payload->>'task_id' IS NOT DISTINCT FROM $5::uuid::text
               AND ($6::text IS NULL OR i.payload->>'message_id' = $6)",
        )
        .bind(inbox_id)
        .bind(agent_id)
        .bind(user_id)
        .bind(org_id)
        .bind(task_id)
        .bind(message_reference)
        .fetch_optional(&mut **tx)
        .await?
    } else if let Some(message_id) = message_id {
        let snapshots = sqlx::query_as::<_, (Value, Option<Value>, bool)>(
            "SELECT e.payload, i.payload,
                    e.actor_user_id IS NOT DISTINCT FROM $3
                    AND e.org_id IS NOT DISTINCT FROM $4
                    AND m.author_user_id IS NOT DISTINCT FROM $3
                    AND (i.id IS NULL OR i.payload->>'task_id' IS NOT DISTINCT FROM $5::uuid::text)
                    AND (
                      (e.task_id IS NOT DISTINCT FROM $5
                        AND m.meta->>'task_id' IS NOT DISTINCT FROM $5::uuid::text)
                      OR COALESCE(
                        i.id IS NOT NULL
                        AND world_safe_uuid(i.payload->>'clarification_continuation') IS NOT NULL
                        AND jsonb_typeof(i.payload->'clarification_handoff') = 'object'
                        AND jsonb_typeof(i.payload->'clarification_handoff'->'request') = 'string'
                        AND jsonb_typeof(i.payload->'clarification_handoff'->'question') = 'string'
                        AND jsonb_typeof(i.payload->'clarification_handoff'->'answer') = 'string'
                        AND m.meta->>'answers' = i.payload->>'clarification_continuation',
                        FALSE
                      )
                    )
                    AND (i.id IS NULL OR i.payload->>'message_id' IS NOT DISTINCT FROM e.payload->>'message_id')
                    AND ($6::uuid IS NULL OR e.payload->>'message_id' = $6::text) AS scoped
             FROM world_events e
             JOIN agent_messages m ON m.id::text = e.payload->>'message_id'
               AND m.agent_id = e.agent_id AND m.author_kind = 'user'
             LEFT JOIN agent_inbox i ON i.event_seq = e.seq AND i.agent_id = $2 AND i.kind = 'message'
             WHERE e.agent_id = $2 AND e.type = 'message.created'
               AND e.payload->>'message_id' = $1::text
             LIMIT 2",
        )
        .bind(message_id)
        .bind(agent_id)
        .bind(user_id)
        .bind(org_id)
        .bind(task_id)
        .bind(message_id)
        .fetch_all(&mut **tx)
        .await?;
        if snapshots.len() == 1 && snapshots[0].2 {
            Some(snapshots[0].1.clone().unwrap_or_else(|| snapshots[0].0.clone()))
        } else if snapshots.is_empty() {
            sqlx::query_scalar::<_, Value>(
                "SELECT m.meta || jsonb_build_object('body', m.body)
                 FROM agent_messages m
                 JOIN agent_profiles a ON a.id = m.agent_id
                 WHERE m.id = $1 AND m.agent_id = $2 AND m.author_kind = 'user'
                   AND m.author_user_id = $3 AND a.org_id IS NOT DISTINCT FROM $4
                   AND m.meta->>'task_id' IS NOT DISTINCT FROM $5::uuid::text",
            )
            .bind(message_id)
            .bind(agent_id)
            .bind(user_id)
            .bind(org_id)
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await?
        } else {
            None
        }
    } else {
        None
    };
    let Some(mut source) = source else {
        return Ok(json!({}));
    };
    if let Some(route) = channel_route {
        let source_message = route.get("message_id").and_then(Value::as_i64).unwrap_or_default();
        let root = route.get("root_id").and_then(Value::as_i64).unwrap_or_default();
        let entry = format!(
            "[msg:ch{source_message}] {}: {}",
            source.get("author").and_then(Value::as_str).unwrap_or("?"),
            source.get("body").and_then(Value::as_str).unwrap_or_default()
        );
        let transcript = source.get("transcript").and_then(Value::as_str).unwrap_or_default();
        let thread = match transcript.rfind(&entry) {
            Some(start) => format!("{}{}", &transcript[..start], &transcript[start + entry.len()..]).trim().to_string(),
            None => transcript.trim().to_string(),
        };
        source["reply_to"] = json!(format!("ch{root}"));
        source["thread"] = json!(thread);
        source["clarification_channel"] = route.clone();
    }
    let private_handoff = private_clarification_handoff(&source);
    let source_limit = if private_handoff.is_some() { 2 } else { 1 };
    let mut requested = Vec::new();
    for id in source
        .get("attachments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|attachment| attachment.get("id").and_then(Value::as_str).and_then(|id| Uuid::parse_str(id).ok()))
    {
        if !requested.contains(&id) && requested.len() < loka_shared::media::MAX_PER_CALL * source_limit {
            requested.push(id);
        }
    }
    let allowed = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT id, mime, name FROM world_uploads
         WHERE id = ANY($1) AND uploaded_by = $2 AND org_id IS NOT DISTINCT FROM $3",
    )
    .bind(&requested)
    .bind(user_id)
    .bind(org_id)
    .fetch_all(&mut **tx)
    .await?;
    let attachments: Vec<Value> = requested
        .iter()
        .filter_map(|id| {
            allowed.iter().find(|(found, _, _)| found == id).map(|(_, mime, name)| {
                json!({ "id": id, "mime": mime, "name": name, "url": format!("/api/world/uploads/{id}") })
            })
        })
        .collect();
    let files: Vec<Value> = source
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|file| {
            file.get("id")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
                .is_some_and(|id| allowed.iter().any(|(found, _, _)| *found == id))
        })
        .take(loka_shared::media::MAX_ATTACHED_FILES * source_limit)
        .cloned()
        .collect();
    Ok(json!({
        "body": source.get("body").cloned().unwrap_or(Value::Null),
        "attachments": attachments,
        "files": files,
        "links": source.get("links").cloned().unwrap_or_else(|| json!([])),
        "quote": source.get("quote").cloned().unwrap_or(Value::Null),
        "reply_to": source.get("reply_to").cloned().unwrap_or(Value::Null),
        "thread": source.get("thread").cloned().unwrap_or(Value::Null),
        "clarification_handoff": private_handoff.cloned().unwrap_or(Value::Null),
        "clarification_channel": source.get("clarification_channel").cloned().unwrap_or(Value::Null),
    }))
}

pub(super) fn merge_resource_list(answer: &Value, source: &Value, field: &str, identity: &str, limit: usize) -> Value {
    let mut merged = Vec::new();
    for item in answer
        .as_array()
        .into_iter()
        .flatten()
        .chain(source.get(field).and_then(Value::as_array).into_iter().flatten())
    {
        let duplicate = item.get(identity).is_some_and(|value| merged.iter().any(|existing: &Value| existing.get(identity) == Some(value)));
        if !duplicate && merged.len() < limit {
            merged.push(item.clone());
        }
    }
    Value::Array(merged)
}

pub async fn resolve_message_link(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Path(reference): Path<String>,
) -> Result<Json<LinkedMessage>, StatusCode> {
    let link = state
        .world
        .resolve_message(&reference, None)
        .await
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if !can_open_link(&state, &viewer, &link).await? {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(link))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    limit: Option<i64>,
    #[serde(default)]
    skip_agents: bool,
}

pub async fn search(
    State(state): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<loka_shared::search::SearchResults>, StatusCode> {
    let query: String = q.q.chars().take(200).collect();
    let results = if q.skip_agents {
        state
            .world
            .search_without_agents(viewer.user, viewer.role, viewer.org(), &query, q.limit.unwrap_or(8))
            .await
    } else {
        state.world.search(viewer.user, viewer.role, viewer.org(), &query, q.limit.unwrap_or(8)).await
    };
    Ok(Json(results.map_err(internal)?))
}

#[derive(Deserialize)]
pub struct SlackEmbedQuery {
    url: String,
}

pub async fn slack_embed(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Query(q): Query<SlackEmbedQuery>,
) -> Result<Json<loka_shared::links::SlackEmbed>, StatusCode> {
    state
        .world
        .slack_embed(user.0, &q.url)
        .await
        .map_err(internal)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MessageRoute<'a> {
    Structured,
    Shell(&'a str),
    Plain,
}

pub(crate) fn message_route(answers: Option<Uuid>, changes: Option<Uuid>, text: &str) -> MessageRoute<'_> {
    if answers.is_some() || changes.is_some() {
        return MessageRoute::Structured;
    }
    match text.strip_prefix('!') {
        Some(command) => MessageRoute::Shell(command.trim()),
        None => MessageRoute::Plain,
    }
}

pub(super) fn correction_agent_allowed(agent_id: Uuid, question: &loka_shared::quest_questions::ChangeableQuestion) -> bool {
    agent_id == question.agent_id || question.lead_agent_id == Some(agent_id)
}

pub async fn post_message(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(_role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<Uuid>,
    Json(body): Json<PostMessage>,
) -> Result<(StatusCode, Json<AgentMessage>), StatusCode> {
    let text = body.body.trim();
    if text.is_empty() && body.attachments.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if let MessageRoute::Shell(command) = message_route(body.answers, body.changes, text) {
        if command.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let shell = match body.shell.as_deref() {
            Some(raw) => loka_shared::shell::validate_shell(raw).map_err(|_| StatusCode::BAD_REQUEST)?,
            None => None,
        };
        let agent = load(&state, id).await?;
        let msg = crate::routes::shell::start_shell(&state, user.0, &agent, command, body.share_output, body.run_on, shell)
            .await
            .map_err(|(status, _)| status)?;
        return Ok((StatusCode::CREATED, Json(msg)));
    }
    load(&state, id).await?;
    if let Some(card) = body.answers {
        if !state.world.can_answer_card(id, card, user.0).await.map_err(internal)? {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let changes = match body.changes {
        Some(decision) => {
            let question = state.world.changeable_question_context(decision, user.0).await.map_err(internal)?.ok_or(StatusCode::FORBIDDEN)?;
            if !correction_agent_allowed(id, &question) {
                return Err(StatusCode::FORBIDDEN);
            }
            if let Some(task_id) = body.task_id {
                let supplied_room = state.world.room_of(task_id).await.map_err(internal)?;
                if question.task_id != Some(supplied_room) {
                    return Err(StatusCode::FORBIDDEN);
                }
            }
            Some(question)
        }
        None => None,
    };
    if changes.is_some() && text.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let clarification_origin = match body.answers {
        Some(card) => sqlx::query_scalar::<_, Option<Value>>(&format!(
            "SELECT meta->'clarify_request' FROM agent_messages m WHERE m.id = $1 AND m.agent_id = $2 AND {}",
            loka_shared::guests::thread_filter("$2", "$3")
        ))
        .bind(card)
        .bind(id)
        .bind(user.0)
        .fetch_optional(state.world.pool())
        .await
        .map_err(|e| internal(e.into()))?
        .flatten(),
        None => None,
    };
    let clarification_task = clarification_origin
        .as_ref()
        .filter(|origin| origin.is_object())
        .and_then(loka_shared::world::main_clarification_task);
    let clarification_context = clarification_origin
        .as_ref()
        .filter(|origin| origin.is_object())
        .and_then(loka_shared::world::main_clarification_context_task);
    if clarification_task.is_some() && clarification_context.is_some() {
        return Err(StatusCode::CONFLICT);
    }
    if let Some(task) = body.task_id {
        if clarification_task.or(clarification_context).is_some_and(|scope| scope != task) {
            return Err(StatusCode::CONFLICT);
        }
        if clarification_context != Some(task) {
            quest_task(&state, &viewer, task).await?;
        }
    }
    let reply_to = match body.reply_to {
        Some(root) => Some(state.world.agent_thread_root(id, root, user.0).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?),
        None => None,
    };
    let attachments = attachment_meta(&state, &viewer, &body.attachments).await?;
    let mut quote = state.world.clean_quote(&viewer, body.quote.as_ref()).await.map_err(internal)?;
    if let (Some(q), Some(org)) = (quote.as_mut(), viewer.org) {
        state.world.expand_canvas_quote(user.0, org, q, loka_shared::canvas::QuoteCards::Resolved).await.map_err(internal)?;
        state.world.expand_practice_quote(user.0, viewer.role, org, q).await.map_err(internal)?;
    }
    if let (Some(root), None, None) = (reply_to, body.answers, body.task_id) {
        let agent = load(&state, id).await?;
        let said = crate::routes::quick::Said { text, attachments: &attachments, spoken: body.spoken, quote: quote.as_ref() };
        if let Some(msg) = crate::routes::quick::reply_in_thread(&state, &viewer, &agent, root, &said).await? {
            settle_inputs_for_reply(&state, id, user.0, None, Some(root), quote.as_ref(), text).await;
            return Ok((StatusCode::CREATED, Json(msg)));
        }
    }
    let files = inline_files(&state, viewer.org, &attachments).await?;
    let links = visible_links(&state, &viewer, text).await?;
    let options = body.options.map(|o| json!(o)).unwrap_or(Value::Null);
    let author = state
        .world
        .user_display_name(user.0)
        .await
        .map_err(internal)?
        .unwrap_or_else(|| "someone".to_string());
    let thread = match reply_to {
        Some(root) => state.world.agent_thread_transcript(id, root, 12).await.map_err(internal)?,
        None => String::new(),
    };
    if let Some(ask) = body.answers {
        let origin = clarification_origin;
        let card_task = clarification_task;
        let context_task = clarification_context;
        let resumed = origin.as_ref().is_some_and(loka_shared::world::main_clarification_resumes);
        let mut tx = state.world.pool().begin().await.map_err(|e| internal(e.into()))?;
        if let Some(task_id) = context_task {
            let valid = sqlx::query_scalar::<_, bool>(
                "SELECT TRUE FROM agent_tasks
                 WHERE id = $1 AND status = 'done' AND assigned_agent_id = $2 AND org_id IS NOT DISTINCT FROM $3
                 FOR UPDATE",
            )
            .bind(task_id)
            .bind(id)
            .bind(viewer.org)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| internal(e.into()))?
            .unwrap_or(false);
            if !valid {
                return Err(StatusCode::CONFLICT);
            }
        }
        let clarification_status = if let Some(task_id) = card_task {
            let task = sqlx::query_as::<_, (String, Option<Uuid>, Option<Uuid>)>(
                "SELECT status, assigned_agent_id, org_id FROM agent_tasks WHERE id = $1 FOR NO KEY UPDATE",
            )
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| internal(e.into()))?;
            match task {
                Some((status, assigned, org))
                    if org == viewer.org && loka_shared::world::main_clarification_open(&status, assigned, id, resumed) =>
                {
                    Some(status)
                }
                _ => return Err(StatusCode::CONFLICT),
            }
        } else {
            None
        };
        let card = sqlx::query_as::<_, (String, Option<Value>)>(&format!(
            "SELECT body, meta->'clarify_request' FROM agent_messages m WHERE m.id = $1 AND m.agent_id = $2 AND {} FOR UPDATE",
            loka_shared::guests::thread_filter("$2", "$3")
        ))
        .bind(ask)
        .bind(id)
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| internal(e.into()))?;
        if let Some((question, Some(origin @ Value::Object(_)))) = card {
            let locked_task = loka_shared::world::main_clarification_task(&origin);
            let locked_context = loka_shared::world::main_clarification_context_task(&origin);
            if locked_task != card_task
                || locked_context != context_task
                || loka_shared::world::main_clarification_resumes(&origin) != resumed
            {
                return Err(StatusCode::CONFLICT);
            }
            if let Some(task_id) = card_task {
                let current = loka_shared::world::quest_clarification_with(&mut tx, task_id, id, user.0)
                    .await
                    .map_err(internal)?;
                if current.as_ref().map(|card| card.id) != Some(ask) {
                    return Err(StatusCode::CONFLICT);
                }
            }
            let answered_task = if context_task.is_some() { None } else { card_task.or(body.task_id) };
            let answered = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM agent_messages WHERE agent_id = $1 AND meta->>'answers' = $2)",
            )
            .bind(id)
            .bind(ask.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| internal(e.into()))?;
            if answered {
                return Err(StatusCode::CONFLICT);
            }
            let source_resources = clarification_source_resources(
                &mut tx,
                &origin,
                id,
                user.0,
                viewer.org,
                card_task.or(context_task),
            )
                .await
                .map_err(|e| internal(e.into()))?;
            let canonical_source = source_resources.get("body").is_some();
            if origin.get("clarification_channel").is_some() && !canonical_source {
                return Err(StatusCode::CONFLICT);
            }
            let clarification_channel = source_resources
                .get("clarification_channel")
                .filter(|route| route.is_object())
                .cloned();
            let mut visible_origin = origin.clone();
            if let Some(fields) = visible_origin.as_object_mut() {
                fields.remove("clarification_channel");
            }
            let question: String = question.chars().take(1200).collect();
            let source_quote = loka_shared::quotes::render(&source_resources);
            let source_quote = source_quote.trim_end();
            let prior_handoff = source_resources.get("clarification_handoff").and_then(Value::as_object).and_then(|handoff| {
                Some((
                    handoff.get("request")?.as_str()?,
                    handoff.get("question")?.as_str()?,
                    handoff.get("answer")?.as_str()?,
                ))
            });
            let handoff_request = if let Some((request, prior_question, prior_answer)) = prior_handoff {
                let prior_answer = [prior_answer, source_quote]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                format!("{request}\n\nQuestion:\n{prior_question}\n\nTheir answer:\n{prior_answer}")
            } else {
                let request = source_resources
                    .get("body")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|body| !body.is_empty())
                    .or_else(|| origin.get("request").and_then(Value::as_str))
                    .unwrap_or_default();
                let source_thread = loka_shared::replies::reply_note(&source_resources);
                [request, source_quote, source_thread.trim()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            };
            let clarification_handoff = json!({ "request": handoff_request, "question": question, "answer": text });
            let continuation_attachments = merge_resource_list(
                &attachments,
                &source_resources,
                "attachments",
                "id",
                loka_shared::media::MAX_PER_CALL * 2,
            );
            let continuation_files = merge_resource_list(
                &files,
                &source_resources,
                "files",
                "id",
                loka_shared::media::MAX_ATTACHED_FILES * 2,
            );
            let continuation_links = merge_resource_list(&links, &source_resources, "links", "ref", 16);
            let private_continuation = card_task.is_none()
                && canonical_source
                && origin.get("onboarding").and_then(Value::as_bool) != Some(true);
            let msg = state
                .world
                .insert_reply_with(
                    &mut *tx,
                    NewMessage {
                        agent_id: id,
                        author_kind: "user",
                        author_user_id: Some(user.0),
                        author_agent_id: None,
                        body: text,
                        session_id: None,
                        run_id: None,
                        meta: {
                            let mut meta = json!({ "attachments": attachments, "options": options, "answers": ask });
                            if body.spoken {
                                meta["spoken"] = json!(true);
                            }
                            if let Some(task) = answered_task {
                                meta["task_id"] = json!(task);
                            }
                            if let Some(task) = context_task {
                                meta["context_task_id"] = json!(task);
                            }
                            if let Some(quote) = &quote {
                                meta["quote"] = quote.clone();
                            }
                            meta
                        },
                    },
                    reply_to,
                )
                .await
                .map_err(internal)?;
            let event = NewEvent::new("message.created")
                .agent(id)
                .actor(Some(user.0))
                .task(answered_task.or(context_task))
                .payload(json!({
                    "message_id": msg.id,
                    "author": author,
                    "author_kind": "user",
                    "body": text,
                    "attachments": attachments,
                    "files": files,
                    "links": links,
                    "options": options,
                    "answers": question,
                    "clarify_origin": visible_origin,
                    "spoken": body.spoken,
                    "quote": quote,
                    "reply_to": reply_to,
                    "thread": thread,
                    "answer_card": ask,
                }));
            let seq = loka_shared::world::emit_in(
                &mut tx,
                &event,
                (card_task.is_none() && !private_continuation).then_some((id, "message")),
            )
            .await
            .map_err(internal)?;
            if private_continuation {
                let mut continuation = json!({
                    "message_id": msg.id,
                    "author": author,
                    "author_kind": "user",
                    "body": text,
                    "task_id": card_task,
                    "attachments": continuation_attachments,
                    "files": continuation_files,
                    "links": continuation_links,
                    "options": options,
                    "answers": question,
                    "clarify_origin": origin,
                    "clarification_continuation": ask,
                    "clarification_handoff": clarification_handoff,
                    "spoken": body.spoken,
                    "quote": quote,
                    "reply_to": reply_to,
                    "thread": thread,
                    "answer_card": ask,
                });
                if let Some(route) = clarification_channel {
                    continuation["clarification_channel"] = route;
                }
                sqlx::query(
                    "INSERT INTO agent_inbox (agent_id, kind, event_seq, payload)
                     VALUES ($1, 'message', $2, $3)",
                )
                .bind(id)
                .bind(seq)
                .bind(continuation)
                .execute(&mut *tx)
                .await
                .map_err(|e| internal(e.into()))?;
            }
            if let (Some(task_id), Some(status)) = (card_task, clarification_status) {
                let brief = format!("Original request:\n{handoff_request}\n\nQuestion:\n{question}\n\nTheir answer:\n{text}");
                sqlx::query(
                    "INSERT INTO agent_inbox (agent_id, kind, event_seq, payload)
                     VALUES ($1, 'task.assigned', $2, $3)",
                )
                .bind(id)
                .bind(seq)
                .bind(json!({
                    "task_id": task_id,
                    "title": origin.get("title").and_then(Value::as_str).unwrap_or_default(),
                    "brief": brief,
                    "resume": true,
                    "clarification_continuation": ask,
                    "clarification_handoff": clarification_handoff,
                    "clarification_status": status,
                    "clarification_resume": resumed,
                    "attachments": continuation_attachments,
                    "files": continuation_files,
                    "links": continuation_links,
                    "quote": quote,
                }))
                .execute(&mut *tx)
                .await
                .map_err(|e| internal(e.into()))?;
                loka_shared::world::settle_task_clarification_siblings(
                    &mut tx,
                    task_id,
                    id,
                    ask,
                    None,
                    "Answered another clarification",
                )
                .await
                .map_err(internal)?;
                loka_shared::world::adopt_saved_clarifications_into_queued_run(&mut tx, id, task_id)
                    .await
                    .map_err(internal)?;
            }
            tx.commit().await.map_err(|e| internal(e.into()))?;
            if let Err(err) = state
                .world
                .settle_card_state(id, ask, text, Some(user.0), None, None)
                .await
            {
                tracing::warn!(agent_id = %id, message_id = %ask, error = %err, "Could not settle card state");
            }
            settle_inputs_for_reply(&state, id, user.0, Some(ask), reply_to, quote.as_ref(), text).await;
            return Ok((StatusCode::CREATED, Json(msg)));
        }
        if origin.is_some_and(|origin| origin.is_object()) {
            return Err(StatusCode::CONFLICT);
        }
    }
    let question = match body.answers {
        Some(ask) => sqlx::query_as::<_, (String, Option<Uuid>, Value)>(&format!(
            "SELECT body, NULLIF(meta->>'task_id', '')::uuid, COALESCE(meta, '{{}}'::jsonb) FROM agent_messages m WHERE m.id = $1 AND m.agent_id = $2 AND {}",
            loka_shared::guests::thread_filter("$2", "$3")
        ))
        .bind(ask)
        .bind(id)
        .bind(user.0)
        .fetch_optional(state.world.pool())
        .await
        .map_err(|e| internal(e.into()))?
        .map(|(body, task, meta)| (body.chars().take(1200).collect::<String>(), task, meta)),
        None => None,
    };
    let answered_task = body.task_id.or_else(|| changes.as_ref().and_then(|question| question.task_id)).or_else(|| question.as_ref().and_then(|(_, task, _)| *task));
    let setup_card = match text.is_empty() {
        true => None,
        false => crate::routes::setup_scan::card_kind(&state, id, body.answers).await?,
    };
    let quest_card = match body.answers {
        Some(card) if !text.is_empty() && setup_card.is_none() => state.world.quest_card(id, card).await.map_err(internal)?,
        _ => None,
    };
    let t3_runtime_card = match body.answers {
        Some(card) if !text.is_empty() && setup_card.is_none() && quest_card.is_none() => {
            state.world.t3_runtime_request_card(id, card).await.map_err(internal)?
        }
        _ => None,
    };
    if let Some(card_meta) = &t3_runtime_card {
        let agent = load(&state, id).await?;
        if agent.org_id != Some(viewer.org()) || agent.owner_user_id != Some(user.0) {
            return Err(StatusCode::FORBIDDEN);
        }
        if card_meta.resolved {
            return Err(StatusCode::CONFLICT);
        }
        let rpc_args = if card_meta.kind == "user_input" {
            let answers = card_meta
                .question_ids
                .first()
                .map(|first_q| json!({ first_q: text }));
            loka_shared::runners::T3RuntimeRequestRespondRpcArgs {
                device_id: card_meta.device_id,
                request_id: card_meta.request_id.clone(),
                kind: card_meta.kind.clone(),
                thread_id: card_meta.thread_id.clone(),
                run_id: card_meta.run_id.clone(),
                decision: None,
                response: Some(text.to_string()),
                answers,
            }
        } else {
            loka_shared::runners::T3RuntimeRequestRespondRpcArgs {
                device_id: card_meta.device_id,
                request_id: card_meta.request_id.clone(),
                kind: card_meta.kind.clone(),
                thread_id: card_meta.thread_id.clone(),
                run_id: card_meta.run_id.clone(),
                decision: Some(loka_shared::app_control::t3_approval_decision(text).to_string()),
                response: Some(text.to_string()),
                answers: None,
            }
        };
        if let Err((status, _)) = crate::routes::runners::relay_t3_runtime_request_response(
            &state,
            user.0,
            viewer.org(),
            rpc_args,
        )
        .await
        {
            let err_note = if matches!(status, StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT) {
                "Your T3 Code device or bridge Mac is offline. Reconnect it and retry."
            } else {
                "Could not deliver that response to the remote device. Retry."
            };
            if let Err(err) = state
                .world
                .settle_card_state(id, card_meta.message_id, text, Some(user.0), Some(false), Some(err_note))
                .await
            {
                tracing::warn!(agent_id = %id, message_id = %card_meta.message_id, error = %err, "Could not mark failed card state");
            }
            return Err(status);
        }
    }
    let apps_card = quest_card.is_some() || t3_runtime_card.is_some();
    let clarification = match body.answers {
        Some(ask) if (!text.is_empty() || !body.attachments.is_empty()) && setup_card.is_none() && !apps_card => {
            let mut meta = json!({
                "attachments": attachments.clone(),
                "files": files.clone(),
                "links": links.clone(),
                "options": options.clone(),
                "answers": ask,
            });
            if body.spoken {
                meta["spoken"] = json!(true);
            }
            if let Some(task) = answered_task {
                meta["task_id"] = json!(task);
            }
            if let Some(quote) = &quote {
                meta["quote"] = quote.clone();
            }
            let event_payload = json!({
                "author": author,
                "author_kind": "user",
                "body": text,
                "attachments": attachments.clone(),
                "files": files.clone(),
                "links": links.clone(),
                "options": options.clone(),
                "answers": question.as_ref().map(|(body, _, _)| body),
                "spoken": body.spoken,
                "quote": quote.clone(),
                "reply_to": reply_to,
                "thread": thread,
                "answer_card": body.answers,
            });
            let (answer, message) = state
                .world
                .answer_clarification(
                    id,
                    ask,
                    ClarificationReply {
                        user_id: user.0,
                        author: &author,
                        text,
                        meta,
                        reply_to,
                        event_payload,
                    },
                )
                .await
                .map_err(internal)?;
            if let (ClarificationAnswer::Answered { .. }, Some(message)) = (&answer, message) {
                if let Err(err) = state
                    .world
                    .settle_card_state(id, ask, text, Some(user.0), None, None)
                    .await
                {
                    tracing::warn!(agent_id = %id, message_id = %ask, error = %err, "Could not settle clarification card state");
                }
                settle_inputs_for_reply(&state, id, user.0, Some(ask), reply_to, quote.as_ref(), text).await;
                return Ok((StatusCode::CREATED, Json(message)));
            }
            answer
        }
        _ => ClarificationAnswer::NotAClarification,
    };
    if clarification == ClarificationAnswer::Stale {
        return Err(StatusCode::CONFLICT);
    }
    let clarification_answered = !matches!(clarification, ClarificationAnswer::NotAClarification);
    let plan = match body.answers {
        Some(ask) if !text.is_empty() && setup_card.is_none() && !apps_card && !clarification_answered => {
            Some(state.world.answer_plan(id, ask, text, &author).await.map_err(internal)?)
        }
        _ => None,
    };
    let plan_answered = matches!(plan, Some(PlanAnswer::Approved { .. } | PlanAnswer::Redirected { .. }));
    let plan_undecided = matches!(plan, Some(PlanAnswer::Undecided));
    let msg = state
        .world
        .insert_reply(NewMessage {
            agent_id: id,
            author_kind: "user",
            author_user_id: Some(user.0),
            author_agent_id: None,
            body: text,
            session_id: None,
            run_id: None,
            meta: {
                let mut meta = json!({ "attachments": attachments, "options": options });
                if let Some(ask) = body.answers.filter(|_| !plan_undecided) {
                    meta["answers"] = json!(ask);
                    if let Some((_, _, target_meta)) = &question {
                        if should_hide_answer_echo(
                            target_meta,
                            text,
                            attachments.as_array().is_some_and(|a| !a.is_empty()),
                            quote.is_some(),
                            reply_to.is_some(),
                            plan_answered,
                        ) {
                            meta["hidden"] = json!(true);
                        }
                    }
                }
                if body.spoken {
                    meta["spoken"] = json!(true);
                }
                if let Some(task) = answered_task {
                    meta["task_id"] = json!(task);
                }
                if let Some(quote) = &quote {
                    meta["quote"] = quote.clone();
                }
                meta
            },
        }, reply_to)
        .await
        .map_err(internal)?;
    let onboarding = !text.is_empty() && setup_card.is_none() && state.world.onboarding_for(user.0, id).await.map_err(internal)?.is_some();
    state
        .world
        .emit(
            NewEvent::new("message.created")
                .agent(id)
                .actor(Some(user.0))
                .task(answered_task)
                .payload(json!({
                    "message_id": msg.id,
                    "author": author,
                    "author_kind": "user",
                    "body": text,
                    "attachments": attachments,
                    "files": files,
                    "links": links,
                    "options": options,
                    "onboarding": onboarding,
                    "answers": question.as_ref().map(|(body, _, _)| body),
                    "spoken": body.spoken,
                    "quote": quote,
                    "reply_to": reply_to,
                    "thread": thread,
                    "answer_card": body.answers,
                    "task_id": body.task_id,
                })),
            (!onboarding && !plan_answered && !clarification_answered && setup_card.is_none() && !apps_card).then_some((id, "message")),
        )
        .await
        .map_err(internal)?;
    if onboarding {
        crate::routes::onboarding::answer(&state, &user, id, text).await?;
    }
    if let (Some(kind), Some(card)) = (quest_card, body.answers) {
        state.world.answer_quest_card(id, card, kind, text, &author).await.map_err(internal)?;
    }
    if let Some(question) = changes {
        let sources = quote.as_ref().and_then(|q| q.get("source")).and_then(Value::as_str).map(|s| vec![s.to_string()]).unwrap_or_default();
        state.world.change_decision(question.question_id, user.0, &author, text, sources).await.map_err(internal)?;
    }
    let is_setup_card = setup_card.is_some();
    if let (Some(kind), Some(card)) = (setup_card, body.answers) {
        crate::routes::setup_scan::answer(&state, &user, id, card, kind, text).await?;
    }
    if let Some(ask) = body.answers.filter(|_| !plan_undecided && !is_setup_card) {
        if let Err(err) = state
            .world
            .settle_card_state(id, ask, text, Some(user.0), None, None)
            .await
        {
            tracing::warn!(agent_id = %id, message_id = %ask, error = %err, "Could not settle card state");
        }
    }
    settle_inputs_for_reply(&state, id, user.0, body.answers.filter(|_| !plan_undecided), reply_to, quote.as_ref(), text).await;
    Ok((StatusCode::CREATED, Json(msg)))
}

fn should_hide_answer_echo(
    target_meta: &Value,
    text: &str,
    has_attachments: bool,
    has_quote: bool,
    has_reply_to: bool,
    plan_answered: bool,
) -> bool {
    if has_attachments || has_quote || has_reply_to || text.trim().is_empty() {
        return false;
    }
    if target_meta.get("drafts").and_then(Value::as_array).is_some_and(|d| !d.is_empty())
        || target_meta.get("host_access").is_some()
        || target_meta.get("apps").is_some()
        || target_meta.get("browser_help").is_some()
        || target_meta.get("quest_cap").is_some()
        || plan_answered
    {
        return true;
    }
    if let Some(t3) = target_meta.get("t3_runtime_request") {
        if t3.get("allow_reply").and_then(Value::as_bool) != Some(true) {
            return true;
        }
    }
    if let Some(choices) = target_meta.get("choices").and_then(Value::as_array) {
        let trimmed = text.trim();
        if choices
            .iter()
            .filter_map(Value::as_str)
            .any(|choice| choice.trim().eq_ignore_ascii_case(trimmed))
        {
            return true;
        }
    }
    false
}

#[derive(Deserialize)]
pub struct EditMessage {
    pub(super) body: String,
}

pub async fn edit_message(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Path((id, message_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<EditMessage>,
) -> Result<Json<AgentMessage>, StatusCode> {
    let text = body.body.trim();
    if text.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    load(&state, id).await?;
    let (msg, previous) = state
        .world
        .edit_user_message(id, message_id, user.0, text)
        .await
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if previous == text {
        return Ok(Json(msg));
    }
    let author = state
        .world
        .user_display_name(user.0)
        .await
        .map_err(internal)?
        .unwrap_or_else(|| "someone".to_string());
    state
        .world
        .emit(
            NewEvent::new("message.edited")
                .agent(id)
                .actor(Some(user.0))
                .payload(json!({
                    "message_id": msg.id,
                    "author": author,
                    "author_kind": "user",
                    "body": text,
                    "previous": previous,
                    "edited": true,
                })),
            Some((id, "message")),
        )
        .await
        .map_err(internal)?;
    Ok(Json(msg))
}

#[derive(Deserialize)]
pub struct AnswerRuleOffer {
    action: String,
    body: Option<String>,
    scope: Option<String>,
    target: Option<String>,
    #[serde(default)]
    domain: Option<String>,
}

pub async fn answer_rule_offer(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Path((id, message_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<AnswerRuleOffer>,
) -> Result<Json<loka_shared::onboarding_guide::RuleOfferOutcome>, (StatusCode, Json<Value>)> {
    let refuse = |status: StatusCode, error: &str| (status, Json(json!({ "error": error })));
    if role < Role::Write {
        return Err(refuse(StatusCode::FORBIDDEN, "Write access is needed."));
    }
    let agent = load(&state, id).await.map_err(|s| refuse(s, "Agent not found."))?;
    if agent.owner_user_id != Some(user.0) || !viewer.in_org(agent.org_id) {
        return Err(refuse(StatusCode::FORBIDDEN, "Only this agent's owner can act on a rule suggestion."));
    }
    match state
        .world
        .answer_rule_offer(
            &agent,
            user.0,
            viewer.org,
            role == Role::Admin,
            message_id,
            body.action.trim(),
            body.body.as_deref(),
            body.scope.as_deref(),
            body.target.as_deref(),
            body.domain.as_deref(),
        )
        .await
    {
        Ok(Some(outcome)) => Ok(Json(outcome)),
        Ok(None) => Err(refuse(StatusCode::CONFLICT, "That rule suggestion was already handled.")),
        Err(err) => Err(refuse(StatusCode::BAD_REQUEST, &err.to_string())),
    }
}

#[derive(Deserialize)]
pub struct AnswerOutcomeOffer {
    action: String,
}

pub async fn answer_outcome_offer(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Path((id, message_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<AnswerOutcomeOffer>,
) -> Result<Json<loka_shared::onboarding_guide::OutcomeOfferOutcome>, (StatusCode, Json<Value>)> {
    let refuse = |status: StatusCode, error: &str| (status, Json(json!({ "error": error })));
    if role < Role::Write {
        return Err(refuse(StatusCode::FORBIDDEN, "Write access is needed."));
    }
    let agent = load(&state, id).await.map_err(|s| refuse(s, "Agent not found."))?;
    if agent.owner_user_id != Some(user.0) || !viewer.in_org(agent.org_id) {
        return Err(refuse(StatusCode::FORBIDDEN, "Only this agent's owner can answer an offer."));
    }
    let author = state
        .world
        .user_display_name(user.0)
        .await
        .map_err(|e| (internal(e), Json(json!({}))))?
        .unwrap_or_else(|| "Owner".to_string());
    match state
        .world
        .answer_outcome_offer(&agent, user.0, &author, message_id, body.action.trim())
        .await
    {
        Ok(Some(outcome)) => Ok(Json(outcome)),
        Ok(None) => Err(refuse(StatusCode::CONFLICT, "That offer was already handled.")),
        Err(err) => Err(refuse(StatusCode::BAD_REQUEST, &err.to_string())),
    }
}

#[derive(Deserialize)]
pub struct RewindMessage {
    resend: Option<PostMessage>,
}

pub async fn rewind_message(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Extension(viewer): Extension<Viewer>,
    Path((id, message_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<RewindMessage>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let fail = |status: StatusCode, error: &str| (status, Json(json!({ "error": error })));
    load(&state, id).await.map_err(|status| fail(status, "agent not found"))?;
    if let Some(resend) = &body.resend {
        if resend.body.trim().is_empty() && resend.attachments.is_empty() {
            return Err(fail(StatusCode::BAD_REQUEST, "message is empty"));
        }
    }
    let outcome = state
        .world
        .rewind_to_message(id, message_id, user.0)
        .await
        .map_err(|e| fail(internal(e), "rewind failed"))?;
    let deleted = match outcome {
        Rewound::NotFound => return Err(fail(StatusCode::NOT_FOUND, "message not found")),
        Rewound::Busy if body.resend.is_some() => {
            let resend = body.resend.expect("checked above");
            return edit_while_busy(state, user, id, message_id, resend)
                .await
                .map_err(|status| fail(status, "Could not save the edit. Try again."));
        }
        Rewound::Busy
            if state
                .world
                .withdraw_pending_message(id, message_id, user.0)
                .await
                .map_err(|e| fail(internal(e), "Could not remove that message. Try again."))? =>
        {
            vec![message_id]
        }
        Rewound::Busy => {
            return Err(fail(
                StatusCode::CONFLICT,
                "The agent is still thinking. Try again once it has answered.",
            ))
        }
        Rewound::Unsupported(reason) => return Err(fail(StatusCode::UNPROCESSABLE_ENTITY, &reason)),
        Rewound::Done { deleted, .. } => deleted,
    };
    state
        .world
        .emit(
            NewEvent::new("messages.rewound")
                .agent(id)
                .actor(Some(user.0))
                .payload(json!({ "message_id": message_id, "deleted": deleted })),
            None,
        )
        .await
        .map_err(|e| fail(internal(e), "rewind failed"))?;
    let message = match body.resend {
        Some(resend) => Some(
            post_message(State(state), Extension(user), Extension(role), Extension(viewer), Path(id), Json(resend))
                .await
                .map_err(|status| fail(status, "could not send the message"))?
                .1
                 .0,
        ),
        None => None,
    };
    Ok(Json(json!({ "deleted": deleted, "message": message })))
}

pub(super) async fn edit_while_busy(
    state: AppState,
    user: UserId,
    id: Uuid,
    message_id: Uuid,
    resend: PostMessage,
) -> Result<Json<Value>, StatusCode> {
    let text = resend.body.trim().to_string();
    let viewer = crate::access::viewer_for(&state, user.0).await?;
    let attachments = attachment_meta(&state, &viewer, &resend.attachments).await?;
    let files = inline_files(&state, viewer.org, &attachments).await?;
    let options = resend.options.map(|o| json!(o)).unwrap_or(Value::Null);
    let author = state
        .world
        .user_display_name(user.0)
        .await
        .map_err(internal)?
        .unwrap_or_else(|| "someone".to_string());
    let payload = json!({
        "message_id": message_id,
        "author": author,
        "author_kind": "user",
        "body": text,
        "attachments": attachments,
        "files": files,
        "options": options,
    });
    let meta = json!({ "attachments": attachments, "options": options });
    let replaced = state
        .world
        .replace_pending_message(id, message_id, user.0, &text, &meta, &payload)
        .await
        .map_err(internal)?;
    if let Some(message) = replaced {
        state
            .world
            .emit(
                NewEvent::new("message.edited")
                    .agent(id)
                    .actor(Some(user.0))
                    .payload(json!({ "message_id": message_id, "author_kind": "user", "body": text, "replaced": true })),
                None,
            )
            .await
            .map_err(internal)?;
        return Ok(Json(json!({ "deleted": [], "message": message, "mode": "replaced" })));
    }
    if text.is_empty() {
        return Err(StatusCode::CONFLICT);
    }
    let Json(message) = edit_message(
        State(state),
        Extension(user),
        Path((id, message_id)),
        Json(EditMessage { body: text }),
    )
    .await?;
    Ok(Json(json!({ "deleted": [], "message": message, "mode": "edited" })))
}
