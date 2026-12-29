use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub const MAX_BYTES: usize = 32 * 1024;
pub const MAX_ELEMENTS: usize = 80;
pub const MAX_DEPTH: usize = 12;

const ACTIONS: &[&str] = &["reply", "submit", "setState", "pushState", "removeState", "validateForm"];
pub fn is_interactive(spec: &Value) -> bool {
    let Some(elements) = spec.get("elements").and_then(Value::as_object) else {
        return false;
    };
    for element in elements.values() {
        let kind = element.get("type").and_then(Value::as_str).unwrap_or("");
        if matches!(kind, "Button" | "TextInput" | "Select" | "Checkbox") {
            return true;
        }
        if let Some(on) = element.get("on").and_then(Value::as_object) {
            for binding in on.values() {
                let list = match binding {
                    Value::Array(items) => items.iter().collect::<Vec<_>>(),
                    other => vec![other],
                };
                if list.iter().any(|b| {
                    matches!(b.get("action").and_then(Value::as_str), Some("reply" | "submit"))
                }) {
                    return true;
                }
            }
        }
    }
    false
}

struct Component {
    name: &'static str,
    strings: &'static [&'static str],
    arrays: &'static [&'static str],
    children: bool,
}

const COMPONENTS: &[Component] = &[
    Component { name: "Card", strings: &[], arrays: &[], children: true },
    Component { name: "Stack", strings: &[], arrays: &[], children: true },
    Component { name: "Heading", strings: &["text"], arrays: &[], children: false },
    Component { name: "Text", strings: &["text"], arrays: &[], children: false },
    Component { name: "Metric", strings: &["label"], arrays: &[], children: false },
    Component { name: "Progress", strings: &[], arrays: &[], children: false },
    Component { name: "Badge", strings: &["label"], arrays: &[], children: false },
    Component { name: "Table", strings: &[], arrays: &["columns", "rows"], children: false },
    Component { name: "Chart", strings: &[], arrays: &["labels", "series"], children: false },
    Component { name: "Diff", strings: &["path", "patch", "summary"], arrays: &[], children: false },
    Component { name: "Gantt", strings: &["title"], arrays: &["rows"], children: false },
    Component { name: "FlameGraph", strings: &["title", "uploadId", "summary"], arrays: &[], children: false },
    Component { name: "Patch", strings: &["title", "uploadId", "summary"], arrays: &[], children: false },
    Component { name: "List", strings: &[], arrays: &["items"], children: false },
    Component { name: "Divider", strings: &[], arrays: &[], children: false },
    Component { name: "Ref", strings: &["ref"], arrays: &[], children: false },
    Component { name: "Link", strings: &["label", "href"], arrays: &[], children: false },
    Component { name: "Button", strings: &["label"], arrays: &[], children: false },
    Component { name: "TextInput", strings: &["label"], arrays: &[], children: false },
    Component { name: "Select", strings: &["label"], arrays: &["options"], children: false },
    Component { name: "Checkbox", strings: &["label"], arrays: &[], children: false },
];

pub const GUIDE: &str = "Show your owner a small interactive card in your chat (json-render spec). Use it only when a layout clearly beats prose: a status dashboard, a chart of numbers over time or across groups, a comparison table, or a short form or set of buttons you need answered. When they ask for a chart or graph, this is it: bar to compare groups, line or area for change over time, pie only for a few parts of one whole. Plain replies stay the default. \
The card appears as its own message before your reply; summary is the plain text shown in notifications and phones and quoted back to you when they answer. \
spec = {\"root\": \"<key>\", \"elements\": {\"<key>\": {\"type\": \"...\", \"props\": {...}, \"children\": [\"<key>\", ...], \"on\": {\"press\": {\"action\": \"...\", \"params\": {...}}}, \"visible\": {\"$state\": \"/path\", \"eq\": \"x\"}}}, \"state\": {...}}. Max 80 elements, 32 KB. \
Components (props; ? = optional): Card(title?, subtitle?; children), Stack(direction? row|column, gap? sm|md|lg; children), Heading(text), Text(text markdown, tone? normal|muted|ok|warn|danger), Metric(label, value string|number, hint?, trend? up|down|flat), Progress(label?, value 0-100), Badge(label, tone?), Table(columns string[] up to 8, rows array of arrays up to 50), Chart(kind? bar|line|area|pie, title?, labels string[] up to 40, series [{name, values number[] one per label}] up to 5 (pie takes one), unit? like $ or %, stacked?), Diff(path, patch, summary, side? LEFT|RIGHT, line?, startLine?; one file, unified git hunks, path 500 UTF-8 bytes, patch 12000 bytes and 160 lines, summary 300 bytes), Gantt(title, rows [{id, label, start?, end?, owner?, status?, dependsOn?}] 1 to 20; dates YYYY-MM-DD from 1900 to 2200, missing dates mean unscheduled), FlameGraph(title, uploadId, summary; an existing uploaded sampled Speedscope JSON profile), Patch(title, uploadId, summary; an existing uploaded unified git patch with multiple files), List(items markdown string[] up to 30, ordered?), Divider(), Ref(ref: quest:<id> | report:<id> | todo:<id> | msg:<id> | practice:<id> | challenge:<id> | course:<id> | device:<id> | setup:<key>, shows a live card), Link(label, href https), Button(label, variant? primary|secondary|danger; on.press), TextInput(label, value {\"$bindState\": \"/form/x\"}, placeholder?, multiline?), Select(label, value {\"$bindState\": ...}, options string[]), Checkbox(label, checked {\"$bindState\": ...}). For Patch, attach a real unified git patch to Loka first, then use its upload id. Never invent an id or URL, and never use an untrusted URL or broaden access to make a patch load. \
Actions for on.press: reply {text} sends that text to you as their answer (text may be {\"$template\": \"Use ${/form/model}\"}); submit {label?} sends every value in state to you as a list; setState {statePath, value} changes local state (tabs, toggles) without sending. A card takes one answer, then locks. Seed form defaults in state. For a lasting dashboard or a choice inside a write-up, put the same spec in a report as a fenced ui code block instead.";

fn fail(path: &str, why: &str) -> Result<()> {
    bail!("{path}: {why}")
}

fn check_on(key: &str, on: &Value) -> Result<()> {
    let Some(events) = on.as_object() else {
        return fail(&format!("elements.{key}.on"), "must be an object like {\"press\": {\"action\": \"reply\", \"params\": {\"text\": \"...\"}}}");
    };
    for (event, binding) in events {
        let list = match binding {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        };
        for b in list {
            let action = b.get("action").and_then(Value::as_str).unwrap_or("");
            if !ACTIONS.contains(&action) {
                return fail(
                    &format!("elements.{key}.on.{event}"),
                    &format!("action must be one of {}", ACTIONS.join(", ")),
                );
            }
        }
    }
    Ok(())
}

const CHART_KINDS: &[&str] = &["bar", "line", "area", "pie"];
pub const CHART_MAX_LABELS: usize = 40;
pub const CHART_MAX_SERIES: usize = 5;
const DIFF_MAX_PATH_BYTES: usize = 500;
const DIFF_MAX_PATCH_BYTES: usize = 12_000;
const DIFF_MAX_PATCH_LINES: usize = 160;
const DIFF_MAX_SUMMARY_BYTES: usize = 300;
const DIFF_MAX_LINE: u64 = 2_147_483_647;
const GANTT_MAX_ROWS: usize = 20;

fn check_chart(path: &str, props: &Value) -> Result<()> {
    let kind = match props.get("kind") {
        None | Some(Value::Null) => "bar",
        Some(Value::String(k)) if CHART_KINDS.contains(&k.as_str()) => k.as_str(),
        Some(_) => return fail(&format!("{path}.props.kind"), &format!("must be one of {}", CHART_KINDS.join(", "))),
    };
    let labels = props.get("labels").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
    if labels == 0 || labels > CHART_MAX_LABELS || !props["labels"].as_array().is_some_and(|l| l.iter().all(Value::is_string)) {
        return fail(&format!("{path}.props.labels"), &format!("must hold 1 to {CHART_MAX_LABELS} strings"));
    }
    let series = props.get("series").and_then(Value::as_array).cloned().unwrap_or_default();
    let most = if kind == "pie" { 1 } else { CHART_MAX_SERIES };
    if series.is_empty() || series.len() > most {
        return fail(&format!("{path}.props.series"), &format!("must hold 1 to {most} series for a {kind} chart"));
    }
    for (i, one) in series.iter().enumerate() {
        let at = format!("{path}.props.series[{i}]");
        if !one.get("name").is_some_and(Value::is_string) {
            return fail(&format!("{at}.name"), "is required and must be a string");
        }
        let values = one.get("values").and_then(Value::as_array).cloned().unwrap_or_default();
        if values.len() != labels || !values.iter().all(|v| v.as_f64().is_some_and(f64::is_finite)) {
            return fail(&format!("{at}.values"), &format!("must hold {labels} numbers, one per label"));
        }
        if kind == "pie" && values.iter().any(|v| v.as_f64().is_some_and(|n| n < 0.0)) {
            return fail(&format!("{at}.values"), "cannot be negative in a pie chart");
        }
    }
    Ok(())
}

fn check_diff(path: &str, props: &Value) -> Result<()> {
    for (name, max) in [
        ("path", DIFF_MAX_PATH_BYTES),
        ("patch", DIFF_MAX_PATCH_BYTES),
        ("summary", DIFF_MAX_SUMMARY_BYTES),
    ] {
        let value = props[name].as_str().unwrap_or("");
        if value.trim().is_empty() || value.len() > max {
            return fail(&format!("{path}.props.{name}"), &format!("must be non-empty and at most {max} UTF-8 bytes"));
        }
    }
    if props["patch"].as_str().unwrap().split('\n').count() > DIFF_MAX_PATCH_LINES {
        return fail(&format!("{path}.props.patch"), &format!("must hold at most {DIFF_MAX_PATCH_LINES} lines"));
    }
    if let Some(side) = props.get("side").filter(|v| !v.is_null()) {
        if !matches!(side.as_str(), Some("LEFT" | "RIGHT")) {
            return fail(&format!("{path}.props.side"), "must be LEFT or RIGHT");
        }
    }
    let line = optional_diff_line(path, props, "line")?;
    let start = optional_diff_line(path, props, "startLine")?;
    if start.is_some() && line.is_none() {
        return fail(&format!("{path}.props.startLine"), "requires line");
    }
    if start.zip(line).is_some_and(|(start, line)| start > line) {
        return fail(&format!("{path}.props.startLine"), "must be less than or equal to line");
    }
    let allowed = ["path", "patch", "summary", "side", "line", "startLine"];
    if let Some(name) = props.as_object().and_then(|p| p.keys().find(|name| !allowed.contains(&name.as_str()))) {
        return fail(&format!("{path}.props.{name}"), "is not a Diff prop");
    }
    Ok(())
}

fn optional_diff_line(path: &str, props: &Value, name: &str) -> Result<Option<u64>> {
    let Some(value) = props.get(name).filter(|v| !v.is_null()) else { return Ok(None) };
    let Some(value) = value.as_u64().filter(|v| (1..=DIFF_MAX_LINE).contains(v)) else {
        bail!("{path}.props.{name}: must be an integer from 1 to {DIFF_MAX_LINE}");
    };
    Ok(Some(value))
}

fn check_gantt(path: &str, props: &Value) -> Result<()> {
    let title = props["title"].as_str().unwrap_or("");
    if title.trim().is_empty() || title.len() > 120 {
        return fail(&format!("{path}.props.title"), "must be non-empty and at most 120 UTF-8 bytes");
    }
    let rows = props["rows"].as_array().unwrap();
    if rows.is_empty() || rows.len() > GANTT_MAX_ROWS {
        return fail(&format!("{path}.props.rows"), &format!("must hold 1 to {GANTT_MAX_ROWS} rows"));
    }
    let mut ids = HashSet::new();
    for (i, row) in rows.iter().enumerate() {
        let at = format!("{path}.props.rows[{i}]");
        let Some(row) = row.as_object() else { return fail(&at, "must be an object") };
        let id = row.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() || id.len() > 48 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) {
            return fail(&format!("{at}.id"), "must be 1 to 48 ASCII letters, numbers, underscores or hyphens");
        }
        if !ids.insert(id) {
            return fail(&format!("{at}.id"), "must be unique");
        }
        let label = row.get("label").and_then(Value::as_str).unwrap_or("");
        if label.trim().is_empty() || label.len() > 160 {
            return fail(&format!("{at}.label"), "must be non-empty and at most 160 UTF-8 bytes");
        }
        let start = gantt_date(&at, row.get("start"), "start")?;
        let end = gantt_date(&at, row.get("end"), "end")?;
        if start.is_some() != end.is_some() {
            return fail(&at, "start and end must both be present or both be absent");
        }
        if start.zip(end).is_some_and(|(start, end)| end < start) {
            return fail(&format!("{at}.end"), "must be on or after start");
        }
        if let Some(owner) = row.get("owner").filter(|v| !v.is_null()) {
            if owner.as_str().is_none() || owner.as_str().is_some_and(|owner| owner.len() > 80) {
                return fail(&format!("{at}.owner"), "must be a string of at most 80 UTF-8 bytes");
            }
        }
        if let Some(status) = row.get("status").filter(|v| !v.is_null()) {
            if !matches!(status.as_str(), Some("planned" | "in-progress" | "done" | "blocked")) {
                return fail(&format!("{at}.status"), "must be planned, in-progress, done or blocked");
            }
        }
        let allowed = ["id", "label", "start", "end", "owner", "status", "dependsOn"];
        if let Some(name) = row.keys().find(|name| !allowed.contains(&name.as_str())) {
            return fail(&format!("{at}.{name}"), "is not a Gantt row field");
        }
    }
    for (i, row) in rows.iter().enumerate() {
        let at = format!("{path}.props.rows[{i}].dependsOn");
        let id = row["id"].as_str().unwrap();
        let depends: &[Value] = match row.get("dependsOn") {
            None | Some(Value::Null) => &[],
            Some(Value::Array(values)) if values.len() <= 8 => values,
            Some(_) => return fail(&at, "must hold at most 8 row ids"),
        };
        let mut unique = HashSet::new();
        for value in depends {
            let Some(dependency) = value.as_str() else { return fail(&at, "must contain only row ids") };
            if dependency == id || !ids.contains(dependency) || !unique.insert(dependency) {
                return fail(&at, "must contain distinct existing row ids other than its own id");
            }
        }
    }
    let allowed = ["title", "rows"];
    if let Some(name) = props.as_object().and_then(|p| p.keys().find(|name| !allowed.contains(&name.as_str()))) {
        return fail(&format!("{path}.props.{name}"), "is not a Gantt prop");
    }
    Ok(())
}

fn gantt_date(path: &str, value: Option<&Value>, name: &str) -> Result<Option<chrono::NaiveDate>> {
    use chrono::Datelike;
    let Some(value) = value.filter(|v| !v.is_null()) else { return Ok(None) };
    let Some(text) = value.as_str().filter(|text| {
        text.len() == 10 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-'
    }) else {
        bail!("{path}.{name}: must be a real date in YYYY-MM-DD form");
    };
    let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") else {
        bail!("{path}.{name}: must be a real date in YYYY-MM-DD form");
    };
    if !(1900..=2200).contains(&date.year()) {
        bail!("{path}.{name}: year must be from 1900 to 2200");
    }
    Ok(Some(date))
}

fn check_uploaded_view(path: &str, props: &Value, kind: &str) -> Result<()> {
    for (name, max) in [("title", 120), ("summary", 300)] {
        let value = props[name].as_str().unwrap_or("");
        if value.trim().is_empty() || value.len() > max {
            return fail(&format!("{path}.props.{name}"), &format!("must be non-empty and at most {max} UTF-8 bytes"));
        }
    }
    let upload = props["uploadId"].as_str().unwrap_or("");
    let canonical = upload.len() == 36
        && upload.as_bytes()[8] == b'-'
        && upload.as_bytes()[13] == b'-'
        && upload.as_bytes()[18] == b'-'
        && upload.as_bytes()[23] == b'-'
        && uuid::Uuid::parse_str(upload).is_ok();
    if !canonical {
        return fail(&format!("{path}.props.uploadId"), "must be a canonical hyphenated UUID");
    }
    let allowed = ["title", "uploadId", "summary"];
    if let Some(name) = props.as_object().and_then(|p| p.keys().find(|name| !allowed.contains(&name.as_str()))) {
        return fail(&format!("{path}.props.{name}"), &format!("is not a {kind} prop"));
    }
    Ok(())
}

pub fn normalize(spec: &Value) -> Result<Value> {
    let Some(obj) = spec.as_object() else { bail!("spec must be an object with root and elements") };
    let root = obj.get("root").and_then(Value::as_str).unwrap_or("").to_string();
    if root.is_empty() {
        bail!("spec.root must name one of the elements");
    }
    let Some(elements) = obj.get("elements").and_then(Value::as_object) else {
        bail!("spec.elements must be an object keyed by element id")
    };
    if elements.is_empty() || elements.len() > MAX_ELEMENTS {
        bail!("spec.elements must hold 1 to {MAX_ELEMENTS} elements, got {}", elements.len());
    }
    if !elements.contains_key(&root) {
        bail!("spec.root \"{root}\" is not in elements");
    }
    let kinds: HashMap<&str, &Component> = COMPONENTS.iter().map(|c| (c.name, c)).collect();
    let mut out = Map::new();
    for (key, el) in elements {
        let path = format!("elements.{key}");
        let Some(el) = el.as_object() else { bail!("{path} must be an object") };
        let kind = el.get("type").and_then(Value::as_str).unwrap_or("");
        let Some(def) = kinds.get(kind) else {
            bail!(
                "{path}.type \"{kind}\" is not a component; use one of {}",
                COMPONENTS.iter().map(|c| c.name).collect::<Vec<_>>().join(", ")
            );
        };
        let props = match el.get("props") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(Value::Object(p)) => Value::Object(p.clone()),
            Some(_) => bail!("{path}.props must be an object"),
        };
        for name in def.strings {
            if !props.get(*name).is_some_and(Value::is_string) {
                fail(&format!("{path}.props.{name}"), "is required and must be a string")?;
            }
        }
        for name in def.arrays {
            if !props.get(*name).is_some_and(Value::is_array) {
                fail(&format!("{path}.props.{name}"), "is required and must be an array")?;
            }
        }
        if kind == "Metric" && !props.get("value").is_some_and(|v| v.is_string() || v.is_number()) {
            fail(&format!("{path}.props.value"), "is required and must be a string or number")?;
        }
        if kind == "Chart" {
            check_chart(&path, &props)?;
        }
        if kind == "Diff" {
            check_diff(&path, &props)?;
            if el.get("on").is_some_and(|v| !v.is_null()) {
                fail(&format!("{path}.on"), "Diff is read-only and cannot have actions")?;
            }
        }
        if kind == "Gantt" {
            check_gantt(&path, &props)?;
        }
        if kind == "FlameGraph" {
            check_uploaded_view(&path, &props, kind)?;
            if el.get("on").is_some_and(|v| !v.is_null()) {
                fail(&format!("{path}.on"), "FlameGraph is read-only and cannot have actions")?;
            }
        }
        if kind == "Patch" {
            check_uploaded_view(&path, &props, kind)?;
            if el.get("on").is_some_and(|v| !v.is_null()) {
                fail(&format!("{path}.on"), "Patch is read-only and cannot have actions")?;
            }
        }
        if kind == "Progress" && !props.get("value").and_then(Value::as_f64).is_some_and(|v| (0.0..=100.0).contains(&v)) {
            fail(&format!("{path}.props.value"), "is required and must be a number from 0 to 100")?;
        }
        let children = match el.get("children") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|c| c.as_str().map(str::to_string).ok_or_else(|| anyhow::anyhow!("{path}.children must list element keys")))
                .collect::<Result<Vec<_>>>()?,
            Some(_) => bail!("{path}.children must be an array of element keys"),
        };
        if !children.is_empty() && !def.children {
            bail!("{path}: {kind} has no children; only Card and Stack hold children");
        }
        for child in &children {
            if !elements.contains_key(child) {
                bail!("{path}.children names \"{child}\", which is not in elements");
            }
        }
        if let Some(on) = el.get("on") {
            check_on(key, on)?;
        }
        let mut clean = Map::new();
        clean.insert("type".into(), json!(kind));
        clean.insert("props".into(), props);
        clean.insert("children".into(), json!(children));
        for extra in ["on", "visible", "repeat", "watch"] {
            if let Some(v) = el.get(extra).filter(|v| !v.is_null()) {
                clean.insert(extra.into(), v.clone());
            }
        }
        out.insert(key.clone(), Value::Object(clean));
    }
    let mut seen = HashSet::new();
    let mut stack = vec![(root.clone(), 0usize, vec![root.clone()])];
    while let Some((key, depth, trail)) = stack.pop() {
        if depth > MAX_DEPTH {
            bail!("spec nests deeper than {MAX_DEPTH} levels");
        }
        seen.insert(key.clone());
        for child in out[&key]["children"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if trail.iter().any(|t| t == child) {
                bail!("elements.{key}.children loops back to \"{child}\"");
            }
            let mut next = trail.clone();
            next.push(child.to_string());
            stack.push((child.to_string(), depth + 1, next));
        }
    }
    let mut normalized = Map::new();
    normalized.insert("root".into(), json!(root));
    normalized.insert("elements".into(), Value::Object(out));
    if let Some(state) = obj.get("state").filter(|v| !v.is_null()) {
        if !state.is_object() {
            bail!("spec.state must be an object");
        }
        normalized.insert("state".into(), state.clone());
    }
    let normalized = Value::Object(normalized);
    let size = normalized.to_string().len();
    if size > MAX_BYTES {
        bail!("spec is {size} bytes; keep it under {MAX_BYTES}");
    }
    if seen.len() < elements.len() {
        bail!("some elements are never reached from root; list them in a Card or Stack's children or drop them");
    }
    Ok(normalized)
}

pub fn check_markdown(body: &str) -> Result<usize> {
    let mut found = 0;
    let mut open: Option<(String, bool, usize, Vec<&str>)> = None;
    for (i, line) in body.lines().enumerate() {
        let trimmed = line.trim_start();
        let fence = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(f));
        match (&mut open, fence) {
            (None, Some(f)) => {
                let marker: String = trimmed.chars().take_while(|c| f.starts_with(*c)).collect();
                let info = trimmed[marker.len()..].trim();
                let is_ui = info.split_whitespace().next() == Some("ui");
                open = Some((marker, is_ui, i + 1, Vec::new()));
            }
            (Some((marker, is_ui, start, lines)), _) => {
                if trimmed.starts_with(marker.as_str()) && trimmed[marker.len()..].trim().is_empty() {
                    if *is_ui {
                        found += 1;
                        check_block(found, *start, &lines.join("\n"))?;
                    }
                    open = None;
                } else {
                    lines.push(line);
                }
            }
            (None, None) => {}
        }
    }
    if let Some((_, true, start, lines)) = open {
        found += 1;
        check_block(found, start, &lines.join("\n"))?;
    }
    Ok(found)
}

fn check_block(n: usize, line: usize, text: &str) -> Result<()> {
    let spec: Value = serde_json::from_str(text).map_err(|e| anyhow::anyhow!("ui block {n} (line {line}) is not valid JSON: {e}"))?;
    normalize(&spec).map_err(|e| anyhow::anyhow!("ui block {n} (line {line}): {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Value {
        json!({
            "root": "c",
            "elements": {
                "c": { "type": "Card", "props": { "title": "Pick" }, "children": ["m", "s", "b"] },
                "m": { "type": "Metric", "props": { "label": "Spend", "value": 4.2 } },
                "s": { "type": "Select", "props": { "label": "Model", "value": { "$bindState": "/form/model" }, "options": ["a", "b"] } },
                "b": { "type": "Button", "props": { "label": "Go" }, "on": { "press": { "action": "submit", "params": {} } } }
            },
            "state": { "form": { "model": "a" } }
        })
    }

    #[test]
    fn fills_defaults_and_keeps_bindings() {
        let out = normalize(&form()).unwrap();
        assert_eq!(out["elements"]["m"]["children"], json!([]));
        assert_eq!(out["elements"]["b"]["on"]["press"]["action"], "submit");
        assert_eq!(out["state"]["form"]["model"], "a");
    }

    #[test]
    fn charts_need_one_number_per_label() {
        let chart = |props: Value| json!({ "root": "c", "elements": { "c": { "type": "Chart", "props": props } } });
        let good = chart(json!({ "kind": "line", "labels": ["Mon", "Tue"], "series": [{ "name": "Spend", "values": [1.5, 2] }], "unit": "$" }));
        assert!(normalize(&good).is_ok());
        assert!(normalize(&chart(json!({ "labels": ["a"], "series": [{ "name": "n", "values": [1] }] }))).is_ok());
        let short = chart(json!({ "labels": ["a", "b"], "series": [{ "name": "n", "values": [1] }] }));
        assert!(normalize(&short).unwrap_err().to_string().contains("one per label"));
        let kind = chart(json!({ "kind": "radar", "labels": ["a"], "series": [{ "name": "n", "values": [1] }] }));
        assert!(normalize(&kind).unwrap_err().to_string().contains("props.kind"));
        let pie = chart(json!({ "kind": "pie", "labels": ["a"], "series": [{ "name": "n", "values": [1] }, { "name": "m", "values": [2] }] }));
        assert!(normalize(&pie).unwrap_err().to_string().contains("1 to 1 series"));
        let text = chart(json!({ "labels": ["a"], "series": [{ "name": "n", "values": ["1"] }] }));
        assert!(normalize(&text).is_err());
        assert!(GUIDE.contains("Chart("));
    }

    #[test]
    fn diffs_are_bounded_read_only_file_changes() {
        let diff = |props: Value| json!({ "root": "d", "elements": { "d": { "type": "Diff", "props": props } } });
        let good = diff(json!({
            "path": "frontend/components/button.tsx",
            "summary": "Use the shared action button.",
            "patch": "@@ -1,3 +1,3 @@\n-<button onClick={() => fetch(url)}>Go</button>\n+<ActionButton>Go</ActionButton>",
            "side": "RIGHT",
            "line": 3,
            "startLine": 1
        }));
        assert!(normalize(&good).is_ok());
        assert!(GUIDE.contains("Diff("));

        for props in [
            json!({ "path": " ", "summary": "Summary", "patch": "@@ -1 +1 @@" }),
            json!({ "path": "a.rs", "summary": " ", "patch": "@@ -1 +1 @@" }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "\n\t" }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "side": "CENTER" }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "line": 0 }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "line": 3.5 }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "line": 2_147_483_648_u64 }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "startLine": 1 }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "line": 3, "startLine": 4 }),
            json!({ "path": "a.rs", "summary": "Summary", "patch": "@@ -1 +1 @@", "href": "https://example.com" }),
        ] {
            assert!(normalize(&diff(props)).is_err());
        }
        assert!(normalize(&diff(json!({ "path": "é".repeat(251), "summary": "Summary", "patch": "@@ -1 +1 @@" }))).is_err());
        assert!(normalize(&diff(json!({ "path": "a.rs", "summary": "é".repeat(151), "patch": "@@ -1 +1 @@" }))).is_err());
        assert!(normalize(&diff(json!({ "path": "a.rs", "summary": "Summary", "patch": "x".repeat(DIFF_MAX_PATCH_BYTES + 1) }))).is_err());
        assert!(normalize(&diff(json!({ "path": "a.rs", "summary": "Summary", "patch": vec!["x"; DIFF_MAX_PATCH_LINES + 1].join("\n") }))).is_err());

        let mut action = good;
        action["elements"]["d"]["on"] = json!({ "press": { "action": "reply", "params": { "text": "apply it" } } });
        assert!(normalize(&action).unwrap_err().to_string().contains("read-only"));
    }

    #[test]
    fn gantt_rows_have_valid_dates_and_dependencies() {
        let gantt = |rows: Value| json!({ "root": "g", "elements": { "g": { "type": "Gantt", "props": { "title": "Launch plan", "rows": rows } } } });
        let good = gantt(json!([
            { "id": "design", "label": "Design", "start": "2026-12-01", "end": "2026-12-03", "owner": "Mina", "status": "done" },
            { "id": "build_1", "label": "Build", "start": "2026-12-04", "end": "2026-12-12", "status": "in-progress", "dependsOn": ["design"] },
            { "id": "announce", "label": "Announce", "dependsOn": ["build_1"] }
        ]));
        assert!(normalize(&good).is_ok());
        assert!(GUIDE.contains("Gantt("));

        for rows in [
            json!([]),
            json!([{ "id": "bad id", "label": "Plan" }]),
            json!([{ "id": "a", "label": " " }]),
            json!([{ "id": "a", "label": "One" }, { "id": "a", "label": "Two" }]),
            json!([{ "id": "a", "label": "Plan", "start": "2026-12-01" }]),
            json!([{ "id": "a", "label": "Plan", "start": "2026-02-29", "end": "2026-03-01" }]),
            json!([{ "id": "a", "label": "Plan", "start": "2026-12-02", "end": "2026-12-01" }]),
            json!([{ "id": "a", "label": "Plan", "status": "running" }]),
            json!([{ "id": "a", "label": "Plan", "dependsOn": ["missing"] }]),
            json!([{ "id": "a", "label": "Plan", "dependsOn": ["a"] }]),
            json!([{ "id": "a", "label": "Plan", "dependsOn": ["b", "b"] }, { "id": "b", "label": "Build" }]),
            json!([{ "id": "a", "label": "Plan", "href": "https://example.com" }]),
        ] {
            assert!(normalize(&gantt(rows)).is_err());
        }
        assert!(normalize(&gantt(json!([{ "id": "a", "label": "é".repeat(81) }]))).is_err());
        assert!(normalize(&gantt(json!([{ "id": "a", "label": "Plan", "start": "2201-01-01", "end": "2201-01-02" }]))).is_err());
    }

    #[test]
    fn flame_graphs_use_existing_profile_uploads() {
        let flame = |props: Value| json!({ "root": "f", "elements": { "f": { "type": "FlameGraph", "props": props } } });
        let good = flame(json!({
            "title": "API samples",
            "uploadId": "550E8400-E29B-41D4-A716-446655440000",
            "summary": "Request parsing holds most sampled time."
        }));
        assert!(normalize(&good).is_ok());
        assert!(GUIDE.contains("FlameGraph("));
        for props in [
            json!({ "title": " ", "uploadId": "550e8400-e29b-41d4-a716-446655440000", "summary": "Measured" }),
            json!({ "title": "Profile", "uploadId": "550e8400e29b41d4a716446655440000", "summary": "Measured" }),
            json!({ "title": "Profile", "uploadId": "550e8400-e29b-41d4-a716-446655440000", "summary": " " }),
            json!({ "title": "Profile", "uploadId": "550e8400-e29b-41d4-a716-446655440000", "summary": "Measured", "url": "https://example.com/profile.json" }),
        ] {
            assert!(normalize(&flame(props)).is_err());
        }
        let mut action = good;
        action["elements"]["f"]["on"] = json!({ "press": { "action": "reply", "params": { "text": "load" } } });
        assert!(normalize(&action).unwrap_err().to_string().contains("read-only"));
    }

    #[test]
    fn patches_use_existing_uploads_without_actions() {
        let patch = |props: Value| json!({ "root": "p", "elements": { "p": { "type": "Patch", "props": props } } });
        let good = patch(json!({
            "title": "Workspace changes",
            "uploadId": "550E8400-E29B-41D4-A716-446655440000",
            "summary": "Updates the shared diff viewer."
        }));
        assert!(normalize(&good).is_ok());
        assert!(GUIDE.contains("Patch("));
        assert!(GUIDE.contains("attach a real unified git patch"));
        for props in [
            json!({ "title": " ", "uploadId": "550e8400-e29b-41d4-a716-446655440000", "summary": "Changes" }),
            json!({ "title": "Changes", "uploadId": "550e8400e29b41d4a716446655440000", "summary": "Changes" }),
            json!({ "title": "Changes", "uploadId": "550e8400-e29b-41d4-a716-446655440000", "summary": " " }),
            json!({ "title": "Changes", "uploadId": "550e8400-e29b-41d4-a716-446655440000", "summary": "Changes", "url": "https://example.com/changes.patch" }),
        ] {
            assert!(normalize(&patch(props)).is_err());
        }
        let mut action = good;
        action["elements"]["p"]["on"] = json!({ "press": { "action": "reply", "params": { "text": "open" } } });
        assert!(normalize(&action).unwrap_err().to_string().contains("read-only"));
    }

    #[test]
    fn checks_ui_blocks_in_markdown() {
        let good = format!("# Title\n\n```ui\n{}\n```\n\n```js\nnot json\n```\n", form());
        assert_eq!(check_markdown(&good).unwrap(), 1);
        let mut bad = form();
        bad["elements"]["m"]["type"] = json!("Script");
        let body = format!("intro\n\n```ui\n{}\n```\n\n```ui\n{bad}\n```\n", form());
        let err = check_markdown(&body).unwrap_err().to_string();
        assert!(err.starts_with("ui block 2 (line 7)"), "{err}");
        assert!(check_markdown("~~~ui\n{oops\n~~~").unwrap_err().to_string().contains("not valid JSON"));
        assert_eq!(check_markdown("no blocks here").unwrap(), 0);
    }

    #[test]
    fn rejects_bad_specs_with_a_reason() {
        let mut bad = form();
        bad["elements"]["m"]["type"] = json!("Script");
        assert!(normalize(&bad).unwrap_err().to_string().contains("not a component"));
        let mut bad = form();
        bad["elements"]["b"]["on"]["press"]["action"] = json!("fetch");
        assert!(normalize(&bad).unwrap_err().to_string().contains("action must be one of"));
        let mut bad = form();
        bad["elements"]["c"]["children"] = json!(["m", "zz"]);
        assert!(normalize(&bad).unwrap_err().to_string().contains("\"zz\""));
        let mut bad = form();
        bad["elements"]["s"]["children"] = json!(["c"]);
        assert!(normalize(&bad).is_err());
        let mut bad = form();
        bad["elements"]["c"]["children"] = json!(["m", "s", "b", "c"]);
        assert!(normalize(&bad).unwrap_err().to_string().contains("loops back"));
        let mut bad = form();
        bad["elements"]["m"]["props"] = json!({ "label": "x" });
        assert!(normalize(&bad).unwrap_err().to_string().contains("props.value"));
        let mut bad = form();
        bad["elements"]["c"]["children"] = json!(["m", "s"]);
        assert!(normalize(&bad).unwrap_err().to_string().contains("never reached"));
    }
}
