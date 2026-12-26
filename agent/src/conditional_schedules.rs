use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use loka_shared::conditional_schedules::{
    check_http_url, is_metadata_ip, redact_text, CheckOutcome, HttpSpec, ToolSpec,
};
use loka_shared::feeds::public_ip;
use loka_shared::script_schedules::output_hash;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

pub const MAX_CHECK_OUTPUT_BYTES: usize = 32_768;
const MAX_REDIRECTS: usize = 5;

struct CloudPublicResolver;

impl reqwest::dns::Resolve for CloudPublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|addr| public_ip(addr.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host} resolves only to private or blocked addresses").into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

struct DeviceSafeResolver;

impl reqwest::dns::Resolve for DeviceSafeResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|addr| !is_metadata_ip(addr.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host} resolves only to blocked metadata addresses").into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn build_http_client(timeout_secs: u64, is_cloud: bool) -> Result<reqwest::Client> {
    let connect_secs = timeout_secs.clamp(2, 10);
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(connect_secs))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Loka-schedule/", env!("CARGO_PKG_VERSION")));
    if is_cloud {
        builder = builder.dns_resolver(Arc::new(CloudPublicResolver));
    } else {
        builder = builder.dns_resolver(Arc::new(DeviceSafeResolver));
    }
    Ok(builder.build()?)
}

fn sensitive_header(name: &str, secret_header_names: &HashSet<String>) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "authorization" | "cookie" | "proxy-authorization" | "x-api-key")
        || secret_header_names.contains(&lower)
}

fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

pub async fn run_http(
    spec: &HttpSpec,
    resolved_headers: &BTreeMap<String, String>,
    redact_secrets: &[String],
    is_cloud: bool,
) -> CheckOutcome {
    match run_http_inner(spec, resolved_headers, redact_secrets, is_cloud).await {
        Ok(outcome) => outcome,
        Err(err) => {
            let msg = redact_text(&loka_shared::cli_errors::chain(&err), redact_secrets);
            let mut out = CheckOutcome::failed(msg);
            if err.to_string().to_ascii_lowercase().contains("timed out") {
                out.timed_out = true;
            }
            out
        }
    }
}

async fn run_http_inner(
    spec: &HttpSpec,
    resolved_headers: &BTreeMap<String, String>,
    redact_secrets: &[String],
    is_cloud: bool,
) -> Result<CheckOutcome> {
    let mut current_url = check_http_url(&spec.url, !is_cloud)?;
    let origin_url = current_url.clone();
    let secret_header_names: HashSet<String> = spec
        .headers
        .iter()
        .filter(|(_, val)| val.contains("${secret:"))
        .map(|(k, _)| k.to_ascii_lowercase())
        .collect();
    let client = build_http_client(spec.timeout_secs, is_cloud)?;
    let mut method = reqwest::Method::from_bytes(spec.method.as_bytes())
        .map_err(|_| anyhow!("invalid http method {}", spec.method))?;
    let mut send_body = spec.body.clone();

    for hop in 0..=MAX_REDIRECTS {
        let cross_origin = !same_origin(&origin_url, &current_url);
        let mut req = client.request(method.clone(), current_url.clone());
        for (name, value) in resolved_headers {
            if cross_origin && sensitive_header(name, &secret_header_names) {
                continue;
            }
            req = req.header(name, value);
        }
        if let Some(body) = &send_body {
            if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
                req = req.body(body.clone());
            }
        }
        let response = req.send().await?;
        let status = response.status();
        if status.is_redirection() {
            if hop == MAX_REDIRECTS {
                bail!("too many redirects (max {MAX_REDIRECTS})");
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| anyhow!("redirect without Location header"))?;
            let next_url = current_url
                .join(location)
                .map_err(|e| anyhow!("invalid redirect target: {e}"))?;
            current_url = check_http_url(next_url.as_str(), !is_cloud)?;
            if matches!(status.as_u16(), 301..=303) {
                method = reqwest::Method::GET;
                send_body = None;
            }
            continue;
        }
        let code = status.as_u16();
        let (raw_text, truncated) = read_response_capped(response, MAX_CHECK_OUTPUT_BYTES).await?;
        let redacted = redact_text(&raw_text, redact_secrets);
        return Ok(CheckOutcome::ok(redacted, Some(code), None, truncated));
    }
    bail!("too many redirects")
}

async fn read_response_capped(mut response: reqwest::Response, cap: usize) -> Result<(String, bool)> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() < cap {
            let take = (cap - bytes.len()).min(chunk.len());
            bytes.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                truncated = true;
                break;
            }
        } else {
            truncated = true;
            break;
        }
    }
    Ok((String::from_utf8_lossy(&bytes).into_owned(), truncated))
}

pub fn collect_definition_secrets(definition: &Value, extra: &[String]) -> Vec<String> {
    let mut secrets = extra.to_vec();
    for field in ["env", "headers"] {
        if let Some(map) = definition.get(field).and_then(Value::as_object) {
            for (name, val) in map {
                if let Some(s) = val.as_str() {
                    let hides = |text: &str| {
                        loka_shared::redaction::secret_name(name)
                            || !loka_shared::redaction::is_identifier(text)
                    };
                    if s.len() >= 4 && hides(s) {
                        secrets.push(s.to_string());
                    }
                    for part in s.split_whitespace() {
                        if part.len() >= 8 && part.len() < s.len() && hides(part) {
                            secrets.push(part.to_string());
                        }
                    }
                }
            }
        }
    }
    secrets
}

pub fn outcome_from_jsonrpc(response: &Value, redact_secrets: &[String]) -> CheckOutcome {
    if let Some(err) = response.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| err.to_string());
        return CheckOutcome::failed(redact_text(&msg, redact_secrets));
    }
    let Some(result) = response.get("result") else {
        return CheckOutcome::failed("MCP tool returned an empty response");
    };
    let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
    let mut parts = Vec::new();
    if let Some(items) = result.get("content").and_then(Value::as_array) {
        for item in items {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                parts.push(text.to_string());
            } else if let Some(data) = item.get("resource").and_then(|r| r.get("text")).and_then(Value::as_str) {
                parts.push(data.to_string());
            } else if item.get("type").and_then(Value::as_str) != Some("image") {
                parts.push(item.to_string());
            }
        }
    }
    let raw = if !parts.is_empty() {
        parts.join("\n")
    } else if let Some(structured) = result.get("structuredContent") {
        structured.to_string()
    } else {
        result.to_string()
    };
    let redacted = redact_text(&raw, redact_secrets);
    let (bounded, truncated) = cap_string(&redacted, MAX_CHECK_OUTPUT_BYTES);
    if is_error {
        let mut out = CheckOutcome::failed(if bounded.trim().is_empty() {
            "MCP tool reported an error".to_string()
        } else {
            bounded.clone()
        });
        out.output = bounded;
        out.output_hash = output_hash(&out.output);
        out.truncated = truncated;
        return out;
    }
    CheckOutcome::ok(bounded, None, None, truncated)
}

fn cap_string(text: &str, cap: usize) -> (String, bool) {
    if text.len() <= cap {
        return (text.to_string(), false);
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

pub async fn run_mcp_tool(
    server_name: &str,
    definition: &Value,
    spec: &ToolSpec,
    redact_secrets: &[String],
    is_cloud: bool,
    sign_in_dir: Option<&Path>,
) -> CheckOutcome {
    let secrets = collect_definition_secrets(definition, redact_secrets);
    let mut def = definition.clone();
    if let Some(dir) = sign_in_dir {
        let mut map = serde_json::Map::new();
        map.insert(server_name.to_string(), def);
        crate::mcp_hub::pin_sign_in_dirs(&mut map, dir);
        def = map.remove(server_name).unwrap_or(Value::Null);
    }
    let timeout = Duration::from_secs(spec.timeout_secs);
    let future = async {
        if def.get("url").and_then(Value::as_str).is_some() {
            run_http_mcp(&def, spec, &secrets, is_cloud).await
        } else if def.get("command").and_then(Value::as_str).is_some() {
            run_stdio_mcp(&def, spec, &secrets).await
        } else {
            Err(anyhow!("MCP server {server_name} has neither url nor command"))
        }
    };
    match tokio::time::timeout(timeout, future).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(err)) => CheckOutcome::failed(redact_text(&loka_shared::cli_errors::chain(&err), &secrets)),
        Err(_) => {
            let mut out = CheckOutcome::failed(format!("MCP tool {} timed out after {}s", spec.display_label(), spec.timeout_secs));
            out.timed_out = true;
            out
        }
    }
}

async fn run_stdio_mcp(definition: &Value, spec: &ToolSpec, secrets: &[String]) -> Result<CheckOutcome> {
    let command = definition
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("stdio MCP server missing command"))?;
    let args: Vec<String> = definition
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    let mut cmd = Command::new(command);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(env_map) = definition.get("env").and_then(Value::as_object) {
        for (k, v) in env_map {
            if let Some(val) = v.as_str() {
                cmd.env(k, val);
            }
        }
    }
    let mut child = cmd.spawn().map_err(|e| anyhow!("could not start MCP server {command}: {e}"))?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("MCP server stdin unavailable"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("MCP server stdout unavailable"))?;
    let mut lines = BufReader::new(stdout).lines();

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "loka-schedule", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    write_jsonrpc_line(&mut stdin, &init).await?;
    let init_resp = read_jsonrpc_id(&mut lines, 1).await?;
    if init_resp.get("error").is_some() {
        let _ = child.kill().await;
        return Ok(outcome_from_jsonrpc(&init_resp, secrets));
    }

    let initialized = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {}
    });
    write_jsonrpc_line(&mut stdin, &initialized).await?;

    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": spec.tool_name,
            "arguments": spec.tool_args
        }
    });
    write_jsonrpc_line(&mut stdin, &call).await?;
    let call_resp = read_jsonrpc_id(&mut lines, 2).await?;
    drop(stdin);
    let _ = child.kill().await;
    Ok(outcome_from_jsonrpc(&call_resp, secrets))
}

async fn write_jsonrpc_line(stdin: &mut tokio::process::ChildStdin, msg: &Value) -> Result<()> {
    let mut buf = serde_json::to_vec(msg)?;
    buf.push(b'\n');
    stdin.write_all(&buf).await?;
    stdin.flush().await?;
    Ok(())
}

async fn read_jsonrpc_id<R: tokio::io::AsyncBufRead + Unpin>(
    lines: &mut tokio::io::Lines<R>,
    wanted_id: u64,
) -> Result<Value> {
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("id").and_then(Value::as_u64) == Some(wanted_id) {
            return Ok(val);
        }
    }
    bail!("MCP server closed stdout before answering request {wanted_id}")
}

async fn run_http_mcp(
    definition: &Value,
    spec: &ToolSpec,
    secrets: &[String],
    is_cloud: bool,
) -> Result<CheckOutcome> {
    let raw_url = definition
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("HTTP MCP server missing url"))?;
    let url = check_http_url(raw_url, !is_cloud)?;
    let mut headers = BTreeMap::new();
    if let Some(map) = definition.get("headers").and_then(Value::as_object) {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                headers.insert(k.clone(), s.to_string());
            }
        }
    }
    let is_sse = definition.get("type").and_then(Value::as_str) == Some("sse")
        || definition.get("transport").and_then(Value::as_str) == Some("sse");
    let client = build_http_client(spec.timeout_secs, is_cloud)?;

    if is_sse {
        return run_legacy_sse_mcp(&client, &url, &headers, spec, secrets, is_cloud).await;
    }

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "loka-schedule", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    let (init_resp, session_id) = post_streamable_mcp(&client, &url, &headers, None, &init, 1).await?;
    if init_resp.get("error").is_some() {
        return Ok(outcome_from_jsonrpc(&init_resp, secrets));
    }

    let initialized = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {}
    });
    let _ = post_streamable_notification(&client, &url, &headers, session_id.as_deref(), &initialized).await;

    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": spec.tool_name,
            "arguments": spec.tool_args
        }
    });
    let (call_resp, _) = post_streamable_mcp(&client, &url, &headers, session_id.as_deref(), &call, 2).await?;
    Ok(outcome_from_jsonrpc(&call_resp, secrets))
}

async fn post_streamable_notification(
    client: &reqwest::Client,
    url: &reqwest::Url,
    headers: &BTreeMap<String, String>,
    session_id: Option<&str>,
    body: &Value,
) -> Result<()> {
    let mut req = client
        .post(url.clone())
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if let Some(sid) = session_id {
        req = req.header("mcp-session-id", sid);
    }
    let _ = req.json(body).send().await?;
    Ok(())
}

async fn post_streamable_mcp(
    client: &reqwest::Client,
    url: &reqwest::Url,
    headers: &BTreeMap<String, String>,
    session_id: Option<&str>,
    body: &Value,
    wanted_id: u64,
) -> Result<(Value, Option<String>)> {
    let mut req = client
        .post(url.clone())
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if let Some(sid) = session_id {
        req = req.header("mcp-session-id", sid);
    }
    let resp = req.json(body).send().await?;
    let status = resp.status();
    let next_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .or_else(|| session_id.map(String::from));
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (text, _) = read_response_capped(resp, 256 * 1024).await?;
    if !status.is_success() {
        bail!("MCP server returned HTTP {status}: {}", text.chars().take(300).collect::<String>());
    }
    if content_type.starts_with("text/event-stream") {
        let parsed = parse_sse_jsonrpc(&text, wanted_id)
            .ok_or_else(|| anyhow!("MCP SSE response did not contain JSON-RPC id {wanted_id}"))?;
        return Ok((parsed, next_sid));
    }
    let parsed: Value = serde_json::from_str(text.trim())
        .map_err(|e| anyhow!("MCP server returned unreadable JSON: {e}"))?;
    Ok((parsed, next_sid))
}

fn parse_sse_jsonrpc(body: &str, wanted_id: u64) -> Option<Value> {
    let mut data_buf = Vec::new();
    for line in body.lines().chain(std::iter::once("")) {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            if !data_buf.is_empty() {
                let joined = data_buf.join("\n");
                data_buf.clear();
                if let Ok(val) = serde_json::from_str::<Value>(joined.trim()) {
                    if val.get("id").and_then(Value::as_u64) == Some(wanted_id) {
                        return Some(val);
                    }
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            data_buf.push(rest.trim_start().to_string());
        }
    }
    None
}

async fn run_legacy_sse_mcp(
    client: &reqwest::Client,
    url: &reqwest::Url,
    headers: &BTreeMap<String, String>,
    spec: &ToolSpec,
    secrets: &[String],
    is_cloud: bool,
) -> Result<CheckOutcome> {
    let mut req = client.get(url.clone()).header("accept", "text/event-stream");
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = req.send().await?;
    if !resp.status().is_success() {
        bail!("MCP SSE endpoint returned HTTP {}", resp.status());
    }
    let mut stream = resp.bytes_stream();
    let mut pending = String::new();
    let mut current_event = String::new();
    let mut current_data: Vec<String> = Vec::new();
    let mut endpoint_url: Option<reqwest::Url> = None;

    let read_next_event = |pending: &mut String, current_event: &mut String, current_data: &mut Vec<String>| -> Option<(String, String)> {
        while let Some(pos) = pending.find('\n') {
            let line = pending[..pos].trim_end_matches('\r').to_string();
            pending.drain(..=pos);
            if line.is_empty() {
                if !current_data.is_empty() {
                    let ev = if current_event.is_empty() { "message".to_string() } else { std::mem::take(current_event) };
                    let data = current_data.join("\n");
                    current_data.clear();
                    return Some((ev, data));
                }
                current_event.clear();
                continue;
            }
            if let Some(ev) = line.strip_prefix("event:") {
                *current_event = ev.trim().to_string();
            } else if let Some(d) = line.strip_prefix("data:") {
                current_data.push(d.trim_start().to_string());
            }
        }
        None
    };

    while endpoint_url.is_none() {
        if let Some((ev, data)) = read_next_event(&mut pending, &mut current_event, &mut current_data) {
            if ev == "endpoint" {
                let joined = url.join(data.trim()).map_err(|e| anyhow!("invalid SSE endpoint: {e}"))?;
                let checked = check_http_url(joined.as_str(), !is_cloud)?;
                if !same_origin(url, &checked) {
                    bail!("MCP SSE endpoint redirected to a different origin");
                }
                endpoint_url = Some(checked);
                break;
            }
        }
        match stream.next().await {
            Some(Ok(chunk)) => pending.push_str(&String::from_utf8_lossy(&chunk)),
            Some(Err(e)) => bail!("SSE stream error: {e}"),
            None => bail!("SSE stream closed before sending endpoint"),
        }
    }
    let post_url = endpoint_url.expect("endpoint set");
    let post_msg = |body: Value| {
        let client = client.clone();
        let post_url = post_url.clone();
        let headers = headers.clone();
        async move {
            let mut req = client.post(post_url).header("content-type", "application/json");
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            let r = req.json(&body).send().await?;
            if !r.status().is_success() {
                bail!("MCP SSE post returned HTTP {}", r.status());
            }
            Ok::<(), anyhow::Error>(())
        }
    };

    post_msg(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "loka-schedule", "version": env!("CARGO_PKG_VERSION") }
        }
    }))
    .await?;

    let mut stage = 1u64;
    loop {
        while let Some((_, data)) = read_next_event(&mut pending, &mut current_event, &mut current_data) {
            let Ok(val) = serde_json::from_str::<Value>(data.trim()) else {
                continue;
            };
            if val.get("id").and_then(Value::as_u64) == Some(stage) {
                if stage == 1 {
                    if val.get("error").is_some() {
                        return Ok(outcome_from_jsonrpc(&val, secrets));
                    }
                    post_msg(json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} })).await?;
                    post_msg(json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": { "name": spec.tool_name, "arguments": spec.tool_args }
                    }))
                    .await?;
                    stage = 2;
                } else {
                    return Ok(outcome_from_jsonrpc(&val, secrets));
                }
            }
        }
        match stream.next().await {
            Some(Ok(chunk)) => pending.push_str(&String::from_utf8_lossy(&chunk)),
            Some(Err(e)) => bail!("SSE stream error: {e}"),
            None => bail!("SSE stream closed before answering tool call"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{http::HeaderMap, Router};
    #[cfg(unix)]
    use loka_shared::conditional_schedules::{
        evaluate_transition, Condition, NotifyMode, SignalState, TransitionAction, TransitionInput,
    };

    #[cfg(unix)]
    #[tokio::test]
    async fn stdio_mcp_tool_check_evaluates_canary_starts_with_fail_with_zero_llm_turns() {
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fal2d2-mock","version":"1.0"}}}\n'
      ;;
    *'"method":"tools/call"'*)
      case "$line" in
        *'"mode":"fail"'*)
          printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"FAIL: canary 2 unhealthy (token=secret-canary-xyz)"}],"isError":false}}\n'
          ;;
        *)
          printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"OK: all canaries green"}],"isError":false}}\n'
          ;;
      esac
      ;;
  esac
done
"#;
        let def = json!({
            "command": "/bin/sh",
            "args": ["-c", script],
            "env": { "API_KEY": "secret-canary-xyz" }
        });
        let cond = Condition::StartsWith {
            value: "FAIL".into(),
            case_insensitive: false,
            trim: true,
        };
        let now = chrono::Utc::now();

        let ok_spec = ToolSpec::validated("ask", Some(json!({ "mode": "ok" })), Some("fal2d2"), Some(15), None).unwrap();
        let ok_out = run_mcp_tool("fal2d2", &def, &ok_spec, &[], false, None).await;
        assert!(ok_out.ok, "{ok_out:?}");
        assert_eq!(ok_out.output, "OK: all canaries green");
        let t1 = evaluate_transition(&TransitionInput {
            previous_state: SignalState::Ok,
            previous_hash: None,
            last_signal_at: None,
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now,
            outcome: &ok_out,
        });
        assert_eq!(t1.action, TransitionAction::Silent);

        let fail_spec = ToolSpec::validated("ask", Some(json!({ "mode": "fail" })), Some("fal2d2"), Some(15), None).unwrap();
        let fail_out = run_mcp_tool("fal2d2", &def, &fail_spec, &[], false, None).await;
        assert!(fail_out.ok, "{fail_out:?}");
        assert!(fail_out.output.starts_with("FAIL: canary 2 unhealthy"));
        assert!(!fail_out.output.contains("secret-canary-xyz"), "MCP env secrets must be redacted: {}", fail_out.output);

        let t2 = evaluate_transition(&TransitionInput {
            previous_state: t1.next_state,
            previous_hash: Some(&ok_out.output_hash),
            last_signal_at: None,
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: now + chrono::Duration::minutes(5),
            outcome: &fail_out,
        });
        assert_eq!(t2.action, TransitionAction::Triggered);
        assert_eq!(t2.next_state, SignalState::Triggered);

        let t3 = evaluate_transition(&TransitionInput {
            previous_state: t2.next_state,
            previous_hash: Some(&fail_out.output_hash),
            last_signal_at: Some(now + chrono::Duration::minutes(5)),
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: now + chrono::Duration::minutes(20),
            outcome: &fail_out,
        });
        assert_eq!(t3.action, TransitionAction::Silent);

        let t4 = evaluate_transition(&TransitionInput {
            previous_state: t3.next_state,
            previous_hash: Some(&fail_out.output_hash),
            last_signal_at: Some(now + chrono::Duration::minutes(5)),
            condition: &cond,
            notify_mode: NotifyMode::OnTransition,
            notify_recovery: true,
            cooldown_minutes: Some(60),
            now: now + chrono::Duration::minutes(25),
            outcome: &ok_out,
        });
        assert_eq!(t4.action, TransitionAction::Recovered);
        assert_eq!(t4.next_state, SignalState::Ok);
    }

    #[tokio::test]
    async fn http_mcp_streamable_and_http_ssrf_and_redirect_secret_stripping() {
        let app = Router::new()
            .route(
                "/mcp",
                post(|axum::Json(body): axum::Json<Value>| async move {
                    let id = body.get("id").cloned().unwrap_or(json!(0));
                    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
                    match method {
                        "initialize" => axum::Json(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "protocolVersion": "2025-06-18", "capabilities": { "tools": {} } }
                        })),
                        "tools/call" => {
                            let arg = body.pointer("/params/arguments/q").and_then(Value::as_str).unwrap_or("");
                            axum::Json(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "content": [{ "type": "text", "text": format!("FAIL: {arg}") }], "isError": false }
                            }))
                        }
                        _ => axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
                    }
                }),
            )
            .route(
                "/echo",
                get(|headers: HeaderMap| async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("none");
                    format!("{{\"auth\":\"{auth}\"}}")
                }),
            )
            .route(
                "/redir-metadata",
                get(|| async move {
                    (
                        axum::http::StatusCode::FOUND,
                        [("location", "http://169.254.169.254/latest/meta-data/")],
                    )
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let mcp_def = json!({ "url": format!("{base}/mcp"), "headers": { "Authorization": "Bearer tok-123" } });
        let spec = ToolSpec::validated("canary_check", Some(json!({ "q": "db-lag" })), Some("remote"), Some(15), None).unwrap();

        let cloud_blocked = run_mcp_tool("remote", &mcp_def, &spec, &[], true, None).await;
        assert!(!cloud_blocked.ok, "cloud MCP must block loopback URL");

        let device_ok = run_mcp_tool("remote", &mcp_def, &spec, &[], false, None).await;
        assert!(device_ok.ok, "{device_ok:?}");
        assert_eq!(device_ok.output, "FAIL: db-lag");

        let mut raw_headers = BTreeMap::new();
        raw_headers.insert("Authorization".into(), "Bearer ${secret:MY_KEY}".into());
        let http_spec = HttpSpec::validated(&format!("{base}/echo"), Some("GET"), raw_headers, None, Some(10), None, false).unwrap();
        let mut resolved = BTreeMap::new();
        resolved.insert("Authorization".into(), "Bearer real-secret-val".into());

        let cloud_http = run_http(&http_spec, &resolved, &["real-secret-val".into()], true).await;
        assert!(!cloud_http.ok, "cloud HTTP must block loopback");

        let device_http = run_http(&http_spec, &resolved, &["real-secret-val".into()], false).await;
        assert!(device_http.ok, "{device_http:?}");
        assert!(!device_http.output.contains("real-secret-val"), "secret must be redacted from response");
        assert!(device_http.output.contains("[REDACTED]"));

        let redir_spec = HttpSpec::validated(&format!("{base}/redir-metadata"), Some("GET"), BTreeMap::new(), None, Some(10), None, false).unwrap();
        let redir_out = run_http(&redir_spec, &BTreeMap::new(), &[], false).await;
        assert!(!redir_out.ok, "redirect to 169.254.169.254 must be blocked even on device");

        handle.abort();
    }
}
