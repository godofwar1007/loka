use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use loka_shared::access::Role;
use loka_shared::reports::{self, SharedPage};
use serde::{Deserialize, Serialize};
use tracing::error;
use uuid::Uuid;

use crate::auth::UserId;
use crate::AppState;

const SCRIPT_HOSTS: &str = "https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com https://cdn.tailwindcss.com https://code.jquery.com";
const FRAME_HOSTS: &str = "https://www.youtube-nocookie.com https://www.youtube.com https://player.vimeo.com";

pub fn frame_policy() -> String {
    [
        "sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox allow-modals allow-downloads".to_string(),
        "default-src 'none'".to_string(),
        format!("script-src 'unsafe-inline' 'unsafe-eval' {SCRIPT_HOSTS}"),
        format!("style-src 'unsafe-inline' https://fonts.googleapis.com {SCRIPT_HOSTS}"),
        format!("font-src data: https://fonts.gstatic.com {SCRIPT_HOSTS}"),
        "img-src https: data: blob:".to_string(),
        "media-src https: data: blob:".to_string(),
        format!("connect-src {SCRIPT_HOSTS}"),
        format!("frame-src {FRAME_HOSTS}"),
        "worker-src blob:".to_string(),
        "form-action 'none'".to_string(),
        "base-uri 'none'".to_string(),
        "frame-ancestors 'self'".to_string(),
    ]
    .join("; ")
}

fn internal(e: anyhow::Error) -> StatusCode {
    error!(error = %e, "page route failed");
    StatusCode::INTERNAL_SERVER_ERROR
}

fn framed(headers: &HeaderMap) -> bool {
    headers.get("sec-fetch-dest").and_then(|v| v.to_str().ok()).is_some_and(|dest| dest == "iframe")
}

fn frame_response(html: &str) -> Response {
    let mut res = reports::with_page_kit(html).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    if let Ok(policy) = HeaderValue::from_str(&frame_policy()) {
        h.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    h.insert("cross-origin-embedder-policy", HeaderValue::from_static("credentialless"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    h.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    res
}

pub async fn frame(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, StatusCode> {
    if !framed(&headers) {
        return Ok(Redirect::to(&format!("/app?report={id}")).into_response());
    }
    let report = super::reports::readable_page(&state, user.0, role, id).await?;
    if !report.is_html() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(frame_response(&report.body))
}

pub async fn link_frame(State(state): State<AppState>, headers: HeaderMap, Path(token): Path<String>) -> Result<Response, StatusCode> {
    if !framed(&headers) {
        return Ok(Redirect::to(&format!("/p/{token}")).into_response());
    }
    let page = state.world.shared_page(&token).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    if page.format != "html" {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(frame_response(&page.body))
}

pub async fn link(State(state): State<AppState>, Path(token): Path<String>) -> Result<Response, StatusCode> {
    let page: SharedPage = state.world.shared_page(&token).await.map_err(internal)?.ok_or(StatusCode::NOT_FOUND)?;
    let mut res = Json(page).into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex"));
    Ok(res)
}

pub async fn kit() -> Response {
    let mut res = reports::PAGE_KIT.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    res
}

#[derive(Deserialize)]
pub struct ShareBody {
    on: bool,
}

#[derive(Serialize)]
pub struct ShareState {
    url: Option<String>,
}

pub async fn share(
    State(state): State<AppState>,
    Extension(user): Extension<UserId>,
    Extension(role): Extension<Role>,
    Path(id): Path<Uuid>,
    Json(body): Json<ShareBody>,
) -> Result<Json<ShareState>, (StatusCode, String)> {
    let report = super::reports::manageable_page(&state, user.0, role, id).await.map_err(|code| (code, String::new()))?;
    if report.kind != "doc" {
        return Err((StatusCode::BAD_REQUEST, "Only written pages can be shared with a link.".into()));
    }
    let token = state.world.share_link(id, body.on).await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(ShareState { url: token.as_deref().map(reports::share_url) }))
}
