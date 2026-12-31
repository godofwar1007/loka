#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub id: Uuid,
    pub name: String,
    pub definition: Value,
    pub scope: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
}

pub fn keyless_definition(definition: &Value) -> bool {
    let refs_only = ["env", "headers"].iter().all(|key| match definition.get(*key) {
        None | Some(Value::Null) => true,
        Some(Value::Object(map)) => map.values().all(|v| {
            v.as_str().is_some_and(|text| {
                let text = text.trim();
                text.starts_with("${secret:") && text.ends_with('}') && text.matches("${").count() == 1
            })
        }),
        Some(_) => false,
    });
    let args_clean = definition
        .get("args")
        .and_then(Value::as_array)
        .is_none_or(|args| args.iter().filter_map(Value::as_str).all(|arg| !looks_secret(arg) && (!arg.contains("://") || mask_url(arg) == arg)));
    let url_clean = definition.get("url").and_then(Value::as_str).is_none_or(|url| mask_url(url) == url);
    refs_only && args_clean && url_clean
}

const SENSITIVE_QUERY_PARAMS: &[&str] = &[
    "token",
    "access_token",
    "id_token",
    "refresh_token",
    "api_key",
    "apikey",
    "key",
    "secret",
    "client_secret",
    "sig",
    "signature",
    "auth",
    "authorization",
    "password",
    "passwd",
    "pwd",
    "jwt",
    "session",
    "session_id",
    "sessionid",
    "cookie",
    "pat",
    "bearer",
    "credential",
    "credentials",
    "private_key",
    "x-amz-signature",
    "x-amz-credential",
    "x-amz-security-token",
    "x-goog-signature",
    "x-goog-credential",
];

const SENSITIVE_PARAM_SEGMENTS: &[&str] = &[
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "pass",
    "apikey",
    "jwt",
    "bearer",
    "credential",
    "credentials",
    "signature",
    "sig",
    "auth",
    "authorization",
    "cookie",
    "session",
    "pat",
    "private",
];

const NON_SECRET_KEY_WORDS: &[&str] = &["monkey", "donkey", "turkey", "hockey", "hotkey", "jockey", "whiskey"];

const NON_CREDENTIAL_KEY_NAMES: &[&str] = &[
    "primary_key",
    "foreign_key",
    "sort_key",
    "partition_key",
    "group_key",
    "join_key",
    "shard_key",
];

const NON_SECRET_PLACEHOLDERS: &[&str] = &[
    "null",
    "none",
    "nil",
    "true",
    "false",
    "yes",
    "no",
    "optional",
    "required",
    "default",
    "value",
    "string",
    "text",
    "empty",
    "enabled",
    "disabled",
    "auto",
    "manual",
    "missing",
    "valid",
    "invalid",
    "unknown",
    "redacted",
    "masked",
    "hidden",
    "omitted",
    "vault",
    "env",
    "oauth",
    "bearer",
    "basic",
    "token",
    "key",
    "secret",
    "password",
    "n/a",
    "tbd",
    "todo",
    "set",
    "unset",
    "header",
    "headers",
];

fn is_secret_ref(text: &str) -> bool {
    text.strip_prefix("${secret:").and_then(|s| s.strip_suffix('}')).is_some_and(crate::environment::valid_name)
}

pub(crate) fn strip_secret_refs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find("${secret:") {
        let start = cursor + rel;
        out.push_str(&text[cursor..start]);
        if let Some(end_rel) = text[start..].find('}') {
            let end = start + end_rel + 1;
            let inner = &text[start + 9..end - 1];
            if crate::environment::valid_name(inner) {
                cursor = end;
                continue;
            }
        }
        out.push_str("${secret:");
        cursor = start + 9;
    }
    out.push_str(&text[cursor..]);
    out
}

fn split_identifier_words(raw: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = raw.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }
        let prev_lower = i > 0 && chars[i - 1].is_ascii_lowercase();
        let next_lower = i + 1 < chars.len() && chars[i + 1].is_ascii_lowercase();
        let prev_upper = i > 0 && chars[i - 1].is_ascii_uppercase();
        if ch.is_ascii_uppercase() && !current.is_empty() && (prev_lower || (prev_upper && next_lower)) {
            words.push(std::mem::take(&mut current));
        }
        current.push(ch.to_ascii_lowercase());
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

pub(crate) fn is_sensitive_query_param(name: &str) -> bool {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    if SENSITIVE_QUERY_PARAMS.contains(&lower.as_str()) {
        return true;
    }
    let words = split_identifier_words(trimmed);
    if words.iter().any(|w| SENSITIVE_PARAM_SEGMENTS.contains(&w.as_str())) {
        return true;
    }
    lower.contains("apikey")
        || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("credential")
        || lower.contains("signature")
        || (lower.ends_with("key") && !NON_SECRET_KEY_WORDS.contains(&lower.as_str()))
}

fn is_harmless_query_value(value: &str) -> bool {
    if value.is_empty() || value == "***" || is_secret_ref(value) {
        return true;
    }
    if crate::setup_scan::has_secret_prefix(value) || crate::setup_scan::is_opaque_secret_token(value) {
        return false;
    }
    if crate::setup_scan::is_rfc4122_uuid(value) {
        return true;
    }
    if matches!(value.len(), 32 | 40) && value.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
        return true;
    }
    if value.len() <= 24 && value.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-')) && value.bytes().any(|b| b.is_ascii_digit()) {
        return true;
    }
    if let Some(rest) = value.strip_prefix('v') {
        if !rest.is_empty() && rest.len() <= 16 && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.') && rest.bytes().any(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    if (8..=13).contains(&value.len())
        && matches!(value.as_bytes()[0], b'C' | b'D' | b'G' | b'U' | b'T' | b'W' | b'B')
        && value.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return true;
    }
    value.len() <= 32
        && value.bytes().all(|b| b.is_ascii_alphabetic() || matches!(b, b'-' | b'_' | b'.'))
        && value.bytes().any(|b| b.is_ascii_alphabetic())
}
fn unquote(raw: &str) -> (&str, bool) {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') || (first == b'`' && last == b'`') {
            return (&raw[1..raw.len() - 1], true);
        }
    }
    (raw, false)
}

fn is_non_secret_placeholder(val: &str) -> bool {
    let v = val.trim();
    if v.is_empty() || v == "***" || is_secret_ref(v) {
        return true;
    }
    if (v.starts_with('<') && v.ends_with('>')) || v.starts_with('$') {
        return true;
    }
    if v.chars().all(|c| matches!(c, '*' | '.' | '-' | '_')) {
        return true;
    }
    let lower = v.to_ascii_lowercase();
    NON_SECRET_PLACEHOLDERS.contains(&lower.as_str())
}

fn is_credential_lhs(lhs: &str, sep: char, quoted: bool) -> bool {
    let clean = lhs.trim_start_matches('-');
    if clean.is_empty() || clean.len() > 64 {
        return false;
    }
    if !clean.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return false;
    }
    let lower = clean.to_ascii_lowercase();
    if sep == ':' && !quoted && matches!(lower.as_str(), "secrets" | "keys" | "tokens" | "passwords" | "credentials" | "headers") {
        return false;
    }
    let has_lowercase = clean.bytes().any(|b| b.is_ascii_lowercase());
    if sep == ':' && !quoted && has_lowercase && NON_CREDENTIAL_KEY_NAMES.contains(&lower.as_str()) {
        return false;
    }
    let words = split_identifier_words(clean);
    if words.iter().any(|w| {
        matches!(
            w.as_str(),
            "token" | "secret" | "password" | "passwd" | "pwd" | "pass" | "apikey" | "authorization" | "bearer" | "credential" | "credentials" | "cookie" | "pat" | "auth"
        )
    }) {
        return true;
    }
    if words.last().map(String::as_str) == Some("key") {
        return true;
    }
    lower.ends_with("apikey")
        || lower.ends_with("token")
        || lower.ends_with("secret")
        || lower.ends_with("password")
        || lower.ends_with("passwd")
        || lower.ends_with("credential")
        || (lower.ends_with("key") && !NON_SECRET_KEY_WORDS.contains(&lower.as_str()))
}

fn is_title_case_word(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) if first.is_ascii_uppercase() => chars.all(|c| c.is_ascii_lowercase()),
        _ => false,
    }
}

fn looks_like_auth_header(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("authorization:") {
        let pos = search_from + rel;
        let preceded_ok = pos == 0 || !lower.as_bytes()[pos - 1].is_ascii_alphanumeric();
        search_from = pos + "authorization:".len();
        if !preceded_ok {
            continue;
        }
        let rest = text[search_from..].trim_start();
        let end = rest.find(['\'', '"', '`', '\n', '\r']).unwrap_or(rest.len());
        let val = rest[..end].trim().trim_end_matches([',', ';']);
        let parts: Vec<&str> = val.split_whitespace().collect();
        match parts.as_slice() {
            [scheme, tok] if matches!(scheme.to_ascii_lowercase().as_str(), "bearer" | "basic" | "token") => {
                let (tok, _) = unquote(tok);
                if !is_non_secret_placeholder(tok) && !tok.ends_with('.') {
                    return true;
                }
            }
            [tok] => {
                let (tok, _) = unquote(tok);
                if !is_non_secret_placeholder(tok) && !tok.ends_with('.') {
                    return true;
                }
            }
            _ => {}
        }
    }
    let parts: Vec<&str> = text.split_whitespace().collect();
    if let [scheme, tok] = parts.as_slice() {
        if matches!(scheme.to_ascii_lowercase().as_str(), "bearer" | "basic") {
            let (tok, _) = unquote(tok.trim_end_matches([',', ';']));
            if !is_non_secret_placeholder(tok)
                && !tok.ends_with('.')
                && (crate::setup_scan::has_secret_prefix(tok)
                    || tok.len() >= 16
                    || tok.chars().any(|c| c.is_ascii_digit() || matches!(c, '_' | '-' | '.')))
            {
                return true;
            }
        }
    }
    false
}

fn find_assignment_sep(text: &str) -> Option<(usize, char)> {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'=' {
            return Some((i, '='));
        }
        if b == b':' {
            if bytes.get(i + 1..i + 3) == Some(b"//") {
                return None;
            }
            return Some((i, ':'));
        }
    }
    None
}

fn looks_like_assignment(segment: &str) -> bool {
    let mut s = segment.trim();
    if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
        s = rest.trim_start();
    }
    if let Some(rest) = s.strip_prefix("export ") {
        s = rest.trim_start();
    }
    let Some((at, sep)) = find_assignment_sep(s) else {
        return false;
    };
    let raw_lhs = s[..at].trim();
    let (lhs, lhs_quoted) = unquote(raw_lhs);
    if !is_credential_lhs(lhs, sep, lhs_quoted) {
        return false;
    }
    let raw_rhs = s[at + 1..].trim().trim_end_matches([',', ';']).trim();
    if raw_rhs.is_empty() {
        return false;
    }
    let (rhs, rhs_quoted) = unquote(raw_rhs);
    let rhs = rhs.trim();
    if is_non_secret_placeholder(rhs) {
        return false;
    }
    if rhs.contains("://") {
        return crate::setup_scan::extract_url_token(rhs).is_some_and(url_has_secret);
    }
    let parts: Vec<&str> = rhs.split_whitespace().collect();
    if let [scheme, tok] = parts.as_slice() {
        if matches!(scheme.to_ascii_lowercase().as_str(), "bearer" | "basic" | "token") {
            let (tok, _) = unquote(tok);
            return !is_non_secret_placeholder(tok) && !tok.ends_with('.');
        }
    }
    if parts.len() > 1 {
        return lhs_quoted && rhs_quoted && parts.len() <= 4 && !rhs.ends_with('.');
    }
    if !rhs_quoted && rhs.ends_with('.') {
        return false;
    }
    if sep == ':' && !lhs_quoted && !rhs_quoted && is_title_case_word(lhs) {
        return crate::setup_scan::has_secret_prefix(rhs)
            || rhs.chars().any(|c| c.is_ascii_digit() || matches!(c, '_' | '-' | '+' | '/' | '='));
    }
    true
}

fn quoted_segments(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let q = bytes[i];
        if q == b'\'' || q == b'"' {
            let start = i + 1;
            if let Some(rel) = bytes[start..].iter().position(|&b| b == q) {
                let end = start + rel;
                if end > start {
                    out.push(&text[start..end]);
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

pub(crate) fn looks_secret(text: &str) -> bool {
    let cleaned = strip_secret_refs(text);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "***" {
        return false;
    }
    if trimmed.contains("-----BEGIN ") && trimmed.contains("PRIVATE KEY") {
        return true;
    }
    if looks_like_auth_header(trimmed) || looks_like_assignment(trimmed) {
        return true;
    }
    for quoted in quoted_segments(trimmed) {
        if looks_like_assignment(quoted) {
            return true;
        }
    }
    for word in trimmed.split_whitespace() {
        if word.contains('=') && !word.contains("://") && looks_like_assignment(word) {
            return true;
        }
    }
    if !trimmed.contains(char::is_whitespace) {
        if let Some(url) = crate::setup_scan::extract_url_token(trimmed) {
            return url_has_secret(url);
        }
        let value = trimmed.rsplit('=').next().unwrap_or(trimmed);
        let (value, _) = unquote(value);
        return crate::setup_scan::has_secret_prefix(value) || crate::setup_scan::is_opaque_secret_token(value);
    }
    false
}

pub(crate) fn mask_text(text: &str) -> String {
    match text.find(['=', ':']) {
        Some(at) => format!("{}***", &text[..=at]),
        None => "***".into(),
    }
}

fn mask_url_with(url: &str, mask_all_query: bool) -> String {
    let (without_frag, fragment) = match url.split_once('#') {
        Some((base, frag)) => (base, Some(frag)),
        None => (url, None),
    };
    let (base, query) = match without_frag.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (without_frag, None),
    };
    let base = match base.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            match authority.rsplit_once('@') {
                Some((_, host)) => format!("{scheme}://***@{host}{path}"),
                None => base.to_string(),
            }
        }
        None => base.to_string(),
    };
    let mut out = match query {
        Some(query) => {
            let masked = query
                .split('&')
                .map(|pair| match pair.split_once('=') {
                    Some((name, value)) => {
                        if value.is_empty() || value == "***" || is_secret_ref(value) {
                            pair.to_string()
                        } else if mask_all_query || is_sensitive_query_param(name) || !is_harmless_query_value(value) {
                            format!("{name}=***")
                        } else {
                            pair.to_string()
                        }
                    }
                    None => pair.to_string(),
                })
                .collect::<Vec<_>>()
                .join("&");
            format!("{base}?{masked}")
        }
        None => base,
    };
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

pub(crate) fn mask_url(url: &str) -> String {
    mask_url_with(url, true)
}

pub(crate) fn mask_prose_url(url: &str) -> String {
    mask_url_with(url, false)
}

pub(crate) fn url_has_secret(url: &str) -> bool {
    mask_prose_url(url) != url
}

impl McpServerEntry {
    pub fn masked(mut self) -> Self {
        for key in ["env", "headers"] {
            if let Some(map) = self.definition.get_mut(key).and_then(Value::as_object_mut) {
                for v in map.values_mut() {
                    *v = Value::String("***".into());
                }
            }
        }
        if let Some(args) = self.definition.get_mut("args").and_then(Value::as_array_mut) {
            for arg in args.iter_mut() {
                if let Some(text) = arg.as_str() {
                    if text.contains("://") {
                        let hidden = mask_url(text);
                        if hidden != text {
                            *arg = Value::String(hidden);
                            continue;
                        }
                    }
                    if looks_secret(text) {
                        *arg = Value::String(mask_text(text));
                    }
                }
            }
        }
        if let Some(url) = self.definition.get_mut("url") {
            if let Some(text) = url.as_str() {
                *url = Value::String(mask_url(text));
            }
        }
        self
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct SkillEntry {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub body: String,
    pub source_url: Option<String>,
    pub scope: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KitKind {
    McpServer,
    Skill,
}

pub fn raw_skill_url(url: &str) -> String {
    let url = url.trim();
    if let Some(rest) = url.strip_prefix("https://github.com/") {
        if let Some((repo, path)) = rest.split_once("/blob/") {
            let full = format!("https://raw.githubusercontent.com/{repo}/{path}");
            return if full.ends_with(".md") { full } else { format!("{}/SKILL.md", full.trim_end_matches('/')) };
        }
        if let Some((repo, path)) = rest.split_once("/tree/") {
            return format!("https://raw.githubusercontent.com/{repo}/{}/SKILL.md", path.trim_end_matches('/'));
        }
    }
    url.to_string()
}

pub async fn fetch_skill(url: &str) -> Result<(Option<String>, Option<String>, String)> {
    let raw = raw_skill_url(url);
    let text = crate::feeds::get_public_text(&raw, 200_000).await?;
    Ok(parse_skill_markdown(&text))
}

pub(super) const OWN_NOTES: &str = "s.name LIKE '%-notes' AND s.scope = 'agent' AND s.created_by IS NOT DISTINCT FROM $2
     AND EXISTS (SELECT 1 FROM agent_skills a WHERE a.skill_id = s.id AND a.agent_id = $1)
     AND NOT EXISTS (SELECT 1 FROM agent_skills a WHERE a.skill_id = s.id AND a.agent_id <> $1)";

pub const NOTES_MAX_BYTES: usize = 8 * 1024;

pub fn check_notes(name: &str, markdown: &str) -> Result<String> {
    if markdown.len() > NOTES_MAX_BYTES {
        anyhow::bail!("notes are {} bytes; keep them under {NOTES_MAX_BYTES}", markdown.len());
    }
    let (front_name, description, body) = parse_skill_markdown(markdown);
    if front_name.as_deref() != Some(name) {
        anyhow::bail!("start with frontmatter whose name is {name}: ---\\nname: {name}\\ndescription: ...\\n---");
    }
    let description = description.ok_or_else(|| anyhow::anyhow!("add a description to the frontmatter"))?;
    if body.is_empty() {
        anyhow::bail!("add your notes below the frontmatter");
    }
    Ok(description)
}

pub const BUILTIN_SKILLS: &[(&str, &str)] = &[
    ("suggest-quests", include_str!("../../../skills/suggest-quests/SKILL.md")),
    ("repo-team", include_str!("../../../skills/repo-team/SKILL.md")),
    ("goal-kit", include_str!("../../../skills/goal-kit/SKILL.md")),
    ("eval-hillclimb", include_str!("../../../skills/eval-hillclimb/SKILL.md")),
    ("formal-verify", include_str!("../../../skills/formal-verify/SKILL.md")),
];

pub fn builtin_skill(name: &str) -> Option<&'static str> {
    BUILTIN_SKILLS.iter().find(|(n, _)| *n == name.trim()).map(|(_, body)| *body)
}

pub fn parse_skill_markdown(markdown: &str) -> (Option<String>, Option<String>, String) {
    let trimmed = markdown.trim_start();
    let Some(rest) = trimmed.strip_prefix("---") else {
        return (None, None, markdown.to_string());
    };
    let Some(end) = rest.find("\n---") else {
        return (None, None, markdown.to_string());
    };
    let front = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['-', '\n', '\r']);
    let field = |key: &str| {
        front.lines().find_map(|l| {
            l.trim()
                .strip_prefix(key)
                .and_then(|v| v.trim_start().strip_prefix(':'))
                .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
                .filter(|v| !v.is_empty())
        })
    };
    (
        field("name"),
        field("description"),
        if body.trim().is_empty() { String::new() } else { markdown.to_string() },
    )
}

impl WorldStore {
    pub async fn kit_creator(&self, kind: KitKind, id: Uuid) -> Result<Option<(String, Option<Uuid>)>> {
        let sql = match kind {
            KitKind::McpServer => "SELECT scope, created_by FROM world_mcp_servers WHERE id = $1",
            KitKind::Skill => "SELECT scope, created_by FROM world_skills WHERE id = $1",
        };
        Ok(sqlx::query_as::<_, (String, Option<Uuid>)>(sql).bind(id).fetch_optional(&self.pool).await?)
    }

    pub async fn upsert_mcp_server(
        &self,
        name: &str,
        definition: &Value,
        scope: &str,
        created_by: Option<Uuid>,
        org: Option<Uuid>,
    ) -> Result<McpServerEntry> {
        crate::environment::validate_mcp_transport(definition)?;
        let org = org.unwrap_or(crate::orgs::DEFAULT_ORG);
        sqlx::query_as::<_, McpServerEntry>(
            "INSERT INTO world_mcp_servers (name, definition, scope, created_by, org_id) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (org_id, name) DO UPDATE SET definition = EXCLUDED.definition, scope = EXCLUDED.scope, enabled = TRUE
             WHERE world_mcp_servers.created_by IS NOT DISTINCT FROM EXCLUDED.created_by
             RETURNING id, name, definition, scope, enabled, created_at",
        )
        .bind(name)
        .bind(definition)
        .bind(scope)
        .bind(created_by)
        .bind(org)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("MCP server name belongs to another owner"))
    }

    pub async fn mcp_server_usable_by(&self, server_id: Uuid, owner: Option<Uuid>, org: Option<Uuid>) -> Result<bool> {
        let row: Option<(String, Option<Uuid>, Value)> =
            sqlx::query_as("SELECT scope, created_by, definition FROM world_mcp_servers WHERE id = $1 AND org_id = $2")
                .bind(server_id)
                .bind(org)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.is_some_and(|(scope, created_by, definition)| {
            scope == "global" || (owner.is_some() && created_by == owner) || keyless_definition(&definition)
        }))
    }

    pub async fn list_mcp_servers(&self, org: Option<Uuid>) -> Result<Vec<McpServerEntry>> {
        Ok(sqlx::query_as::<_, McpServerEntry>(
            "SELECT m.id, m.name, m.definition, m.scope, m.enabled, m.created_at,
                    (SELECT MIN(o.name) FROM world_mcp_servers o
                      WHERE o.org_id = m.org_id AND o.id <> m.id AND o.name < m.name
                        AND o.created_by IS NOT DISTINCT FROM m.created_by
                        AND (o.definition - 'shared') = (m.definition - 'shared')) AS duplicate_of
             FROM world_mcp_servers m WHERE m.org_id = $1 ORDER BY m.name",
        )
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn without_mcp_secrets(
        &self,
        agent_id: Uuid,
        environment: std::collections::BTreeMap<String, String>,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        if environment.is_empty() {
            return Ok(environment);
        }
        let servers = self.mcp_servers_for(agent_id).await?;
        Ok(crate::environment::without_secret_references(environment, servers.iter().map(|entry| &entry.definition)))
    }

    pub async fn mcp_servers_for(&self, agent_id: Uuid) -> Result<Vec<McpServerEntry>> {
        Ok(sqlx::query_as::<_, McpServerEntry>(
            "SELECT id, name, definition, scope, enabled, created_at FROM (
               SELECT DISTINCT ON (m.definition - 'shared') m.id, m.name, m.definition, m.scope, m.enabled, m.created_at
               FROM world_mcp_servers m
               WHERE m.enabled AND m.org_id = (SELECT p.org_id FROM agent_profiles p WHERE p.id = $1) AND (m.scope = 'global'
                 OR EXISTS (SELECT 1 FROM agent_mcp_servers a WHERE a.server_id = m.id AND a.agent_id = $1))
               ORDER BY m.definition - 'shared', m.name
             ) kit ORDER BY name",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn delete_mcp_server(&self, id: Uuid, org: Option<Uuid>) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM world_mcp_servers WHERE id = $1 AND org_id = $2")
            .bind(id)
            .bind(org)
            .execute(&self.pool)
            .await?
            .rows_affected())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_skill(
        &self,
        name: &str,
        description: &str,
        body: &str,
        source_url: Option<&str>,
        scope: &str,
        created_by: Option<Uuid>,
        org: Option<Uuid>,
    ) -> Result<SkillEntry> {
        sqlx::query_as::<_, SkillEntry>(
            "INSERT INTO world_skills (name, description, body, source_url, scope, created_by, org_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (org_id, name) DO UPDATE SET description = EXCLUDED.description, body = EXCLUDED.body,
               source_url = EXCLUDED.source_url, scope = EXCLUDED.scope, enabled = TRUE, updated_at = NOW()
             WHERE world_skills.created_by IS NOT DISTINCT FROM EXCLUDED.created_by
             RETURNING id, name, description, body, source_url, scope, enabled, created_at",
        )
        .bind(name)
        .bind(description)
        .bind(body)
        .bind(source_url)
        .bind(scope)
        .bind(created_by)
        .bind(org)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("skill name belongs to another owner"))
    }

    pub async fn visible_skills(&self, user: Option<Uuid>, admin: bool, org: Option<Uuid>) -> Result<Vec<SkillEntry>> {
        Ok(sqlx::query_as::<_, SkillEntry>(
            "SELECT id, name, description, body, source_url, scope, enabled, created_at FROM world_skills s
             WHERE s.org_id = $3 AND ($2 OR s.scope = 'global' OR s.created_by = $1
               OR EXISTS (SELECT 1 FROM agent_skills a JOIN agent_profiles p ON p.id = a.agent_id
                          WHERE a.skill_id = s.id AND p.org_id = $3
                            AND (p.owner_user_id = $1 OR (p.visibility = 'public' AND s.name NOT LIKE '%-notes'))))
             ORDER BY name",
        )
        .bind(user)
        .bind(admin)
        .bind(org)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn skills_for(&self, agent_id: Uuid) -> Result<Vec<SkillEntry>> {
        Ok(sqlx::query_as::<_, SkillEntry>(
            "SELECT id, name, description, body, source_url, scope, enabled, created_at FROM world_skills s
             WHERE s.enabled AND ((s.scope = 'global' AND s.org_id = (SELECT p.org_id FROM agent_profiles p WHERE p.id = $1))
               OR EXISTS (SELECT 1 FROM agent_skills a WHERE a.skill_id = s.id AND a.agent_id = $1))
             ORDER BY name",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn own_notes_skill(&self, agent_id: Uuid, owner: Option<Uuid>) -> Result<Option<SkillEntry>> {
        let found = sqlx::query_as::<_, SkillEntry>(&format!(
            "SELECT id, name, description, body, source_url, scope, enabled, created_at FROM world_skills s
             WHERE {OWN_NOTES} ORDER BY s.created_at LIMIT 2"
        ))
        .bind(agent_id)
        .bind(owner)
        .fetch_all(&self.pool)
        .await?;
        if found.len() > 1 {
            anyhow::bail!(
                "you have more than one notes skill ({}, {}); ask a person to remove one",
                found[0].name,
                found[1].name
            );
        }
        Ok(found.into_iter().next())
    }

    pub async fn save_own_notes(
        &self,
        agent_id: Uuid,
        owner: Option<Uuid>,
        existing: Option<Uuid>,
        name: &str,
        description: &str,
        body: &str,
    ) -> Result<SkillEntry> {
        let columns = "id, name, description, body, source_url, scope, enabled, created_at";
        if let Some(id) = existing {
            return sqlx::query_as::<_, SkillEntry>(&format!(
                "UPDATE world_skills s SET description = $4, body = $5, enabled = TRUE, updated_at = NOW()
                 WHERE s.id = $3 AND {OWN_NOTES} RETURNING {columns}"
            ))
            .bind(agent_id)
            .bind(owner)
            .bind(id)
            .bind(description)
            .bind(body)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| anyhow::anyhow!("your notes skill changed hands; try again"));
        }
        let mut tx = self.pool.begin().await?;
        let skill = sqlx::query_as::<_, SkillEntry>(&format!(
            "INSERT INTO world_skills (name, description, body, scope, created_by, org_id)
             VALUES ($1, $2, $3, 'agent', $4, (SELECT org_id FROM agent_profiles WHERE id = $5))
             ON CONFLICT (org_id, name) DO NOTHING RETURNING {columns}"
        ))
        .bind(name)
        .bind(description)
        .bind(body)
        .bind(owner)
        .bind(agent_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("a skill named {name} already exists and is not yours to edit"))?;
        sqlx::query("INSERT INTO agent_skills (agent_id, skill_id) VALUES ($1, $2)")
            .bind(agent_id)
            .bind(skill.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(skill)
    }

    pub async fn delete_skill(&self, id: Uuid, org: Option<Uuid>) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM world_skills WHERE id = $1 AND org_id = $2")
            .bind(id)
            .bind(org)
            .execute(&self.pool)
            .await?
            .rows_affected())
    }

    pub async fn attach_mcp_server(&self, agent_id: Uuid, server_id: Uuid, attach: bool) -> Result<()> {
        let sql = if attach {
            "INSERT INTO agent_mcp_servers (agent_id, server_id)
             SELECT a.id, m.id FROM agent_profiles a JOIN world_mcp_servers m ON m.id = $2 AND m.org_id = a.org_id
             WHERE a.id = $1 ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM agent_mcp_servers WHERE agent_id = $1 AND server_id = $2"
        };
        sqlx::query(sql).bind(agent_id).bind(server_id).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn attach_skill(&self, agent_id: Uuid, skill_id: Uuid, attach: bool) -> Result<()> {
        let sql = if attach {
            "INSERT INTO agent_skills (agent_id, skill_id)
             SELECT a.id, s.id FROM agent_profiles a JOIN world_skills s ON s.id = $2 AND s.org_id = a.org_id
             WHERE a.id = $1 ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM agent_skills WHERE agent_id = $1 AND skill_id = $2"
        };
        sqlx::query(sql).bind(agent_id).bind(skill_id).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn notes_updated_since(&self, agent_id: Uuid, owner: Option<Uuid>, since: DateTime<Utc>) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(&format!(
            "SELECT EXISTS(SELECT 1 FROM world_skills s WHERE {OWN_NOTES} AND s.updated_at >= $3)"
        ))
        .bind(agent_id)
        .bind(owner)
        .bind(since)
        .fetch_one(&self.pool)
        .await?)
    }

}
