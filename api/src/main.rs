use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    middleware,
    routing::{delete, get, patch, post, put},
    Router,
};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tracing::info;

mod access;
mod auth;
mod config;
mod input_resolver;
mod migrate;
mod keepalive;
mod mcp;
mod metrics;
mod msgpack;
mod routes;
mod runner_wakes;
mod runner_rpc;
mod terminal;

pub use config::ApiConfig;

#[derive(Clone)]
pub struct AppState {
    pub db: loka_shared::db::Database,
    pub config: ApiConfig,
    pub world: loka_shared::world::WorldStore,
    pub runners: loka_shared::runners::RunnerStore,
    pub world_tx: tokio::sync::broadcast::Sender<loka_shared::world::EventWake>,
    pub signal_tx: tokio::sync::broadcast::Sender<std::sync::Arc<loka_shared::world::WorldEvent>>,
    pub runner_tx: runner_wakes::RunnerWakes,
    pub term: Arc<terminal::TermHub>,
    pub runner_rpc: Arc<runner_rpc::RpcHub>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    if std::env::args().nth(1).as_deref() == Some("login-link") {
        return print_login_link(std::env::args().nth(2));
    }
    loka_shared::environment::initialize();

    {
        use tracing_subscriber::prelude::*;
        tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::from_default_env().add_directive("loka_api=info".parse()?))
            .with(tracing_subscriber::fmt::layer())
            .with(loka_shared::telemetry::log_shipper("api"))
            .init();
    }
    loka_shared::telemetry::start("api");
    let file_limit = loka_shared::limits::raise_open_files();
    loka_shared::limits::hide_process_memory();

    let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| "8081".to_string())
        .parse()
        .expect("PORT must be a number");

    let db = loka_shared::db::Database::connect(&database_url).await?;
    if migrate::enabled() {
        migrate::run(db.pool()).await?;
    }
    metrics::sample_pool(db.pool().clone());
    if loka_shared::search_index::enabled() {
        let pool = db.pool().clone();
        tokio::spawn(async move {
            if let Err(error) = loka_shared::search_index::ensure(&pool).await {
                tracing::warn!(%error, "Search indexes were not checked");
            }
        });
    }
    let config = config::load()?;
    let (default_cli, default_model) = config.default_backend();
    let world = loka_shared::world::WorldStore::new(db.pool().clone())
        .with_default_backend(default_cli, default_model);
    if loka_shared::environment::rotating() {
        match world.rotate_environment_key().await {
            Ok(rotation) => tracing::info!(
                rotated = rotation.rotated,
                current = rotation.current,
                unreadable = rotation.unreadable,
                "Re-encrypted stored keys with the current WORLD_SECRETS_KEY"
            ),
            Err(error) => tracing::error!(%error, "Key rotation failed"),
        }
    }
    match world.ensure_feed_secrets().await {
        Ok(0) => {}
        Ok(made) => tracing::info!(made, "Gave webhook feeds without a secret a new one"),
        Err(error) => tracing::error!(%error, "Could not give webhook feeds their secrets"),
    }
    match world.resume_disk_stranded().await {
        Ok(runs) if runs.is_empty() => {}
        Ok(runs) => tracing::info!(count = runs.len(), "Put runs that failed on a full disk back in the queue to wait for space"),
        Err(error) => tracing::error!(%error, "Could not requeue runs that failed on a full disk"),
    }
    let runners = loka_shared::runners::RunnerStore::new(db.pool().clone());
    let (world_tx, _) = tokio::sync::broadcast::channel(256);
    tokio::spawn(relay_world_events(database_url.clone(), world_tx.clone()));
    loka_shared::quest_questions::share_event_wakes(world_tx.clone());
    let (signal_tx, _) = tokio::sync::broadcast::channel(1024);
    tokio::spawn(relay_signals(database_url.clone(), signal_tx.clone()));
    let runner_tx = runner_wakes::RunnerWakes::default();
    let schedule_notify = Arc::new(tokio::sync::Notify::new());
    tokio::spawn(relay_runner_events(
        database_url.clone(),
        db.pool().clone(),
        runner_tx.clone(),
        schedule_notify.clone(),
    ));
    let term = terminal::TermHub::new();
    let runner_rpc = runner_rpc::RpcHub::new(uuid::Uuid::new_v4().simple().to_string(), None);
    let state = AppState {
        db,
        config,
        world,
        runners,
        world_tx,
        signal_tx,
        runner_tx,
        term,
        runner_rpc,
    };
    tokio::spawn(sweep_runner_leases(state.clone()));
    tokio::spawn(watch_open_files(file_limit));
    loka_shared::pricing::spawn_refresh();
    tokio::spawn(sweep_terminal_sessions(state.clone()));
    tokio::spawn(loka_shared::feeds::poll_loop(state.world.clone(), schedule_notify.clone()));
    tokio::spawn(loka_shared::connections::refresh_loop(state.world.clone(), schedule_notify.clone()));
    tokio::spawn(loka_shared::wake_gates::gate_loop(state.world.clone(), state.world_tx.subscribe()));
    tokio::spawn(run_runner_schedules(state.clone(), schedule_notify));

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin, _| origin.to_str().is_ok_and(|origin| auth::LocalPolicy::current().origin_ok(origin))))
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PUT,
            axum::http::Method::PATCH,
            axum::http::Method::DELETE,
            axum::http::Method::OPTIONS,
        ])
        .allow_headers([
            axum::http::header::CONTENT_TYPE,
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderName::from_static(auth::APP_SESSION_HEADER),
        ]);

    let api = Router::new()
        .route(
            "/tasks",
            get(routes::tasks::list).post(routes::tasks::create),
        )
        .route(
            "/tasks/{id}",
            patch(routes::tasks::update).delete(routes::tasks::delete),
        )
        .route("/users", get(routes::users::list))
        .route("/config", get(routes::config::get))
        .route(
            "/world/agents",
            get(routes::world::list_agents).post(routes::world::create_agent),
        )
        .route(
            "/world/agents/{id}",
            get(routes::world::get_agent)
                .patch(routes::world::update_agent)
                .delete(routes::world::delete_agent),
        )
        .route("/world/agents/{id}/efforts", get(routes::world::agent_efforts))
        .route("/world/agents/{id}/tidy", post(routes::world::tidy_agent))
        .route("/world/agents/{id}/reset-context", post(routes::world::reset_context))
        .route("/world/agents/{id}/context", get(routes::world::agent_context).patch(routes::world::update_context))
        .route("/world/agents/{id}/context/compact", post(routes::world::compact_context))
        .route("/world/agents/{id}/context/reset", post(routes::world::reset_agent_context))
        .route("/world/agents/{id}/fork", post(routes::world::fork_agent))
        .route(
            "/world/agents/{id}/messages",
            get(routes::world::list_messages).post(routes::world::post_message),
        )
        .route("/world/agents/{id}/stop", post(routes::world::stop_reply))
        .route("/world/agents/{id}/messages/{message_id}", patch(routes::world::edit_message))
        .route("/world/agents/{id}/messages/{message_id}/rewind", post(routes::world::rewind_message))
        .route("/world/agents/{id}/messages/{message_id}/replies", get(routes::world::list_replies))
        .route("/world/agents/{id}/needs-input", get(routes::world::list_agent_needs_input))
        .route("/world/agents/{id}/dismiss-all-input", post(routes::world::dismiss_all_agent_input))
        .route("/world/needs-input", get(routes::world::list_needs_input))
        .route("/world/input-tags", get(routes::world::list_input_tags).post(routes::world::create_input_tag))
        .route("/world/input-tags/reorder", post(routes::world::reorder_input_tags))
        .route(
            "/world/input-tags/{id}",
            patch(routes::world::update_input_tag).delete(routes::world::delete_input_tag),
        )
        .route("/world/agents/{id}/rule-offer/{message_id}", post(routes::world::answer_rule_offer))
        .route("/world/agents/{id}/outcome-offer/{message_id}", post(routes::world::answer_outcome_offer))
        .route("/world/agents/{id}/sessions", get(routes::world::list_sessions))
        .route("/world/agents/{id}/runs", get(routes::world::list_runs))
        .route("/world/agents/{id}/usage", get(routes::world::agent_usage))
        .route("/world/usage/ledgers", get(routes::world::usage_ledgers))
        .route("/world/usage/ledgers/ab", get(routes::world::usage_ledgers_ab))
        .route(
            "/world/agents/{id}/schedules",
            get(routes::world::list_schedules).post(routes::world::create_schedule),
        )
        .route(
            "/world/agents/{id}/schedules/{schedule_id}",
            patch(routes::world::toggle_schedule).delete(routes::world::delete_schedule),
        )
        .route("/world/agents/{id}/waits", get(routes::world::list_waits))
        .route("/world/agents/{id}/waits/{kind}/{wait_id}", delete(routes::world::cancel_wait))
        .route(
            "/world/rules",
            get(routes::world::list_rules).post(routes::world::create_rule),
        )
        .route(
            "/world/rules/{id}",
            patch(routes::world::update_rule).delete(routes::world::delete_rule),
        )
        .route("/world/assistant", post(routes::world::ensure_assistant))
        .route("/world/onboarding", post(routes::onboarding::start))
        .route("/world/welcome", post(routes::onboarding::welcome))
        .route("/world/agents/{id}/asides", post(routes::world::ask_aside))
        .route("/world/agents/{id}/quick", post(routes::quick::start))
        .route("/world/quick", get(routes::quick::list))
        .route("/world/quick/{id}", get(routes::quick::read))
        .route("/world/quick/{id}/messages", post(routes::quick::send))
        .route("/world/quick/{id}/close", post(routes::quick::close))
        .route("/world/quick/{id}/voice", post(routes::voice::start_quick))
        .route("/world/quick/{id}/voice/greeting", get(routes::voice::greeting_quick))
        .route("/world/quick/{id}/voice/status", get(routes::voice::status_quick))
        .route("/world/quick/{id}/voice/lines", post(routes::voice::lines_quick))
        .route("/world/agents/{id}/direct", post(routes::world::start_direct))
        .route("/world/agents/{id}/voice", post(routes::voice::start))
        .route("/world/agents/{id}/voice/token", post(routes::voice::token))
        .route("/world/agents/{id}/voice/status", get(routes::voice::status))
        .route("/world/agents/{id}/voice/greeting", get(routes::voice::greeting))
        .route("/world/agents/{id}/voice/lines", post(routes::voice::lines))
        .route("/world/dictation", get(routes::voice::dictation))
        .route("/world/dictation/transcribe", post(routes::voice::dictate).layer(routes::voice::dictate_body_limit()))
        .route("/world/agents/{id}/feeds", get(routes::feeds::list).post(routes::feeds::create))
        .route(
            "/world/agents/{id}/feeds/{feed_id}",
            patch(routes::feeds::update).delete(routes::feeds::remove),
        )
        .route("/world/agents/{id}/feeds/{feed_id}/secret", post(routes::feeds::rotate))
        .route("/world/agents/{id}/feeds/{feed_id}/secret/reveal", post(routes::feeds::reveal))
        .route(
            "/world/agents/{id}/subscriptions",
            get(routes::world::get_subscriptions).put(routes::world::set_subscriptions),
        )
        .route(
            "/world/agents/{id}/watches",
            get(routes::github::watches).post(routes::github::add_watch),
        )
        .route("/world/agents/{id}/watches/{watch_id}", patch(routes::github::update_watch).delete(routes::github::remove_watch))
        .route(
            "/world/mcp-servers",
            get(routes::world::list_mcp_servers).post(routes::world::install_mcp_server),
        )
        .route("/world/mcp-servers/{id}", delete(routes::world::delete_mcp_server))
        .route(
            "/world/skills",
            get(routes::world::list_skills).post(routes::world::install_skill),
        )
        .route("/world/skills/{id}", delete(routes::world::delete_skill))
        .route("/world/agents/{id}/kit", get(routes::world::agent_kit))
        .route("/world/kit/catalog", get(routes::world::list_kit_catalog))
        .route(
            "/world/kit/catalog/{slug}/install",
            post(routes::world::install_kit_catalog_item),
        )
        .route(
            "/world/agents/{id}/omp-config",
            get(routes::omp_config::get)
                .put(routes::omp_config::save)
                .delete(routes::omp_config::delete),
        )
        .route("/world/agents/{id}/omp-config/equip", post(routes::omp_config::equip))
        .route(
            "/world/agents/{id}/mcp-servers/{server_id}",
            post(routes::world::attach_mcp).delete(routes::world::detach_mcp),
        )
        .route(
            "/world/agents/{id}/skills/{skill_id}",
            post(routes::world::attach_skill).delete(routes::world::detach_skill),
        )
        .route("/world/sessions", get(routes::world::list_session_briefs))
        .route("/world/sessions/{id}/runs", get(routes::world::session_runs))
        .route("/world/sessions/{id}/messages", post(routes::world::session_followup))
        .route("/world/sessions/{id}/review", post(routes::world::session_review))
        .route("/world/runs/{id}/text", get(routes::world::run_text))
        .route("/world/runs/{id}/events", get(routes::world::run_events))
        .route("/world/runs/{id}/transcript", get(routes::world::run_transcript))
        .route("/world/runs/{id}/retry", post(routes::world::retry_run))
        .route("/world/runs/{id}/stop", post(routes::world::stop_run))
        .route(
            "/world/uploads",
            post(routes::world::upload).layer(axum::extract::DefaultBodyLimit::max(routes::world::MAX_UPLOAD + 4096)),
        )
        .route("/world/notifications", get(routes::world::notifications))
        .route("/world/away", get(routes::world::away_summary))
        .route("/world/notifications/seen", post(routes::world::notifications_seen))
        .route("/world/notifications/clear", post(routes::world::notifications_clear))
        .route(
            "/world/runners",
            get(routes::runners::list).post(routes::runners::create),
        )
        .route(
            "/world/runners/{id}",
            patch(routes::runners::update).delete(routes::runners::revoke),
        )
        .route("/world/runners/t3/pair", post(routes::runners::t3_pair))
        .route("/world/runners/{id}/t3/repair", post(routes::runners::t3_repair))
        .route("/world/runners/{id}/t3/retry", post(routes::runners::t3_retry))
        .route("/world/runners/{id}/t3/runtime-requests/respond", post(routes::runners::t3_respond_runtime_request))
        .route("/world/runners/{id}/t3/projects", get(routes::runners::t3_projects_list))
        .route("/world/runners/{id}/t3/projects/entries", get(routes::runners::t3_projects_list_entries))
        .route("/world/runners/{id}/t3/threads/{thread_id}/diff", get(routes::runners::t3_thread_diff))
        .route("/world/sessions/{id}/t3/diff", get(routes::runners::t3_session_diff))
        .route(
            "/world/agents/{id}/runner",
            get(routes::runners::get_agent_runner).patch(routes::runners::set_agent_runner),
        )
        .route(
            "/world/agents/{id}/handoff",
            post(routes::runners::handoff_agent),
        )
        .route(
            "/world/environment",
            get(routes::environment::list),
        )
        .route(
            "/world/environment/{name}",
            axum::routing::put(routes::environment::save)
                .delete(routes::environment::delete_entry),
        )
        .route(
            "/world/environment/providers/{id}/check",
            axum::routing::post(routes::environment::check_provider),
        )
        .route(
            "/world/environment/wanted/{agent_id}/{name}",
            axum::routing::delete(routes::environment::dismiss_wanted),
        )
        .route(
            "/world/environment/{name}/agents",
            axum::routing::put(routes::environment::set_agents),
        )
        .route(
            "/world/environment/{name}/variants/{environment}",
            axum::routing::put(routes::environment::save_variant).delete(routes::environment::delete_variant),
        )
        .route("/world/environment/choices", axum::routing::put(routes::environment::choose))
        .route(
            "/world/environment/import",
            axum::routing::post(routes::environment::import)
                .layer(axum::extract::DefaultBodyLimit::max(routes::environment::MAX_IMPORT_BYTES)),
        )
        .route(
            "/world/command-rules",
            get(routes::environment::list_command_rules).post(routes::environment::add_command_rule),
        )
        .route(
            "/world/command-rules/{id}",
            axum::routing::delete(routes::environment::delete_command_rule),
        )
        .route(
            "/world/host-permissions",
            get(routes::environment::list_host_permissions).post(routes::environment::add_host_permission),
        )
        .route(
            "/world/host-permissions/{id}",
            axum::routing::delete(routes::environment::delete_host_permission),
        )
        .route("/world/shared-keys", get(routes::environment::list_shared))
        .route(
            "/world/shared-keys/{name}",
            axum::routing::put(routes::environment::save_shared).delete(routes::environment::delete_shared),
        )
        .route("/world/shared-keys/{name}/agents", axum::routing::put(routes::environment::set_shared_agents))
        .route(
            "/world/channels",
            get(routes::world::list_channels).post(routes::world::create_channel),
        )
        .route("/world/starter-team", get(routes::starter_team::plan).post(routes::starter_team::build))
        .route("/world/setup-scan", post(routes::setup_scan::offer))
        .route("/world/teams", get(routes::teams::list).post(routes::teams::create))
        .route("/world/teams/{id}", get(routes::teams::get).patch(routes::teams::update).delete(routes::teams::delete))
        .route("/world/teams/{id}/members", post(routes::teams::add_members))
        .route("/world/teams/{id}/members/{kind}/{member_id}", delete(routes::teams::remove_member))
        .route("/world/dms", post(routes::world::open_dm))
        .route("/world/messages/{reference}", get(routes::world::resolve_message_link))
        .route("/world/messages/{id}/dismiss-input", post(routes::world::dismiss_message_input))
        .route("/world/messages/{id}/reopen-input", post(routes::world::reopen_message_input))
        .route("/world/search", get(routes::world::search))
        .route("/world/readiness", get(routes::readiness::get))
        .route("/world/embeds/slack", get(routes::world::slack_embed))
        .route("/world/embeds/link", get(routes::link_preview::link_embed))
        .route("/world/embeds/link/image", get(routes::link_preview::link_image))
        .route("/world/embeds/site-icon", get(routes::link_preview::site_icon))
        .route("/world/channels/{id}", get(routes::world::get_channel))
        .route(
            "/world/channels/{id}/messages",
            get(routes::world::channel_messages).post(routes::world::post_channel),
        )
        .route("/world/channels/{id}/messages/{message_id}", patch(routes::world::edit_channel_message).delete(routes::world::delete_channel_message))
        .route("/world/channels/{id}/messages/{message_id}/replies", get(routes::world::channel_replies))
        .route("/world/channels/{id}/members", post(routes::world::add_channel_member))
        .route(
            "/world/channels/{id}/members/{kind}/{member_id}",
            delete(routes::world::remove_channel_member),
        )
        .route("/world/channels/{id}/read", post(routes::world::read_channel))
        .route("/world/me", get(routes::world::get_me).patch(routes::world::set_me))
        .route("/world/me/move-out", post(routes::move_out::move_out))
        .route("/world/me/avatar", axum::routing::put(routes::world::set_avatar).delete(routes::world::clear_avatar))
        .route("/world/people/{id}/avatar", get(routes::world::get_avatar))
        .route("/world/storage", get(routes::cleanup::report))
        .route("/world/storage/cleanup", post(routes::cleanup::cleanup))
        .route("/world/factory-reset", post(routes::factory_reset::factory_reset))
        .route("/world/tokens", get(routes::tokens::list).post(routes::tokens::create))
        .route("/world/tokens/{id}", delete(routes::tokens::revoke))
        .route("/world/github", get(routes::github::get).patch(routes::github::update))
        .route("/world/connections", get(routes::connections::list))
        .route("/world/connections/oauth/callback", get(routes::connections::oauth_callback))
        .route("/world/connections/linear/webhook", post(routes::connections::create_linear_webhook))
        .route("/world/connections/{provider}/start", post(routes::connections::start))
        .route("/world/connections/{id}", delete(routes::connections::disconnect))
        .route("/world/connections/{id}/confirm", post(routes::connections::confirm))
        .route("/world/connections/{id}/agents/{agent_id}", put(routes::connections::set_agent_grant))
        .route("/world/quests", get(routes::world::list_quests))
        .route("/world/shell/{id}", get(routes::shell::get_run))
        .route("/world/terminal/sessions", post(routes::terminal::open_session))
        .route("/world/terminal/sessions/{id}", delete(routes::terminal::close_session))
        .route("/world/shell/{id}/cancel", post(routes::shell::cancel))
        .route("/world/shell/{id}/share", post(routes::shell::share))
        .route("/world/tasks/{id}/room", get(routes::world::quest_room))
        .route("/world/tasks/{id}/room/messages", post(routes::rooms::post_room_message))
        .route("/world/tasks/{id}/members", get(routes::rooms::list_members).post(routes::rooms::add_member))
        .route("/world/tasks/{id}/room/members", get(routes::rooms::list_members).post(routes::rooms::add_member))
        .route("/world/agents/{id}/crew-preview", get(routes::rooms::crew_preview))
        .route("/world/tasks/{id}/members/{kind}/{member_id}", delete(routes::rooms::remove_member))
        .route("/world/tasks/{id}/questions", get(routes::rooms::list_questions))
        .route("/world/questions/{id}/answer", post(routes::rooms::answer_question))
        .route("/world/questions/{id}/pass-up", post(routes::rooms::pass_up))
        .route("/world/questions/{id}/park", post(routes::rooms::park))
        .route("/world/tasks/{id}/resume", post(routes::world::quest_resume))
        .route("/world/tasks/{id}/wait/cancel", post(routes::world::quest_cancel_wait))
        .route("/world/tasks/{id}/reasoning", get(routes::world::quest_reasoning).patch(routes::world::update_quest_reasoning))
        .route("/world/tasks/{id}/switch-model", post(routes::world::switch_quest_model))
        .route("/world/tasks/{id}/milestones", get(routes::world::list_milestones).post(routes::world::add_milestones))
        .route("/world/tasks/{id}/milestones/check", post(routes::world::check_milestones))
        .route("/world/milestones/{id}", patch(routes::world::update_milestone).delete(routes::world::delete_milestone))
        .route("/world/items", get(routes::world::list_items).post(routes::world::create_list))
        .route("/world/items/{id}", get(routes::world::get_item).patch(routes::world::update_item))
        .route("/world/schedules/{id}", get(routes::world::get_schedule))
        .route("/world/regions", get(routes::loka::list_regions))
        .route("/world/regions/{id}", get(routes::loka::get_region))
        .route("/world/loka/presets", get(routes::loka::presets))
        .route("/world/npcs/{id}/talk", get(routes::loka::npc_history).post(routes::loka::talk_to_npc))
        .route("/world/challenges", get(routes::loka::list_challenges))
        .route("/world/challenges/{id}", get(routes::loka::get_challenge))
        .route("/world/challenges/{id}/attempts", post(routes::loka::submit_attempt))
        .route("/world/attempts/{id}", get(routes::loka::get_attempt))
        .route("/world/adventures", get(routes::loka::list_adventures))
        .route("/world/progress", get(routes::loka::progress))
        .route("/world/academy/offer", post(routes::loka::offer))
        .route("/world/academy", put(routes::loka::set_academy))
        .route("/world/reports", get(routes::reports::list).post(routes::reports::create))
        .route("/world/reports/find", get(routes::reports::find))
        .route("/world/reports/{id}", get(routes::reports::get).patch(routes::reports::update).delete(routes::reports::delete))
        .route("/world/reports/{id}/revisions", get(routes::reports::revisions))
        .route("/world/reports/{id}/canvas", post(routes::reports::change_canvas))
        .route("/world/reports/{id}/practice", post(routes::reports::practice_this))
        .route("/world/reports/{id}/marks", post(routes::reports::add_mark))
        .route("/world/reports/{id}/presence", get(routes::reports::here).post(routes::reports::presence))
        .route("/world/reports/{id}/members", get(routes::reports::members))
        .route("/world/reports/{id}/room", post(routes::reports::room))
        .route("/world/reports/{id}/members/{user}", put(routes::reports::put_member).delete(routes::reports::delete_member))
        .route("/world/reports/{id}/marks/{mark}", patch(routes::reports::change_mark).delete(routes::reports::delete_mark))
        .route("/world/reports/{id}/revisions/{revision}", get(routes::reports::revision))
        .route("/world/reports/{id}/revisions/{revision}/restore", post(routes::reports::restore))
        .route("/world/reports/{id}/share", put(routes::pages::share))
        .route("/page-frame/{id}", get(routes::pages::frame))
        .route("/world/practice", get(routes::practice::list).post(routes::practice::create))
        .route("/world/practice/coaches", get(routes::practice::coaches))
        .route("/world/practice/attempts/{id}", get(routes::practice::attempt))
        .route("/world/practice/attempts/{id}/resend", post(routes::practice::resend))
        .route("/world/practice/{id}", get(routes::practice::get).patch(routes::practice::update))
        .route(
            "/world/practice/{id}/ready",
            post(routes::practice::ready).layer(axum::extract::DefaultBodyLimit::max(routes::practice::MAX_READY_BYTES)),
        )
        .route("/world/todos", get(routes::todos::list).post(routes::todos::create))
        .route("/world/todos/order", post(routes::todos::reorder))
        .route("/world/todos/{id}", get(routes::todos::get).patch(routes::todos::update))
        .route("/world/todos/{id}/decide", post(routes::todos::decide))
        .route("/world/todos/{id}/proposals", delete(routes::todos::clear_proposals))
        .route("/world/kits", get(routes::kits::list).post(routes::kits::publish))
        .route("/world/kits/preview", post(routes::kits::preview_ref))
        .route(
            "/world/kits/install",
            post(routes::kits::install_ref).layer(axum::extract::DefaultBodyLimit::max(loka_shared::kits::MAX_REMOTE_KIT_BYTES)),
        )
        .route("/world/kits/{id}", put(routes::kits::republish).delete(routes::kits::revoke))
        .route("/world/kits/{token}/install", post(routes::kits::install))
        .route("/world/events", get(routes::world::list_events))
        .route("/world/stream", get(routes::world::stream))
        .layer(middleware::from_fn_with_state(state.clone(), access::agent_guard))
        .layer(middleware::from_fn_with_state(state.clone(), access::role_middleware))
        .layer(middleware::from_fn_with_state(state.clone(), auth::auth_middleware));

    let runner_api = Router::new()
        .route("/{runner_id}/heartbeat", post(routes::runners::heartbeat))
        .route("/{runner_id}/claim", post(routes::runners::claim))
        .route("/{runner_id}/poll", post(routes::runners::poll))
        .route("/{runner_id}/pr-checks", post(routes::runners::pr_check))
        .route("/{runner_id}/shell/claim", post(routes::runners::shell_claim))
        .route("/{runner_id}/shell/{run_id}/output", post(routes::runners::shell_output))
        .route("/{runner_id}/shell/{run_id}/finish", post(routes::runners::shell_finish))
        .route("/{runner_id}/terminal/claim", post(routes::terminal::claim))
        .route("/{runner_id}/terminal/{session_id}/socket", get(routes::terminal::runner_socket))
        .route("/{runner_id}/slack", post(routes::runners::slack))
        .route("/{runner_id}/slack/watches", get(routes::runners::slack_watches))
        .route("/{runner_id}/github", post(routes::runners::github))
        .route("/{runner_id}/workspaces", post(routes::runners::workspaces))
        .route("/{runner_id}/disk", post(routes::runners::disk_low))
        .route("/{runner_id}/stream", get(routes::runners::stream))
        .route("/{runner_id}/rpc", get(routes::runners::rpc_socket))
        .route("/{runner_id}/t3/devices", get(routes::runners::t3_bridged_devices))
        .route("/{runner_id}/t3/{device_id}/heartbeat", post(routes::runners::t3_virtual_heartbeat))
        .route("/{runner_id}/t3/{device_id}/poll", post(routes::runners::t3_virtual_poll))
        .route(
            "/leases/{lease_id}/heartbeat",
            post(routes::runners::lease_heartbeat),
        )
        .route("/leases/{lease_id}/events", post(routes::runners::events))
        .route("/leases/{lease_id}/live", post(routes::runners::live))
        .route("/leases/{lease_id}/runtime-request", post(routes::runners::runtime_request))
        .route("/leases/{lease_id}/runtime-request/clear", post(routes::runners::clear_runtime_requests))
        .route(
            "/leases/{lease_id}/complete",
            post(routes::runners::complete),
        )
        .route("/leases/{lease_id}/mcp", post(routes::runners::mcp))
        .route("/leases/{lease_id}/host-grants/{grant}/claim", post(routes::runners::claim_host_grant))
        .route("/leases/{lease_id}/uploads/{upload_id}", get(routes::runners::lease_upload))
        .route(
            "/leases/{lease_id}/media",
            post(routes::runners::media).layer(axum::extract::DefaultBodyLimit::max(loka_shared::media::MAX_VIDEO + 4096)),
        )
        .route("/leases/{lease_id}/media/rollback", post(routes::runners::media_rollback))
        .layer(tower_http::decompression::RequestDecompressionLayer::new());

    let mcp_api = Router::new()
        .route("/mcp", post(mcp::handle).get(mcp::no_stream).delete(mcp::no_stream))
        .layer(axum::extract::DefaultBodyLimit::max(1024 * 1024))
        .layer(tower_http::decompression::RequestDecompressionLayer::new());

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/ready", get(ready))
        .route("/webhooks/linear", post(routes::webhooks::linear_webhook))
        .route("/webhooks/clickup", post(routes::webhooks::clickup_webhook))
        .route(
            "/webhooks/feeds/{token}",
            post(routes::feeds::webhook).layer(axum::extract::DefaultBodyLimit::max(
                loka_shared::feeds::WEBHOOK_BODY_LIMIT,
            )),
        )
        .merge(mcp_api)
        .route("/api/pages/{token}", get(routes::pages::link))
        .route("/api/kits/{token}", get(routes::kits::public_preview))
        .route("/api/world/marketplace", get(routes::marketplace::list_public))
        .route("/api/world/marketplace/{id}", get(routes::marketplace::get_public))
        .route("/api/page-frame/link/{token}", get(routes::pages::link_frame))
        .route("/api/page-kit.css", get(routes::pages::kit))
        .route("/api/terminal/socket", get(routes::terminal::browser_socket))
        .route("/api/app-session", get(auth::app_session_handoff))
        .route("/api/world/uploads/{id}", get(routes::world::get_upload))
        .nest("/api/runner", runner_api)
        .nest("/api", api.layer(tower_http::compression::CompressionLayer::new()))
        .route_layer(middleware::from_fn(metrics::track))
        .layer(cors)
        .with_state(state);

    let bind_host = std::env::var("API_BIND_HOST").ok().filter(|host| !host.trim().is_empty()).unwrap_or_else(|| auth::default_bind_host().into());
    let addr = SocketAddr::new(bind_host.parse()?, port);
    info!("API server listening on {addr}");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    keepalive::spawn()?;
    if auth::auth_disabled() {
        auth::app_session_secret();
        tracing::warn!(%addr, "AUTH_DISABLED=true: local pages that hold the app session act as the one local user (the desktop app hands its window the session; in development run loka-api login-link). Requests without it get 401. Never expose this API to other machines");
    }
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await?;

    Ok(())
}

async fn watch_open_files(limit: Option<u64>) {
    loop {
        tokio::time::sleep(Duration::from_secs(300)).await;
        let Some(open) = loka_shared::limits::open_files() else { return };
        match limit {
            Some(limit) if open as u64 * 5 >= limit * 4 => {
                tracing::warn!(open, limit, "Open files close to the limit")
            }
            _ => info!(open, limit, "Open files"),
        }
    }
}

async fn sweep_terminal_sessions(state: AppState) {
    let cadence = std::env::var("WORLD_TERMINAL_SWEEP_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(60)
        .clamp(5, 3600);
    loop {
        tokio::time::sleep(Duration::from_secs(cadence)).await;
        let stale = match state.world.stale_open_terminals(150).await {
            Ok(stale) => stale,
            Err(error) => {
                tracing::error!(%error, "terminal session sweep failed");
                continue;
            }
        };
        for session in stale {
            if state.term.is_live(session) {
                continue;
            }
            tracing::warn!(%session, "closing dead terminal session");
            let _ = state.world.close_terminal(session, "device_disconnected").await;
        }
    }
}

async fn ready(axum::extract::State(state): axum::extract::State<AppState>) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    let check = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(state.world.pool());
    let database = matches!(tokio::time::timeout(Duration::from_secs(3), check).await, Ok(Ok(1)));
    let status = if database { axum::http::StatusCode::OK } else { axum::http::StatusCode::SERVICE_UNAVAILABLE };
    (status, axum::Json(serde_json::json!({ "ok": database, "database": database })))
}

async fn sweep_runner_leases(state: AppState) {
    let mut last_tidy = std::time::Instant::now() - Duration::from_secs(3600);
    let mut last_stall_check = std::time::Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(15)).await;
        if last_stall_check.elapsed() >= Duration::from_secs(60) {
            last_stall_check = std::time::Instant::now();
            match loka_agent::runner_server::RunnerCoordinator::new(state.db.clone(), state.world.clone()).deliver_lost_quick_replies(None).await {
                Ok(0) => {}
                Ok(count) => tracing::warn!(count, "delivered quick chat replies that never became messages"),
                Err(error) => tracing::error!(%error, "delivering lost quick chat replies failed"),
            }
            match state.world.settle_merged_quests().await {
                Ok(settled) if !settled.is_empty() => {
                    tracing::info!(count = settled.len(), "settled quests whose pull request was already merged as done");
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "settling merged quests failed"),
            }
            match state.world.settle_cancelled_reviews().await {
                Ok(settled) if !settled.is_empty() => {
                    tracing::info!(count = settled.len(), "moved quests whose review was cancelled back to review");
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "settling cancelled reviews failed"),
            }
            if let Err(error) = loka_agent::runner_server::RunnerCoordinator::new(state.db.clone(), state.world.clone()).carry_on_withdrawn(None).await {
                tracing::error!(%error, "carrying on work behind withdrawn follow-ups failed");
            }
            match state.world.settle_cancelled_work().await {
                Ok(settled) if !settled.is_empty() => {
                    tracing::info!(count = settled.len(), "failed quests whose work run was cancelled so their agent can resume them");
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "settling cancelled work failed"),
            }
            match state.world.release_budget_pauses(None).await {
                Ok(released) if !released.is_empty() => {
                    tracing::info!(count = released.len(), "resumed agents after their daily budget reset");
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "daily budget release failed"),
            }
            match loka_shared::withdraw::stop_budget_paused_work(state.world.pool(), None).await {
                Ok(stopped) if !stopped.is_empty() => {
                    tracing::info!(runs = stopped.runs.len(), "stopped running work of agents over their budget");
                    routes::runners::finish_stopped(&state, &stopped).await;
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "stopping work over budget failed"),
            }
            match state.world.archived_due_for_deletion().await {
                Ok(due) => {
                    for (agent_id, name, owner) in due {
                        if let Err(error) = state.world.delete_agent(agent_id).await {
                            tracing::error!(%error, agent_id = %agent_id, "auto delete of an archived agent failed");
                            continue;
                        }
                        tracing::info!(agent_id = %agent_id, "deleted an archived agent on its auto delete date");
                        let event = loka_shared::world::NewEvent::new("agent.removed")
                            .payload(serde_json::json!({ "agent_id": agent_id, "name": name, "owner_user_id": owner, "auto_deleted": true }));
                        if let Err(error) = state.world.emit(event, None).await {
                            tracing::error!(%error, "failed to record an auto deleted agent");
                        }
                    }
                }
                Err(error) => tracing::error!(%error, "archived agent auto delete check failed"),
            }
            match state.runners.realign_session_devices().await {
                Ok(agents) => {
                    for agent_id in agents {
                        tracing::warn!(agent_id = %agent_id, "gave a device to first turns that were waiting without one");
                    }
                }
                Err(error) => tracing::error!(%error, "realigning session devices failed"),
            }
            match state.runners.stalled_on_offline_device().await {
                Ok(stalled) => {
                    for (agent_id, device) in stalled {
                        let detail = format!(
                            "Work is waiting, but {device} has been offline for over 5 minutes. Open Loka on that device, or move this agent to another one."
                        );
                        tracing::info!(agent_id = %agent_id, device = %device, "agent waiting on an offline device");
                        if let Err(error) = state.world.set_agent_status(agent_id, "error", Some(&detail)).await {
                            tracing::error!(%error, agent_id = %agent_id, "failed to flag agent waiting on an offline device");
                        }
                    }
                }
                Err(error) => tracing::error!(%error, "offline device check failed"),
            }
        }
        if last_tidy.elapsed() >= Duration::from_secs(3600) {
            last_tidy = std::time::Instant::now();
            if let Err(error) = sqlx::query("DELETE FROM world_tool_results WHERE expires_at <= NOW()")
                .execute(state.world.pool())
                .await
            {
                tracing::error!(%error, "failed to prune expired tool results");
            }
            match state.world.prune_done_timers(7).await {
                Ok(0) => {}
                Ok(removed) => tracing::info!(removed, "removed finished timers older than a week"),
                Err(error) => tracing::error!(%error, "failed to prune finished timers"),
            }
            match state.world.tidy_failed_turns(None, 24).await {
                Ok(0) => {}
                Ok(removed) => tracing::info!(removed, "removed empty failed main turns"),
                Err(error) => tracing::error!(%error, "failed to tidy failed main turns"),
            }
            match state.world.prune_ledgers(loka_shared::ledgers::LEDGER_RETENTION_DAYS).await {
                Ok((0, 0)) => {}
                Ok((prefix, wakes)) => tracing::info!(prefix, wakes, "pruned expired prefix and wake ledgers"),
                Err(error) => tracing::error!(%error, "failed to prune ledgers"),
            }
        }
        let coordinator = loka_agent::runner_server::RunnerCoordinator::new(
            state.db.clone(),
            state.world.clone(),
        );
        match state.runners.pending_completions(20).await {
            Ok(pending) => {
                for (lease, completion) in pending {
                    match coordinator.complete(&lease, &completion).await {
                        Ok(()) => {
                            if let Some(runner_id) = lease.runner_id {
                                if let Err(error) = state
                                    .runners
                                    .finish_completion(runner_id, lease.lease_id)
                                    .await
                                {
                                    tracing::error!(%error, lease_id = %lease.lease_id, "failed to close recovered completion");
                                }
                            }
                        }
                        Err(error) => {
                            tracing::error!(%error, lease_id = %lease.lease_id, "failed to recover runner completion");
                        }
                    }
                }
            }
            Err(error) => tracing::error!(%error, "failed to load pending runner completions"),
        }
        match state.runners.expire_stale().await {
            Ok(expired) if !expired.is_empty() => {
                tracing::warn!(count = expired.len(), "expired stale runner leases");
                if let Err(error) = coordinator.handle_expired(&expired).await {
                    tracing::error!(%error, "failed to finalize expired runner leases");
                }
            }
            Ok(_) => {}
            Err(error) => tracing::error!(%error, "runner lease sweep failed"),
        }
        if let Err(error) = state.world.settle_closed_wakes().await {
            tracing::error!(%error, "failed to settle closed wake ledgers");
        }
        if let Err(error) = state.runners.apply_pending_moves().await {
            tracing::error!(%error, "pending device moves failed");
        }
        match state.runners.expire_stale_shell_runs().await {
            Ok(expired) => {
                for ended in expired {
                    tracing::warn!(run_id = %ended.id, "shell run expired");
                    if let Err(error) = routes::shell::announce_shell_end(&state, &ended).await {
                        tracing::error!(%error, "failed to announce expired shell run");
                    }
                }
            }
            Err(error) => tracing::error!(%error, "shell run sweep failed"),
        }
    }
}

async fn run_runner_schedules(state: AppState, notify: Arc<tokio::sync::Notify>) {
    const MAX_SLEEP: Duration = Duration::from_secs(3600);
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let coordinator = loka_agent::runner_server::RunnerCoordinator::new(
            state.db.clone(),
            state.world.clone(),
        );
        if let Err(error) = coordinator.tick_schedules().await {
            tracing::error!(%error, "runner schedule pass failed");
        }
        let next = match (
            state.world.next_runner_schedule_at().await,
            state.world.next_timer_at().await,
        ) {
            (Ok(a), Ok(b)) => Some(match (a, b) {
                (Some(a), Some(b)) => a.min(b),
                (Some(at), None) | (None, Some(at)) => at,
                (None, None) => {
                    chrono::Utc::now() + chrono::Duration::seconds(MAX_SLEEP.as_secs() as i64)
                }
            }),
            (Err(error), _) | (_, Err(error)) => {
                tracing::error!(%error, "could not read next runner schedule time");
                None
            }
        };
        let wait = next
            .and_then(|at| (at - chrono::Utc::now()).to_std().ok())
            .unwrap_or(Duration::from_secs(30))
            .min(MAX_SLEEP)
            .max(Duration::from_millis(250));
        let _ = tokio::time::timeout(wait, notified).await;
    }
}

async fn relay_world_events(database_url: String, tx: tokio::sync::broadcast::Sender<loka_shared::world::EventWake>) {
    loop {
        match sqlx::postgres::PgListener::connect(&database_url).await {
            Ok(mut listener) => {
                if listener.listen(loka_shared::world::CHANNEL_EVENTS).await.is_ok() {
                    let _ = tx.send(loka_shared::world::EventWake::default());
                    while let Ok(n) = listener.recv().await {
                        let _ = tx.send(loka_shared::world::EventWake::from_payload(n.payload()));
                    }
                }
                tracing::warn!("world event listener dropped, reconnecting");
            }
            Err(e) => tracing::error!(error = %e, "world event listener failed to connect"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn relay_signals(database_url: String, tx: tokio::sync::broadcast::Sender<std::sync::Arc<loka_shared::world::WorldEvent>>) {
    loop {
        match sqlx::postgres::PgListener::connect(&database_url).await {
            Ok(mut listener) => {
                if listener.listen(loka_shared::signals::CHANNEL).await.is_ok() {
                    while let Ok(n) = listener.recv().await {
                        if let Some(event) = loka_shared::signals::decode(n.payload()) {
                            let _ = tx.send(std::sync::Arc::new(event));
                        }
                    }
                }
                tracing::warn!("world signal listener dropped, reconnecting");
            }
            Err(e) => tracing::error!(error = %e, "world signal listener failed to connect"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn wake_runner_and_bridge(
    pool: &sqlx::PgPool,
    tx: &runner_wakes::RunnerWakes,
    runner_id: uuid::Uuid,
) {
    tx.wake(runner_id);
    if let Ok(Some(bridge_id)) = loka_shared::runners::RunnerStore::new(pool.clone())
        .bridge_runner_of(runner_id)
        .await
    {
        tx.wake(bridge_id);
    }
}

async fn wake_pending_runners(pool: &sqlx::PgPool, tx: &runner_wakes::RunnerWakes) {
    if let Ok(runner_ids) = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT DISTINCT wake_id FROM (
           SELECT pending.runner_id AS wake_id FROM (
             SELECT a.runner_id FROM agent_profiles a
             JOIN agent_inbox i ON i.agent_id = a.id
             WHERE a.runner_id IS NOT NULL AND a.paused_reason IS NULL AND i.status = 'pending'
             UNION
             SELECT r.runner_id FROM session_runs r
             JOIN agent_profiles a ON a.id = r.agent_id
             WHERE r.runner_id IS NOT NULL AND a.paused_reason IS NULL AND r.status = 'queued'
           ) pending
           UNION
           SELECT w.bridge_runner_id AS wake_id FROM (
             SELECT a.runner_id FROM agent_profiles a
             JOIN agent_inbox i ON i.agent_id = a.id
             WHERE a.runner_id IS NOT NULL AND a.paused_reason IS NULL AND i.status = 'pending'
             UNION
             SELECT r.runner_id FROM session_runs r
             JOIN agent_profiles a ON a.id = r.agent_id
             WHERE r.runner_id IS NOT NULL AND a.paused_reason IS NULL AND r.status = 'queued'
           ) pending
           JOIN world_runners w ON w.id = pending.runner_id
           WHERE w.bridge_runner_id IS NOT NULL AND w.status <> 'revoked'
         ) wakes",
    )
    .fetch_all(pool)
    .await
    {
        for runner_id in runner_ids {
            tx.wake(runner_id);
        }
    }
}

async fn relay_runner_events(
    database_url: String,
    pool: sqlx::PgPool,
    tx: runner_wakes::RunnerWakes,
    schedules: Arc<tokio::sync::Notify>,
) {
    loop {
        match sqlx::postgres::PgListener::connect(&database_url).await {
            Ok(mut listener) => {
                let listened = listener
                    .listen_all([
                        loka_shared::runners::CHANNEL_RUNNER_JOBS,
                        loka_shared::world::CHANNEL_INBOX,
                        loka_shared::world::CHANNEL_SCHEDULES,
                    ])
                    .await;
                if listened.is_ok() {
                    schedules.notify_waiters();
                    wake_pending_runners(&pool, &tx).await;
                    while let Ok(notification) = listener.recv().await {
                        match notification.channel() {
                            loka_shared::runners::CHANNEL_RUNNER_JOBS => {
                                let payload = notification.payload().trim();
                                if payload.is_empty() {
                                    wake_pending_runners(&pool, &tx).await;
                                } else if let Ok(runner_id) = payload.parse() {
                                    wake_runner_and_bridge(&pool, &tx, runner_id).await;
                                }
                            }
                            loka_shared::world::CHANNEL_INBOX => {
                                let payload = notification.payload().trim();
                                if payload.is_empty() {
                                    wake_pending_runners(&pool, &tx).await;
                                } else if let Ok(agent_id) = payload.parse::<uuid::Uuid>() {
                                    let runners = loka_shared::runners::RunnerStore::new(pool.clone());
                                    if let Ok(Some(runner_id)) = runners.runner_for_stranded(agent_id).await {
                                        match runners.adopt_stranded(runner_id, Some(agent_id)).await {
                                            Ok(adopted) if !adopted.is_empty() => tracing::info!(%agent_id, %runner_id, "Put an agent with no device on its owner's online runner"),
                                            Ok(_) => {}
                                            Err(error) => tracing::warn!(%error, "could not place an agent on a runner"),
                                        }
                                    }
                                    if let Ok(Some(runner_id)) =
                                        sqlx::query_scalar::<_, uuid::Uuid>(
                                            "SELECT runner_id FROM agent_profiles WHERE id = $1",
                                        )
                                        .bind(agent_id)
                                        .fetch_optional(&pool)
                                        .await
                                    {
                                        wake_runner_and_bridge(&pool, &tx, runner_id).await;
                                        if let Ok(Some(secs)) = loka_shared::world::WorldStore::new(pool.clone())
                                            .inbox_settle_secs(Some(agent_id), false)
                                            .await
                                        {
                                            let tx = tx.clone();
                                            let pool = pool.clone();
                                            tokio::spawn(async move {
                                                tokio::time::sleep(Duration::from_secs_f64(secs + 0.25)).await;
                                                wake_runner_and_bridge(&pool, &tx, runner_id).await;
                                            });
                                        }
                                    }
                                }
                            }
                            loka_shared::world::CHANNEL_SCHEDULES => schedules.notify_waiters(),
                            _ => {}
                        }
                    }
                }
                tracing::warn!("runner event listener dropped, reconnecting");
            }
            Err(error) => tracing::error!(%error, "runner event listener failed to connect"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn print_login_link(base: Option<String>) -> anyhow::Result<()> {
    let Some(secret) = auth::saved_app_session() else {
        anyhow::bail!("No app session found. Start the API with AUTH_DISABLED=true and LOKA_APP_SESSION_FILE set first.");
    };
    let base = base
        .or_else(|| std::env::var("WORLD_APP_URL").ok())
        .map(|base| base.trim().to_string())
        .filter(|base| !base.is_empty())
        .unwrap_or_else(|| format!("http://localhost:{}", std::env::var("FRONTEND_PORT").ok().filter(|port| port.parse::<u16>().is_ok()).unwrap_or_else(|| "3000".into())));
    println!("{}", auth::login_link(&base, &secret));
    Ok(())
}

#[cfg(test)]
mod wake_tests {
    use super::*;

    #[tokio::test]
    async fn wake_pending_runners_wakes_only_runners_with_unpaused_work() -> anyhow::Result<()> {
        let Some(pool) = loka_shared::test_db::connect_with_max(4).await? else {
            return Ok(());
        };
        let tag = uuid::Uuid::new_v4().simple().to_string();
        let owner: uuid::Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Wake') RETURNING id")
            .bind(format!("wake-{tag}@example.test"))
            .fetch_one(&pool)
            .await?;
        let ready_runner: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO world_runners (owner_user_id, name, token_hash, status) VALUES ($1, $2, $3, 'online') RETURNING id",
        )
        .bind(owner)
        .bind(format!("ready-{tag}"))
        .bind(uuid::Uuid::new_v4().simple().to_string().into_bytes())
        .fetch_one(&pool)
        .await?;
        let paused_runner: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO world_runners (owner_user_id, name, token_hash, status) VALUES ($1, $2, $3, 'online') RETURNING id",
        )
        .bind(owner)
        .bind(format!("paused-{tag}"))
        .bind(uuid::Uuid::new_v4().simple().to_string().into_bytes())
        .fetch_one(&pool)
        .await?;
        let active_agent: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, runner_id) VALUES ($1, 'Ready', 'claude', 'sonnet', $2, $3) RETURNING id",
        )
        .bind(format!("ready-{tag}"))
        .bind(owner)
        .bind(ready_runner)
        .fetch_one(&pool)
        .await?;
        let paused_agent: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id, runner_id, paused_reason) VALUES ($1, 'Paused', 'claude', 'sonnet', $2, $3, 'budget') RETURNING id",
        )
        .bind(format!("paused-{tag}"))
        .bind(owner)
        .bind(paused_runner)
        .fetch_one(&pool)
        .await?;
        sqlx::query("INSERT INTO agent_inbox (agent_id, kind, payload) VALUES ($1, 'message', '{}'::jsonb), ($2, 'message', '{}'::jsonb)")
            .bind(active_agent)
            .bind(paused_agent)
            .execute(&pool)
            .await?;

        let wakes = runner_wakes::RunnerWakes::default();
        let mut ready_sub = wakes.subscribe(ready_runner);
        let mut paused_sub = wakes.subscribe(paused_runner);
        wake_pending_runners(&pool, &wakes).await;

        assert!(tokio::time::timeout(Duration::from_millis(200), ready_sub.woken()).await.is_ok());
        assert!(tokio::time::timeout(Duration::from_millis(200), paused_sub.woken()).await.is_err());

        sqlx::query("DELETE FROM agent_profiles WHERE id = ANY($1)").bind(vec![active_agent, paused_agent]).execute(&pool).await?;
        sqlx::query("DELETE FROM world_runners WHERE id = ANY($1)").bind(vec![ready_runner, paused_runner]).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
        Ok(())
    }
}
