use std::time::Duration;

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::feeds;

const PAGE_LIMIT: usize = 768 * 1024;
const IMAGE_LIMIT: usize = 3 * 1024 * 1024;
const TITLE_MAX: usize = 200;
const DESCRIPTION_MAX: usize = 360;
const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif", "image/avif"];

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct LinkMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restricted: Option<bool>,
}

impl LinkMeta {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LinkPreview {
    pub url: String,
    pub site: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<LinkMeta>,
}

impl LinkPreview {
    fn basic(url: String, site: String, title: Option<String>, description: Option<String>, image: Option<String>) -> Self {
        Self {
            url,
            site,
            title,
            description,
            image,
            kind: None,
            author: None,
            author_handle: None,
            author_avatar: None,
            published_at: None,
            media_kind: None,
            meta: None,
        }
    }

    pub fn has_content(&self) -> bool {
        self.title.is_some() || self.description.is_some() || self.image.is_some() || self.kind.is_some()
    }
}

async fn read_limited(mut resp: reqwest::Response, limit: usize, truncate: bool) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > limit {
            if truncate {
                body.extend_from_slice(&chunk[..limit - body.len()]);
                break;
            }
            bail!("the file is larger than {} KB", limit / 1024);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn content_type(resp: &reqwest::Response) -> String {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn web_url(raw: Option<String>) -> Option<String> {
    raw.filter(|u| u.starts_with("https://") || u.starts_with("http://"))
}

fn non_empty_meta(meta: LinkMeta) -> Option<LinkMeta> {
    (!meta.is_empty()).then_some(meta)
}

fn x_status_parts(url: &reqwest::Url) -> Option<(String, String)> {
    let host = url.host_str()?.trim_start_matches("www.").trim_start_matches("mobile.").to_ascii_lowercase();
    if host != "x.com" && host != "twitter.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if segs.len() < 3 || (!segs[1].eq_ignore_ascii_case("status") && !segs[1].eq_ignore_ascii_case("statuses")) {
        return None;
    }
    let user = segs[0];
    let id = segs[2];
    if user.is_empty() || user.len() > 20 || !user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    if id.is_empty() || id.len() > 24 || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((user.to_string(), id.to_string()))
}

#[derive(Deserialize)]
struct FxResponse {
    tweet: Option<FxTweet>,
}

#[derive(Deserialize)]
struct FxTweet {
    text: Option<String>,
    author: Option<FxAuthor>,
    media: Option<FxMedia>,
    created_timestamp: Option<i64>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct FxAuthor {
    name: Option<String>,
    screen_name: Option<String>,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct FxMedia {
    photos: Option<Vec<FxPhoto>>,
    videos: Option<Vec<FxVideo>>,
}

#[derive(Deserialize)]
struct FxPhoto {
    url: Option<String>,
}

#[derive(Deserialize)]
struct FxVideo {
    thumbnail_url: Option<String>,
}

#[derive(Deserialize)]
struct XoEmbed {
    author_name: Option<String>,
    html: Option<String>,
}

fn strip_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn parse_fx_tweet(canonical_url: &str, fallback_user: &str, body: &[u8]) -> Option<LinkPreview> {
    let parsed: FxResponse = serde_json::from_slice(body).ok()?;
    let tweet = parsed.tweet?;
    let handle = tweet.author.as_ref().and_then(|a| a.screen_name.as_deref()).unwrap_or(fallback_user).trim_start_matches('@');
    let author_name = tweet.author.as_ref().and_then(|a| a.name.as_deref()).map(|s| clean(s, 80)).filter(|s| !s.is_empty());
    let title = Some(match &author_name {
        Some(name) => format!("{name} (@{handle})"),
        None => format!("@{handle}"),
    });
    let description = tweet.text.as_deref().map(|t| clean_multiline(t, DESCRIPTION_MAX)).filter(|t| !t.is_empty());
    let photo = tweet.media.as_ref().and_then(|m| m.photos.as_ref()).and_then(|p| p.first()).and_then(|p| p.url.clone());
    let video_thumb = tweet.media.as_ref().and_then(|m| m.videos.as_ref()).and_then(|v| v.first()).and_then(|v| v.thumbnail_url.clone());
    let (image, media_kind) = if let Some(u) = web_url(video_thumb) {
        (Some(u), Some("video".to_string()))
    } else if let Some(u) = web_url(photo) {
        (Some(u), Some("photo".to_string()))
    } else {
        (None, None)
    };
    let author_avatar = web_url(tweet.author.as_ref().and_then(|a| a.avatar_url.clone()));
    let published_at = tweet
        .created_timestamp
        .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
        .map(|dt| dt.to_rfc3339())
        .or_else(|| tweet.created_at.as_deref().map(|s| clean(s, 64)).filter(|s| !s.is_empty()));
    Some(LinkPreview {
        url: canonical_url.to_string(),
        site: "X".to_string(),
        title,
        description,
        image,
        kind: Some("x_post".to_string()),
        author: author_name.or_else(|| Some(format!("@{handle}"))),
        author_handle: Some(handle.to_string()),
        author_avatar,
        published_at,
        media_kind,
        meta: None,
    })
}

fn parse_x_oembed(canonical_url: &str, fallback_user: &str, body: &[u8]) -> Option<LinkPreview> {
    let parsed: XoEmbed = serde_json::from_slice(body).ok()?;
    let author = parsed.author_name.as_deref().map(|s| clean(s, 80)).filter(|s| !s.is_empty());
    let handle = fallback_user.trim_start_matches('@');
    let title = Some(match &author {
        Some(name) => format!("{name} (@{handle})"),
        None => format!("@{handle}"),
    });
    let description = parsed.html.as_deref().map(|h| clean(&strip_html(h), DESCRIPTION_MAX)).filter(|t| !t.is_empty());
    Some(LinkPreview {
        url: canonical_url.to_string(),
        site: "X".to_string(),
        title,
        description,
        image: None,
        kind: Some("x_post".to_string()),
        author: author.or_else(|| Some(format!("@{handle}"))),
        author_handle: Some(handle.to_string()),
        author_avatar: None,
        published_at: None,
        media_kind: None,
        meta: None,
    })
}

async fn preview_x(_url: &reqwest::Url, user: &str, id: &str) -> Result<LinkPreview> {
    let canonical = format!("https://x.com/{user}/status/{id}");
    let fx_url = format!("https://api.fxtwitter.com/{user}/status/{id}");
    if let Ok(resp) = feeds::get_public_quick(&fx_url, Duration::from_secs(5), "application/json").await {
        if let Ok(body) = read_limited(resp, PAGE_LIMIT, true).await {
            if let Some(found) = parse_fx_tweet(&canonical, user, &body) {
                return Ok(found);
            }
        }
    }
    let mut oembed = reqwest::Url::parse("https://publish.twitter.com/oembed")?;
    oembed.query_pairs_mut().append_pair("url", &canonical).append_pair("omit_script", "true");
    if let Ok(resp) = feeds::get_public_quick(oembed.as_str(), Duration::from_secs(5), "application/json").await {
        if let Ok(body) = read_limited(resp, PAGE_LIMIT, true).await {
            if let Some(found) = parse_x_oembed(&canonical, user, &body) {
                return Ok(found);
            }
        }
    }
    bail!("could not load X post preview")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GitHubTarget {
    Pull { owner: String, repo: String, number: u64 },
    Issue { owner: String, repo: String, number: u64 },
    Repo { owner: String, repo: String },
}

const GITHUB_RESERVED: &[&str] = &[
    "about", "account", "apps", "collections", "contact", "customer-stories", "enterprise", "events", "explore", "features", "issues", "login", "marketplace", "new", "notifications", "orgs",
    "pricing", "pulls", "search", "security", "settings", "signup", "sponsors", "team", "topics", "trending",
];

fn valid_gh_owner(s: &str) -> bool {
    !s.is_empty() && s.len() <= 39 && !GITHUB_RESERVED.contains(&s.to_ascii_lowercase().as_str()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn valid_gh_repo(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn github_target(url: &reqwest::Url) -> Option<GitHubTarget> {
    let host = url.host_str()?.trim_start_matches("www.").to_ascii_lowercase();
    if host != "github.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return None;
    }
    let owner = segs[0];
    let repo = segs[1].strip_suffix(".git").unwrap_or(segs[1]);
    if !valid_gh_owner(owner) || !valid_gh_repo(repo) {
        return None;
    }
    if segs.len() >= 4 && segs[2].eq_ignore_ascii_case("pull") {
        if let Ok(number) = segs[3].parse::<u64>() {
            return Some(GitHubTarget::Pull { owner: owner.to_string(), repo: repo.to_string(), number });
        }
    }
    if segs.len() >= 4 && segs[2].eq_ignore_ascii_case("issues") {
        if let Ok(number) = segs[3].parse::<u64>() {
            return Some(GitHubTarget::Issue { owner: owner.to_string(), repo: repo.to_string(), number });
        }
    }
    if segs.len() == 2 {
        return Some(GitHubTarget::Repo { owner: owner.to_string(), repo: repo.to_string() });
    }
    None
}

#[derive(Deserialize)]
struct GhUser {
    login: Option<String>,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct GhPull {
    title: Option<String>,
    state: Option<String>,
    merged: Option<bool>,
    draft: Option<bool>,
    user: Option<GhUser>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct GhIssue {
    title: Option<String>,
    state: Option<String>,
    state_reason: Option<String>,
    user: Option<GhUser>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct GhRepo {
    full_name: Option<String>,
    description: Option<String>,
    language: Option<String>,
    stargazers_count: Option<u64>,
    owner: Option<GhUser>,
}

fn parse_github_pull(url: &str, owner: &str, repo: &str, number: u64, body: &[u8]) -> Option<LinkPreview> {
    let pr: GhPull = serde_json::from_slice(body).ok()?;
    let title = pr.title.as_deref().map(|t| clean(t, TITLE_MAX)).filter(|t| !t.is_empty())?;
    let state = if pr.merged == Some(true) {
        "merged"
    } else if pr.draft == Some(true) {
        "draft"
    } else if pr.state.as_deref() == Some("closed") {
        "closed"
    } else {
        "open"
    };
    Some(LinkPreview {
        url: url.to_string(),
        site: "GitHub".to_string(),
        title: Some(title),
        description: None,
        image: None,
        kind: Some("github_pr".to_string()),
        author: pr.user.as_ref().and_then(|u| u.login.clone()),
        author_handle: pr.user.as_ref().and_then(|u| u.login.clone()),
        author_avatar: web_url(pr.user.as_ref().and_then(|u| u.avatar_url.clone())),
        published_at: pr.created_at,
        media_kind: None,
        meta: non_empty_meta(LinkMeta {
            repo: Some(format!("{owner}/{repo}")),
            number: Some(number),
            state: Some(state.to_string()),
            ..Default::default()
        }),
    })
}

fn parse_github_issue(url: &str, owner: &str, repo: &str, number: u64, body: &[u8]) -> Option<LinkPreview> {
    let issue: GhIssue = serde_json::from_slice(body).ok()?;
    let title = issue.title.as_deref().map(|t| clean(t, TITLE_MAX)).filter(|t| !t.is_empty())?;
    let state = match (issue.state.as_deref(), issue.state_reason.as_deref()) {
        (Some("closed"), Some("not_planned")) => "not_planned",
        (Some("closed"), _) => "closed",
        _ => "open",
    };
    Some(LinkPreview {
        url: url.to_string(),
        site: "GitHub".to_string(),
        title: Some(title),
        description: None,
        image: None,
        kind: Some("github_issue".to_string()),
        author: issue.user.as_ref().and_then(|u| u.login.clone()),
        author_handle: issue.user.as_ref().and_then(|u| u.login.clone()),
        author_avatar: web_url(issue.user.as_ref().and_then(|u| u.avatar_url.clone())),
        published_at: issue.created_at,
        media_kind: None,
        meta: non_empty_meta(LinkMeta {
            repo: Some(format!("{owner}/{repo}")),
            number: Some(number),
            state: Some(state.to_string()),
            ..Default::default()
        }),
    })
}

fn parse_github_repo(url: &str, owner: &str, repo: &str, body: &[u8]) -> Option<LinkPreview> {
    let info: GhRepo = serde_json::from_slice(body).ok()?;
    let full = info.full_name.unwrap_or_else(|| format!("{owner}/{repo}"));
    Some(LinkPreview {
        url: url.to_string(),
        site: "GitHub".to_string(),
        title: Some(full.clone()),
        description: info.description.as_deref().map(|d| clean(d, 220)).filter(|d| !d.is_empty()),
        image: None,
        kind: Some("github_repo".to_string()),
        author: info.owner.as_ref().and_then(|u| u.login.clone()),
        author_handle: info.owner.as_ref().and_then(|u| u.login.clone()),
        author_avatar: web_url(info.owner.as_ref().and_then(|u| u.avatar_url.clone())),
        published_at: None,
        media_kind: None,
        meta: non_empty_meta(LinkMeta {
            repo: Some(full),
            language: info.language.filter(|l| !l.trim().is_empty()),
            stars: info.stargazers_count,
            ..Default::default()
        }),
    })
}

fn github_restricted_fallback(url: &str, target: &GitHubTarget) -> LinkPreview {
    match target {
        GitHubTarget::Pull { owner, repo, number } => LinkPreview {
            url: url.to_string(),
            site: "GitHub".to_string(),
            title: Some(format!("GitHub Pull Request #{number}")),
            description: None,
            image: None,
            kind: Some("github_pr".to_string()),
            author: None,
            author_handle: None,
            author_avatar: None,
            published_at: None,
            media_kind: None,
            meta: non_empty_meta(LinkMeta {
                repo: Some(format!("{owner}/{repo}")),
                number: Some(*number),
                restricted: Some(true),
                ..Default::default()
            }),
        },
        GitHubTarget::Issue { owner, repo, number } => LinkPreview {
            url: url.to_string(),
            site: "GitHub".to_string(),
            title: Some(format!("GitHub Issue #{number}")),
            description: None,
            image: None,
            kind: Some("github_issue".to_string()),
            author: None,
            author_handle: None,
            author_avatar: None,
            published_at: None,
            media_kind: None,
            meta: non_empty_meta(LinkMeta {
                repo: Some(format!("{owner}/{repo}")),
                number: Some(*number),
                restricted: Some(true),
                ..Default::default()
            }),
        },
        GitHubTarget::Repo { owner, repo } => LinkPreview {
            url: url.to_string(),
            site: "GitHub".to_string(),
            title: Some(format!("{owner}/{repo}")),
            description: None,
            image: None,
            kind: Some("github_repo".to_string()),
            author: None,
            author_handle: None,
            author_avatar: None,
            published_at: None,
            media_kind: None,
            meta: non_empty_meta(LinkMeta {
                repo: Some(format!("{owner}/{repo}")),
                restricted: Some(true),
                ..Default::default()
            }),
        },
    }
}

async fn preview_github(url: &str, target: &GitHubTarget) -> LinkPreview {
    let api_url = match target {
        GitHubTarget::Pull { owner, repo, number } => format!("https://api.github.com/repos/{owner}/{repo}/pulls/{number}"),
        GitHubTarget::Issue { owner, repo, number } => format!("https://api.github.com/repos/{owner}/{repo}/issues/{number}"),
        GitHubTarget::Repo { owner, repo } => format!("https://api.github.com/repos/{owner}/{repo}"),
    };
    if let Ok(resp) = feeds::get_public_quick(&api_url, Duration::from_secs(5), "application/vnd.github+json").await {
        if let Ok(body) = read_limited(resp, PAGE_LIMIT, true).await {
            let parsed = match target {
                GitHubTarget::Pull { owner, repo, number } => parse_github_pull(url, owner, repo, *number, &body),
                GitHubTarget::Issue { owner, repo, number } => parse_github_issue(url, owner, repo, *number, &body),
                GitHubTarget::Repo { owner, repo } => parse_github_repo(url, owner, repo, &body),
            };
            if let Some(found) = parsed {
                return found;
            }
        }
    }
    github_restricted_fallback(url, target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DiscordTarget {
    Invite(String),
    Message,
}

fn discord_target(url: &reqwest::Url) -> Option<DiscordTarget> {
    let host = url.host_str()?.trim_start_matches("www.").to_ascii_lowercase();
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if host == "discord.gg" {
        let code = segs.first().copied()?;
        if !code.is_empty() && code.len() <= 32 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Some(DiscordTarget::Invite(code.to_string()));
        }
    }
    if host == "discord.com" || host == "ptb.discord.com" || host == "canary.discord.com" || host == "discordapp.com" {
        if segs.first().is_some_and(|s| s.eq_ignore_ascii_case("invite")) {
            let code = segs.get(1).copied()?;
            if !code.is_empty() && code.len() <= 32 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Some(DiscordTarget::Invite(code.to_string()));
            }
        }
        if segs.first().is_some_and(|s| s.eq_ignore_ascii_case("channels")) && segs.len() >= 3 {
            return Some(DiscordTarget::Message);
        }
    }
    None
}

#[derive(Deserialize)]
struct DiscordInviteResp {
    guild: Option<DiscordGuild>,
    channel: Option<DiscordChannel>,
    approximate_member_count: Option<u64>,
    approximate_presence_count: Option<u64>,
}

#[derive(Deserialize)]
struct DiscordGuild {
    id: Option<String>,
    name: Option<String>,
    icon: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct DiscordChannel {
    name: Option<String>,
}

fn parse_discord_invite(url: &str, body: &[u8]) -> Option<LinkPreview> {
    let inv: DiscordInviteResp = serde_json::from_slice(body).ok()?;
    let guild = inv.guild?;
    let name = guild.name.as_deref().map(|n| clean(n, TITLE_MAX)).filter(|n| !n.is_empty())?;
    let icon = match (guild.id.as_deref(), guild.icon.as_deref()) {
        (Some(id), Some(hash)) if !id.is_empty() && !hash.is_empty() => {
            Some(format!("https://cdn.discordapp.com/icons/{id}/{hash}.png?size=128"))
        }
        _ => None,
    };
    let description = guild
        .description
        .as_deref()
        .map(|d| clean(d, 220))
        .filter(|d| !d.is_empty())
        .or_else(|| inv.channel.and_then(|c| c.name).map(|c| format!("#{c}")));
    Some(LinkPreview {
        url: url.to_string(),
        site: "Discord".to_string(),
        title: Some(name),
        description,
        image: None,
        kind: Some("discord_invite".to_string()),
        author: None,
        author_handle: None,
        author_avatar: icon,
        published_at: None,
        media_kind: None,
        meta: non_empty_meta(LinkMeta {
            members: inv.approximate_member_count,
            online: inv.approximate_presence_count,
            ..Default::default()
        }),
    })
}

async fn preview_discord(url: &str, target: &DiscordTarget) -> LinkPreview {
    match target {
        DiscordTarget::Invite(code) => {
            let api_url = format!("https://discord.com/api/v9/invites/{code}?with_counts=true");
            if let Ok(resp) = feeds::get_public_quick(&api_url, Duration::from_secs(5), "application/json").await {
                if let Ok(body) = read_limited(resp, PAGE_LIMIT, true).await {
                    if let Some(found) = parse_discord_invite(url, &body) {
                        return found;
                    }
                }
            }
            LinkPreview {
                url: url.to_string(),
                site: "Discord".to_string(),
                title: Some("Discord Server Invite".to_string()),
                description: None,
                image: None,
                kind: Some("discord_invite".to_string()),
                author: None,
                author_handle: None,
                author_avatar: None,
                published_at: None,
                media_kind: None,
                meta: None,
            }
        }
        DiscordTarget::Message => LinkPreview {
            url: url.to_string(),
            site: "Discord".to_string(),
            title: Some("Discord message".to_string()),
            description: None,
            image: None,
            kind: Some("discord_message".to_string()),
            author: None,
            author_handle: None,
            author_avatar: None,
            published_at: None,
            media_kind: None,
            meta: non_empty_meta(LinkMeta { restricted: Some(true), ..Default::default() }),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoogleDocKind {
    DriveFile,
    DriveFolder,
    Doc,
    Sheet,
    Slide,
    Form,
}

impl GoogleDocKind {
    fn kind_key(self) -> &'static str {
        match self {
            Self::DriveFile | Self::DriveFolder => "google_drive",
            Self::Doc => "google_doc",
            Self::Sheet => "google_sheet",
            Self::Slide => "google_slide",
            Self::Form => "google_form",
        }
    }

    fn site_name(self) -> &'static str {
        match self {
            Self::DriveFile | Self::DriveFolder => "Google Drive",
            Self::Doc => "Google Docs",
            Self::Sheet => "Google Sheets",
            Self::Slide => "Google Slides",
            Self::Form => "Google Forms",
        }
    }

    fn fallback_title(self) -> &'static str {
        match self {
            Self::DriveFile => "Google Drive File",
            Self::DriveFolder => "Google Drive Folder",
            Self::Doc => "Google Doc",
            Self::Sheet => "Google Sheet",
            Self::Slide => "Google Slides",
            Self::Form => "Google Form",
        }
    }

    fn file_kind(self) -> &'static str {
        match self {
            Self::DriveFile => "File",
            Self::DriveFolder => "Folder",
            Self::Doc => "Document",
            Self::Sheet => "Spreadsheet",
            Self::Slide => "Presentation",
            Self::Form => "Form",
        }
    }

    fn strip_suffix(self, title: &str) -> String {
        for suffix in [
            " - Google Drive",
            " - Google Docs",
            " - Google Sheets",
            " - Google Slides",
            " - Google Forms",
        ] {
            if let Some(base) = title.strip_suffix(suffix) {
                let trimmed = base.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
        title.to_string()
    }
}

fn google_doc_kind(url: &reqwest::Url) -> Option<GoogleDocKind> {
    let host = url.host_str()?.trim_start_matches("www.").to_ascii_lowercase();
    let path = url.path().to_ascii_lowercase();
    if host == "drive.google.com" {
        if path.contains("/folders/") {
            return Some(GoogleDocKind::DriveFolder);
        }
        if path.contains("/file/") || path.starts_with("/open") || path.starts_with("/uc") {
            return Some(GoogleDocKind::DriveFile);
        }
        return Some(GoogleDocKind::DriveFile);
    }
    if host == "docs.google.com" {
        if path.starts_with("/document/") {
            return Some(GoogleDocKind::Doc);
        }
        if path.starts_with("/spreadsheets/") {
            return Some(GoogleDocKind::Sheet);
        }
        if path.starts_with("/presentation/") {
            return Some(GoogleDocKind::Slide);
        }
        if path.starts_with("/forms/") {
            return Some(GoogleDocKind::Form);
        }
    }
    None
}

fn is_google_login_wall(title: Option<&str>, base: &reqwest::Url) -> bool {
    if base.host_str().is_some_and(|h| h.eq_ignore_ascii_case("accounts.google.com")) {
        return true;
    }
    let Some(t) = title else { return true };
    let lower = t.to_ascii_lowercase();
    lower.contains("sign-in")
        || lower.contains("sign in")
        || lower.starts_with("google drive:")
        || lower.starts_with("google docs:")
        || lower.starts_with("google sheets:")
        || lower.starts_with("google slides:")
        || lower.starts_with("meet google drive")
        || lower == "google drive"
        || lower == "google docs"
        || lower == "google sheets"
        || lower == "google slides"
        || lower == "google forms"
}

fn google_workspace_from_parsed(original_url: &str, kind: GoogleDocKind, final_url: &reqwest::Url, parsed: Option<LinkPreview>) -> LinkPreview {
    if let Some(p) = parsed {
        if !is_google_login_wall(p.title.as_deref(), final_url) {
            let title = p.title.map(|t| kind.strip_suffix(&t));
            let desc = p.description.filter(|d| {
                let l = d.to_ascii_lowercase();
                !l.contains("access google drive with a google account")
                    && !l.contains("create and edit web-based documents")
                    && !l.contains("create and edit spreadsheets")
                    && !l.contains("create and edit presentations")
            });
            return LinkPreview {
                url: original_url.to_string(),
                site: kind.site_name().to_string(),
                title: title.or_else(|| Some(kind.fallback_title().to_string())),
                description: desc,
                image: p.image,
                kind: Some(kind.kind_key().to_string()),
                author: None,
                author_handle: None,
                author_avatar: None,
                published_at: None,
                media_kind: None,
                meta: non_empty_meta(LinkMeta {
                    file_kind: Some(kind.file_kind().to_string()),
                    ..Default::default()
                }),
            };
        }
    }
    LinkPreview {
        url: original_url.to_string(),
        site: kind.site_name().to_string(),
        title: Some(kind.fallback_title().to_string()),
        description: None,
        image: None,
        kind: Some(kind.kind_key().to_string()),
        author: None,
        author_handle: None,
        author_avatar: None,
        published_at: None,
        media_kind: None,
        meta: non_empty_meta(LinkMeta {
            file_kind: Some(kind.file_kind().to_string()),
            restricted: Some(true),
            ..Default::default()
        }),
    }
}

async fn preview_google_workspace(url: &str, kind: GoogleDocKind) -> LinkPreview {
    if let Ok(resp) = feeds::get_public_quick(url, Duration::from_secs(5), "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5").await {
        let base = resp.url().clone();
        if content_type(&resp).contains("html") {
            if let Ok(body) = read_limited(resp, PAGE_LIMIT, true).await {
                let parsed = parse(&base, &String::from_utf8_lossy(&body));
                return google_workspace_from_parsed(url, kind, &base, Some(parsed));
            }
        }
    }
    let fallback_url = reqwest::Url::parse(url).unwrap_or_else(|_| reqwest::Url::parse("https://drive.google.com").unwrap());
    google_workspace_from_parsed(url, kind, &fallback_url, None)
}

fn title_from_slug(raw: &str) -> Option<String> {
    let decoded = percent_decode(raw);
    let spaced = decoded.replace(['-', '_'], " ");
    let cleaned = clean(&spaced, TITLE_MAX);
    (!cleaned.is_empty()).then_some(cleaned)
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn figma_target(url: &reqwest::Url) -> Option<(&'static str, Option<String>)> {
    let host = url.host_str()?.trim_start_matches("www.").to_ascii_lowercase();
    if host != "figma.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let kind = match segs.first()?.to_ascii_lowercase().as_str() {
        "design" | "file" => "Design",
        "board" => "FigJam",
        "proto" => "Prototype",
        "slides" => "Slides",
        "deck" => "Slides",
        _ => return None,
    };
    let name = segs.get(2).and_then(|s| title_from_slug(s));
    Some((kind, name))
}

fn is_loom_share(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_start_matches("www.").to_ascii_lowercase();
    host == "loom.com" && url.path().starts_with("/share/")
}

fn is_bot_or_login_wall(title: Option<&str>) -> bool {
    let Some(t) = title else { return false };
    let lower = t.to_ascii_lowercase();
    lower == "just a moment..."
        || lower == "attention required! | cloudflare"
        || lower == "access denied"
        || lower == "sign in - google accounts"
        || lower == "log in to figma"
}

pub async fn preview(url: &str) -> Result<LinkPreview> {
    if let Ok(parsed_url) = reqwest::Url::parse(url) {
        if let Some((user, id)) = x_status_parts(&parsed_url) {
            if let Ok(found) = preview_x(&parsed_url, &user, &id).await {
                return Ok(found);
            }
        }
        if let Some(target) = github_target(&parsed_url) {
            return Ok(preview_github(url, &target).await);
        }
        if let Some(target) = discord_target(&parsed_url) {
            return Ok(preview_discord(url, &target).await);
        }
        if let Some(kind) = google_doc_kind(&parsed_url) {
            return Ok(preview_google_workspace(url, kind).await);
        }
        if let Some((file_kind, slug_title)) = figma_target(&parsed_url) {
            let mut found = match fetch_html_preview(url).await {
                Ok(p) if !is_bot_or_login_wall(p.title.as_deref()) => p,
                _ => LinkPreview::basic(url.to_string(), "Figma".to_string(), slug_title.clone(), None, None),
            };
            found.site = "Figma".to_string();
            found.kind = Some("figma".to_string());
            if found.title.is_none() {
                found.title = slug_title.or_else(|| Some(format!("Figma {file_kind}")));
            }
            found.meta = non_empty_meta(LinkMeta {
                file_kind: Some(file_kind.to_string()),
                ..found.meta.unwrap_or_default()
            });
            return Ok(found);
        }
        if is_loom_share(&parsed_url) {
            let mut found = fetch_html_preview(url).await?;
            found.site = "Loom".to_string();
            found.kind = Some("loom".to_string());
            if found.image.is_some() {
                found.media_kind = Some("video".to_string());
            }
            return Ok(found);
        }
    }
    let found = fetch_html_preview(url).await?;
    if is_bot_or_login_wall(found.title.as_deref()) && found.image.is_none() {
        bail!("the page requires verification");
    }
    Ok(found)
}

async fn fetch_html_preview(url: &str) -> Result<LinkPreview> {
    let resp = feeds::get_public_quick(url, Duration::from_secs(6), "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5").await?;
    let base = resp.url().clone();
    if !content_type(&resp).contains("html") {
        bail!("the page is not HTML");
    }
    let body = read_limited(resp, PAGE_LIMIT, true).await?;
    Ok(parse(&base, &String::from_utf8_lossy(&body)))
}

pub async fn image(url: &str) -> Result<(String, Vec<u8>)> {
    let resp = feeds::get_public_quick(url, Duration::from_secs(8), "image/avif,image/webp,image/png,image/jpeg,image/gif;q=0.9").await?;
    let mime = content_type(&resp);
    if !IMAGE_TYPES.contains(&mime.as_str()) {
        bail!("the preview image is not a supported picture");
    }
    let body = read_limited(resp, IMAGE_LIMIT, false).await?;
    Ok((mime, body))
}

const ICON_LIMIT: usize = 256 * 1024;
const ICON_TYPES: &[&str] = &["image/x-icon", "image/vnd.microsoft.icon", "image/png", "image/jpeg", "image/webp", "image/gif"];

pub fn icon_host(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let valid = !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    valid.then_some(host)
}

pub async fn favicon(host: &str) -> Result<(String, Vec<u8>)> {
    let Some(host) = icon_host(host) else { bail!("not a site name") };
    let resp = feeds::get_public_quick(&format!("https://{host}/favicon.ico"), Duration::from_secs(5), "image/x-icon,image/png,image/webp,image/*;q=0.8").await?;
    if !resp.status().is_success() {
        bail!("the site has no icon");
    }
    let mime = match content_type(&resp).as_str() {
        "image/vnd.microsoft.icon" => "image/x-icon".to_string(),
        other => other.to_string(),
    };
    if !ICON_TYPES.contains(&mime.as_str()) {
        bail!("the site icon is not a supported picture");
    }
    let body = read_limited(resp, ICON_LIMIT, false).await?;
    if body.is_empty() {
        bail!("the site icon is empty");
    }
    Ok((mime, body))
}

pub fn parse(base: &reqwest::Url, html: &str) -> LinkPreview {
    let lower = html.to_ascii_lowercase();
    let head_end = lower.find("</head>").unwrap_or(html.len());
    let head = &html[..head_end];
    let head_metas = tags(head, "meta");
    let body_metas = if head_end < html.len() { tags(&html[head_end..], "meta") } else { Vec::new() };
    let find_meta = |list: &[Vec<(String, String)>], keys: &[&str]| {
        keys.iter().find_map(|key| {
            list.iter().find_map(|attrs| {
                let named = attr(attrs, "property").or_else(|| attr(attrs, "name"))?;
                if named.eq_ignore_ascii_case(key) { attr(attrs, "content").map(str::to_string) } else { None }
            })
        })
    };
    let meta = |keys: &[&str]| find_meta(&head_metas, keys).or_else(|| find_meta(&body_metas, keys));
    let clean_opt = |raw: Option<String>, max: usize| raw.map(|t| clean(&t, max)).filter(|t| !t.is_empty());
    let title = clean_opt(find_meta(&head_metas, &["og:title", "twitter:title"]), TITLE_MAX)
        .or_else(|| clean_opt(title_tag(head), TITLE_MAX))
        .or_else(|| clean_opt(find_meta(&body_metas, &["og:title", "twitter:title"]), TITLE_MAX));
    let description = clean_opt(meta(&["og:description", "twitter:description", "description"]), DESCRIPTION_MAX);
    let host = base.host_str().unwrap_or_default().trim_start_matches("www.").to_string();
    let site = meta(&["og:site_name"]).map(|t| clean(&t, 80)).filter(|t| !t.is_empty()).unwrap_or(host);
    let image = meta(&["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src"])
        .and_then(|raw| base.join(decode(raw.trim()).as_str()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.to_string());
    let og_type = meta(&["og:type"]).map(|t| t.trim().to_ascii_lowercase());
    let media_kind = og_type.as_deref().filter(|t| t.starts_with("video")).map(|_| "video".to_string());
    let published_at = clean_opt(meta(&["article:published_time", "og:published_time", "published_time"]), 64);
    let author = clean_opt(meta(&["author", "article:author"]), 80).filter(|a| !a.starts_with("http://") && !a.starts_with("https://"));
    let mut preview = LinkPreview::basic(base.to_string(), site, title, description, image);
    preview.media_kind = media_kind;
    preview.published_at = published_at;
    preview.author = author;
    preview
}

fn title_tag(head: &str) -> Option<String> {
    let lower = head.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open = start + lower[start..].find('>')? + 1;
    let close = open + lower[open..].find("</title")?;
    Some(head[open..close].to_string())
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn tags(html: &str, name: &str) -> Vec<Vec<(String, String)>> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("<{name}");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = lower[from..].find(&needle) {
        let start = from + found + needle.len();
        let Some(len) = lower[start..].find('>') else { break };
        let end = start + len;
        if html.is_char_boundary(start) && html.is_char_boundary(end) {
            out.push(attributes(&html[start..end]));
        }
        from = end + 1;
    }
    out
}

fn attributes(raw: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        let key_start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' && chars[i] != '/' {
            i += 1;
        }
        let key: String = chars[key_start..i].iter().collect::<String>().to_ascii_lowercase();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let quote = chars[i];
                i += 1;
                let value_start = i;
                while i < chars.len() && chars[i] != quote {
                    i += 1;
                }
                value = chars[value_start..i].iter().collect();
                i += 1;
            } else {
                let value_start = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                value = chars[value_start..i].iter().collect();
            }
        }
        if !key.is_empty() {
            out.push((key, value));
        }
    }
    out
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let Some(semi) = tail.find(';').filter(|s| *s <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32),
            _ if entity.starts_with('#') => entity[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn clean(text: &str, max: usize) -> String {
    let decoded = decode(text);
    let squashed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if squashed.chars().count() <= max {
        return squashed;
    }
    let cut: String = squashed.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

fn clean_multiline(text: &str, max: usize) -> String {
    let decoded = decode(text);
    let mut paragraphs = Vec::new();
    let mut current = Vec::new();
    for raw_line in decoded.lines() {
        let line = raw_line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join("\n"));
                current.clear();
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join("\n"));
    }
    let joined = paragraphs.join("\n\n");
    if joined.chars().count() <= max {
        return joined;
    }
    let cut: String = joined.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> reqwest::Url {
        reqwest::Url::parse("https://www.example.com/blog/post").unwrap()
    }

    #[test]
    fn reads_open_graph_tags_first() {
        let html = r#"<html><head><title>Fallback</title>
            <meta property="og:title" content="Shipping the drawer &amp; more">
            <meta name="description" content="Plain description">
            <meta property='og:description' content='The new checkout drawer opens in 260 ms.'>
            <meta property="og:site_name" content="Acme Blog">
            <meta property="og:image" content="/images/drawer.png" />
            </head><body><meta property="og:title" content="Body tag"></body></html>"#;
        let p = parse(&base(), html);
        assert_eq!(p.title.as_deref(), Some("Shipping the drawer & more"));
        assert_eq!(p.description.as_deref(), Some("The new checkout drawer opens in 260 ms."));
        assert_eq!(p.site, "Acme Blog");
        assert_eq!(p.image.as_deref(), Some("https://www.example.com/images/drawer.png"));
    }

    #[test]
    fn falls_back_to_the_title_tag_and_host() {
        let html = "<head><TITLE>  Release   notes  &#8211; v2.4 </TITLE><meta name=description content=Short></head>";
        let p = parse(&base(), html);
        assert_eq!(p.title.as_deref(), Some("Release notes – v2.4"));
        assert_eq!(p.description.as_deref(), Some("Short"));
        assert_eq!(p.site, "example.com");
        assert_eq!(p.image, None);
    }

    #[test]
    fn ignores_images_that_are_not_web_links() {
        let html = r#"<head><meta property="og:image" content="javascript:alert(1)"><meta property="og:title" content="x"></head>"#;
        assert_eq!(parse(&base(), html).image, None);
    }

    #[test]
    fn long_text_is_trimmed() {
        let long = "word ".repeat(200);
        let html = format!("<head><meta property=\"og:description\" content=\"{long}\"></head>");
        let p = parse(&base(), &html);
        let text = p.description.unwrap();
        assert!(text.chars().count() <= DESCRIPTION_MAX);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn parses_x_status_url_and_fx_payload() {
        let u = reqwest::Url::parse("https://x.com/aadichowdhury7/status/2130505215350849861?s=46").unwrap();
        assert_eq!(x_status_parts(&u), Some(("aadichowdhury7".to_string(), "2130505215350849861".to_string())));
        let json = br#"{"tweet":{"text":"\"it's thinking...\" is not a UI.\n\nhere's what an agent dashboard should actually show.","created_timestamp":1764374400,"likes":1240,"retweets":94,"replies":31,"author":{"name":"Howz Nguyen","screen_name":"howznguyen","avatar_url":"https://pbs.twimg.com/a.jpg"},"media":{"videos":[{"thumbnail_url":"https://pbs.twimg.com/media/thumb.jpg","duration":42.4}]}}}"#;
        let preview = parse_fx_tweet("https://x.com/howznguyen/status/2130505215350849861", "howznguyen", json).unwrap();
        assert_eq!(preview.site, "X");
        assert_eq!(preview.kind.as_deref(), Some("x_post"));
        assert_eq!(preview.author.as_deref(), Some("Howz Nguyen"));
        assert_eq!(preview.author_handle.as_deref(), Some("howznguyen"));
        assert_eq!(preview.author_avatar.as_deref(), Some("https://pbs.twimg.com/a.jpg"));
        assert_eq!(preview.media_kind.as_deref(), Some("video"));
        assert_eq!(preview.image.as_deref(), Some("https://pbs.twimg.com/media/thumb.jpg"));
        assert_eq!(preview.description.as_deref(), Some("\"it's thinking...\" is not a UI.\n\nhere's what an agent dashboard should actually show."));
        assert_eq!(preview.meta, None);
    }

    #[test]
    fn text_only_x_post_does_not_promote_avatar_to_banner() {
        let json = br#"{"tweet":{"text":"Short text post","author":{"name":"Aadi","screen_name":"aadi","avatar_url":"https://pbs.twimg.com/a.jpg"}}}"#;
        let preview = parse_fx_tweet("https://x.com/aadi/status/123", "aadi", json).unwrap();
        assert_eq!(preview.image, None);
        assert_eq!(preview.media_kind, None);
        assert_eq!(preview.author_avatar.as_deref(), Some("https://pbs.twimg.com/a.jpg"));
    }

    #[test]
    fn parses_github_targets_and_payloads() {
        let pr_url = reqwest::Url::parse("https://github.com/acme/castle/pull/291").unwrap();
        assert_eq!(
            github_target(&pr_url),
            Some(GitHubTarget::Pull { owner: "acme".into(), repo: "castle".into(), number: 291 })
        );
        let issue_url = reqwest::Url::parse("https://github.com/acme/castle/issues/42").unwrap();
        assert_eq!(
            github_target(&issue_url),
            Some(GitHubTarget::Issue { owner: "acme".into(), repo: "castle".into(), number: 42 })
        );
        let repo_url = reqwest::Url::parse("https://github.com/mjmirza/app-store-compliance").unwrap();
        assert_eq!(
            github_target(&repo_url),
            Some(GitHubTarget::Repo { owner: "mjmirza".into(), repo: "app-store-compliance".into() })
        );
        let explore_url = reqwest::Url::parse("https://github.com/explore/rust").unwrap();
        assert_eq!(github_target(&explore_url), None);

        let pr_json = br###"{"title":"Improve chat embeds","body":"## Summary\nCleaner cards for X and GitHub.","state":"closed","merged":true,"draft":false,"additions":142,"deletions":38,"comments":5,"review_comments":2,"created_at":"2026-11-29T10:00:00Z","user":{"login":"ashwin","avatar_url":"https://avatars.githubusercontent.com/u/1?v=4"}}"###;
        let pr = parse_github_pull("https://github.com/acme/castle/pull/291", "acme", "castle", 291, pr_json).unwrap();
        assert_eq!(pr.kind.as_deref(), Some("github_pr"));
        assert_eq!(pr.title.as_deref(), Some("Improve chat embeds"));
        assert_eq!(pr.author.as_deref(), Some("ashwin"));
        let m = pr.meta.unwrap();
        assert_eq!(m.state.as_deref(), Some("merged"));
        assert_eq!(m.number, Some(291));

        let repo_json = br#"{"full_name":"mjmirza/app-store-compliance","description":"Checklist for App Store review","language":"Swift","stargazers_count":842,"forks_count":54,"owner":{"login":"mjmirza","avatar_url":"https://avatars.githubusercontent.com/u/2?v=4"}}"#;
        let repo = parse_github_repo("https://github.com/mjmirza/app-store-compliance", "mjmirza", "app-store-compliance", repo_json).unwrap();
        assert_eq!(repo.kind.as_deref(), Some("github_repo"));
        assert_eq!(repo.meta.as_ref().and_then(|x| x.stars), Some(842));
        assert_eq!(repo.meta.as_ref().and_then(|x| x.language.as_deref()), Some("Swift"));

        let priv_pr = github_restricted_fallback(
            "https://github.com/acme/castle/pull/291",
            &GitHubTarget::Pull { owner: "acme".into(), repo: "castle".into(), number: 291 },
        );
        assert_eq!(priv_pr.title.as_deref(), Some("GitHub Pull Request #291"));
        assert_eq!(priv_pr.meta.as_ref().and_then(|x| x.restricted), Some(true));
    }

    #[test]
    fn parses_discord_and_google_workspace_urls() {
        let inv_url = reqwest::Url::parse("https://discord.gg/rust-lang").unwrap();
        assert_eq!(discord_target(&inv_url), Some(DiscordTarget::Invite("rust-lang".into())));
        let msg_url = reqwest::Url::parse("https://discord.com/channels/123/456/789").unwrap();
        assert_eq!(discord_target(&msg_url), Some(DiscordTarget::Message));
        let inv_json = br#"{"guild":{"id":"123","name":"Rust Community","icon":"abc","description":"Official Rust chat"},"approximate_member_count":98400,"approximate_presence_count":14200}"#;
        let inv = parse_discord_invite("https://discord.gg/rust-lang", inv_json).unwrap();
        assert_eq!(inv.kind.as_deref(), Some("discord_invite"));
        assert_eq!(inv.author_avatar.as_deref(), Some("https://cdn.discordapp.com/icons/123/abc.png?size=128"));
        assert_eq!(inv.meta.as_ref().and_then(|m| m.members), Some(98400));

        let drive_url = reqwest::Url::parse("https://drive.google.com/file/d/abc123/view").unwrap();
        assert_eq!(google_doc_kind(&drive_url), Some(GoogleDocKind::DriveFile));
        let login_url = reqwest::Url::parse("https://accounts.google.com/v3/signin").unwrap();
        let gated = google_workspace_from_parsed(
            drive_url.as_str(),
            GoogleDocKind::DriveFile,
            &login_url,
            Some(LinkPreview::basic(login_url.to_string(), "accounts.google.com".into(), Some("Sign in - Google Accounts".into()), None, None)),
        );
        assert_eq!(gated.title.as_deref(), Some("Google Drive File"));
        assert_eq!(gated.meta.as_ref().and_then(|m| m.restricted), Some(true));

        let doc_url = reqwest::Url::parse("https://docs.google.com/document/d/xyz/edit").unwrap();
        assert_eq!(google_doc_kind(&doc_url), Some(GoogleDocKind::Doc));
        let public_doc = google_workspace_from_parsed(
            doc_url.as_str(),
            GoogleDocKind::Doc,
            &doc_url,
            Some(LinkPreview::basic(doc_url.to_string(), "docs.google.com".into(), Some("Q4 Launch Plan - Google Docs".into()), None, None)),
        );
        assert_eq!(public_doc.title.as_deref(), Some("Q4 Launch Plan"));
        assert_eq!(public_doc.meta.as_ref().and_then(|m| m.restricted), None);
    }

    #[test]
    fn falls_back_to_streaming_body_og_tags_when_head_is_empty() {
        let html = r#"<html><head></head><body><meta property="og:title" content="Affect UI Components"><meta property="og:image" content="/og.png"></body></html>"#;
        let p = parse(&base(), html);
        assert_eq!(p.title.as_deref(), Some("Affect UI Components"));
        assert_eq!(p.image.as_deref(), Some("https://www.example.com/og.png"));
    }
}

#[cfg(test)]
mod icon_tests {
    use super::icon_host;

    #[test]
    fn only_plain_site_names_are_fetched() {
        assert_eq!(icon_host("GitHub.com").as_deref(), Some("github.com"));
        assert_eq!(icon_host("docs.rs.").as_deref(), Some("docs.rs"));
        for bad in ["localhost", "", "a..b", "-x.com", "x.com/evil", "user@x.com", "x.com:8080", "10.0.0.1:80", "a b.com"] {
            assert_eq!(icon_host(bad), None, "{bad}");
        }
    }
}
