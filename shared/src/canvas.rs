use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::access::Role;
use crate::reports::{Report, ReportActor, ReportEventOptions};
use crate::world::{NewEvent, WorldStore};

pub const MAX_ITEMS: usize = 400;
pub const MAX_EDGES: usize = 800;
pub const MAX_TEXT: usize = 8000;
pub const MAX_COMMAND: usize = 2000;
pub const MAX_LABEL: usize = 200;
pub const MAX_INK_POINTS: usize = 2000;
pub const MAX_BYTES: usize = 480 * 1024;
pub const MAX_MARK: usize = 2000;
pub const MAX_OPEN_MARKS: i64 = 200;
const MAX_COORD: f64 = 1_000_000.0;
const MIN_SIZE: f64 = 24.0;
const MAX_SIZE: f64 = 4000.0;
const GAP: f64 = 48.0;

pub const KINDS: [&str; 11] = ["image", "video", "model", "note", "sticky", "ref", "run", "frame", "ink", "ui", "embed"];
pub const COLORS: [&str; 6] = ["lemon", "rose", "mint", "aqua", "honey", "sand"];
pub const LAYOUTS: [&str; 3] = ["row", "grid", "flow"];
pub const MODEL_MIME: &str = "model/gltf-binary";
const REF_KINDS: [&str; 7] = ["quest", "report", "msg", "todo", "agent", "practice", "device"];

pub struct EmbedKind {
    pub kind: &'static str,
    pub size: (f64, f64),
    pub refused: Option<&'static str>,
}

pub const EMBED_KINDS: [EmbedKind; 4] = [
    EmbedKind { kind: "terminal", size: (560.0, 340.0), refused: None },
    EmbedKind { kind: "quest", size: (380.0, 300.0), refused: None },
    EmbedKind { kind: "browser", size: (640.0, 420.0), refused: None },
    EmbedKind { kind: "web", size: (640.0, 460.0), refused: None },
];

pub fn embed_kind(kind: &str) -> Option<&'static EmbedKind> {
    EMBED_KINDS.iter().find(|k| k.kind == kind)
}

pub fn placeable_embeds() -> Vec<&'static str> {
    EMBED_KINDS.iter().filter(|k| k.refused.is_none()).map(|k| k.kind).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Embed {
    pub kind: String,
    pub target: String,
}

impl Embed {
    pub fn quest(&self) -> Option<&str> {
        match self.kind.as_str() {
            "quest" => Some(self.target.as_str()),
            "browser" => browser_target(&self.target).and_then(|(_, quest)| quest),
            _ => None,
        }
    }
}

pub fn browser_target(target: &str) -> Option<(Uuid, Option<&str>)> {
    let (agent, quest) = match target.split_once('/') {
        Some((agent, quest)) => (agent, Some(quest)),
        None => (target, None),
    };
    let agent = Uuid::parse_str(agent).ok()?;
    match quest {
        Some(q) if !quest_target_ok(q) => None,
        _ => Some((agent, quest)),
    }
}

pub const MAX_WEB_URL: usize = 2048;

pub fn web_target(target: &str) -> Option<String> {
    let raw = target.trim();
    if raw.is_empty() || raw.len() > MAX_WEB_URL {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let normalized = parsed.to_string();
    (normalized.len() <= MAX_WEB_URL).then_some(normalized)
}

pub fn terminal_target_parts(target: &str) -> Option<(&str, Option<&str>)> {
    let (device, shell) = match target.split_once('/') {
        Some((device, shell)) => (device, Some(shell)),
        None => (target, None),
    };
    if !quest_target_ok(device) {
        return None;
    }
    match shell {
        Some(s) if s.is_empty() || s.len() > 64 || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => None,
        _ => Some((device, shell)),
    }
}

pub fn terminal_target(target: &str) -> Option<(Uuid, Option<&str>)> {
    let (device, shell) = terminal_target_parts(target)?;
    let device = Uuid::parse_str(device).ok()?;
    Some((device, shell))
}

fn quest_target_ok(target: &str) -> bool {
    let hex: String = target.chars().filter(|c| *c != '-').collect();
    (8..=32).contains(&hex.len()) && hex.chars().all(|c| c.is_ascii_hexdigit()) && target.len() <= 36
}

pub fn embed_problem(embed: &Embed) -> Option<String> {
    let names = placeable_embeds().join(" or ");
    let Some(kind) = embed_kind(&embed.kind) else {
        return Some(format!("an embed is a {names}"));
    };
    if let Some(refused) = kind.refused {
        return Some(refused.to_string());
    }
    let fits = match kind.kind {
        "terminal" => terminal_target_parts(&embed.target).is_some(),
        "browser" => browser_target(&embed.target).is_some(),
        "web" => web_target(&embed.target).is_some(),
        _ => quest_target_ok(&embed.target),
    };
    (!fits).then(|| match kind.kind {
        "terminal" => "a terminal embed's target is one of your person's device ids (or its first 8 or more characters), optionally followed by /<shell id>".to_string(),
        "browser" => "a browser embed's target is the id of one of your person's agents, optionally followed by /<quest id> of a quest that agent works on".to_string(),
        "web" => "a web embed's target is an http:// or https:// web address".to_string(),
        _ => "a quest embed's target is the quest id or its first 8 or more characters".to_string(),
    })
}

fn embed_line(embed: &Embed, resolved: &HashMap<String, String>) -> String {
    match embed.kind.as_str() {
        "quest" => {
            let key = format!("quest:{}", embed.target);
            match resolved.get(&key) {
                Some(found) => format!("live {found} ({key})"),
                None => format!("live quest card ({key})"),
            }
        }
        "terminal" => format!("live terminal on device {}", embed.target.split('/').next().unwrap_or("")),
        "browser" => {
            let agent = embed.target.split('/').next().unwrap_or("");
            match embed.quest() {
                Some(quest) => {
                    let key = format!("quest:{quest}");
                    match resolved.get(&key) {
                        Some(found) => format!("live browser of agent {agent} for {found} ({key})"),
                        None => format!("live browser of agent {agent} for {key}"),
                    }
                }
                None => format!("live browser of agent {agent}"),
            }
        }
        "web" => format!("live web browser at {}", embed.target),
        other => format!("live {other}"),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<[f64; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed: Option<Embed>,
    #[serde(default)]
    pub by: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ItemInput {
    pub id: Option<String>,
    pub kind: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub text: Option<String>,
    pub caption: Option<String>,
    pub upload_id: Option<Uuid>,
    pub target: Option<String>,
    pub command: Option<String>,
    pub color: Option<String>,
    pub locked: Option<bool>,
    pub points: Option<Vec<[f64; 2]>>,
    pub spec: Option<Value>,
    pub embed: Option<Embed>,
    pub by: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EdgeInput {
    pub id: Option<String>,
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Add {
        #[serde(default)]
        items: Vec<ItemInput>,
        #[serde(default)]
        edges: Vec<EdgeInput>,
    },
    Update {
        items: Vec<ItemInput>,
    },
    Remove {
        ids: Vec<String>,
    },
    Connect {
        edges: Vec<EdgeInput>,
    },
    Disconnect {
        ids: Vec<String>,
    },
    Layout {
        ids: Vec<String>,
        mode: String,
        #[serde(default)]
        gap: Option<f64>,
        #[serde(default)]
        columns: Option<usize>,
        #[serde(default)]
        x: Option<f64>,
        #[serde(default)]
        y: Option<f64>,
    },
}

impl Op {
    fn reshapes(&self) -> bool {
        matches!(self, Op::Add { .. } | Op::Remove { .. } | Op::Connect { .. } | Op::Disconnect { .. })
            || matches!(self, Op::Update { items } if items.iter().any(|i| i.text.is_some() || i.caption.is_some() || i.upload_id.is_some() || i.command.is_some() || i.target.is_some() || i.spec.is_some() || i.embed.is_some()))
    }

    fn activity(&self, before: &Canvas, added: &[String]) -> Option<Activity> {
        let ids = |list: &[String]| list.iter().take(ACTIVITY_ITEMS).cloned().collect::<Vec<_>>();
        let ends = |edge: &EdgeInput| vec![edge.from.trim().to_string(), edge.to.trim().to_string()];
        let (verb, items) = match self {
            Op::Add { items, edges } if items.is_empty() => ("connect", edges.first().map(ends).unwrap_or_default()),
            Op::Add { .. } => ("add", ids(added)),
            Op::Update { items } => {
                let moves = items.iter().all(|i| {
                    i.text.is_none() && i.caption.is_none() && i.upload_id.is_none() && i.target.is_none() && i.command.is_none() && i.color.is_none() && i.locked.is_none() && i.points.is_none() && i.spec.is_none()
                });
                let resizes = moves && items.iter().any(|i| i.w.is_some() || i.h.is_some());
                (if resizes { "resize" } else if moves { "move" } else { "edit" }, items.iter().filter_map(|i| i.id.as_deref().map(|id| id.trim().to_string())).take(ACTIVITY_ITEMS).collect())
            }
            Op::Remove { ids: gone } => ("remove", gone.iter().filter(|id| before.items.iter().any(|i| &i.id == *id)).take(ACTIVITY_ITEMS).cloned().collect()),
            Op::Connect { edges } => ("connect", edges.first().map(ends).unwrap_or_default()),
            Op::Disconnect { ids: gone } => ("disconnect", before.edges.iter().find(|e| gone.contains(&e.id)).map(|e| vec![e.from.clone(), e.to.clone()]).unwrap_or_default()),
            Op::Layout { ids: arranged, .. } => ("arrange", ids(arranged)),
        };
        (!items.is_empty()).then_some(Activity { verb, items })
    }
}

pub const ACTIVITY_ITEMS: usize = 8;
pub const MAX_QUOTED_ITEMS: usize = 12;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Activity {
    pub verb: &'static str,
    pub items: Vec<String>,
}

pub fn activity_of(ops: &[Op], before: &Canvas, added: &[String]) -> Option<Activity> {
    ops.iter().find_map(|op| op.activity(before, added))
}

pub const PRESENCE_EVENT: &str = "presence.canvas";
pub const OWNER_ONLY_EMBEDS: &str = "Only the workspace owner can add or change terminal and browser tiles, Run steps and agent cards.";
pub const OWNER_LOCKED: &str = "The workspace owner locked that item, so only they can change or remove it.";

fn owner_only(item: &Item) -> bool {
    item.kind == "run" || item.kind == "ui" || item.embed.as_ref().is_some_and(|embed| matches!(embed.kind.as_str(), "terminal" | "browser"))
}

fn same_content(a: &Item, b: &Item) -> bool {
    a.kind == b.kind && a.text == b.text && a.caption == b.caption && a.command == b.command && a.spec == b.spec && a.embed == b.embed && a.upload_id == b.upload_id && a.target == b.target && a.points == b.points
}

pub fn device_embeds_changed(canvas: &Canvas, before: &Canvas) -> bool {
    canvas
        .items
        .iter()
        .filter(|item| owner_only(item))
        .any(|item| !before.items.iter().any(|old| old.id == item.id && same_content(old, item)))
}

pub fn locked_items_changed(canvas: &Canvas, before: &Canvas) -> bool {
    before.items.iter().filter(|old| old.locked).any(|old| !canvas.items.iter().any(|item| item == old))
}

pub fn credit_guest_edits(canvas: &mut Canvas, before: &Canvas) {
    for item in &mut canvas.items {
        if before.items.iter().any(|old| old.id == item.id && !same_content(old, item)) {
            item.by = "person".into();
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Presence {
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub item: Option<String>,
    #[serde(default)]
    pub leaving: bool,
    #[serde(default)]
    pub tab: Option<String>,
    #[serde(default)]
    pub here: bool,
}

pub fn clean_tab(tab: Option<&str>) -> Result<Option<String>> {
    match tab {
        None => Ok(None),
        Some(tab) if (1..=40).contains(&tab.len()) && tab.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') => Ok(Some(tab.to_string())),
        Some(_) => bail!("tab is 1 to 40 letters, digits or dashes"),
    }
}

impl Presence {
    pub fn checked(self) -> Result<Presence> {
        let tab = clean_tab(self.tab.as_deref())?;
        if self.leaving {
            return Ok(Presence { leaving: true, tab, ..Default::default() });
        }
        if self.here && self.x.is_none() && self.y.is_none() {
            return Ok(Presence { here: true, tab, ..Default::default() });
        }
        let (Some(x), Some(y)) = (self.x, self.y) else { bail!("presence needs x and y, or leaving") };
        if !x.is_finite() || !y.is_finite() || x.abs() > MAX_COORD || y.abs() > MAX_COORD {
            bail!("x and y must be board positions");
        }
        let item = match self.item.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
            Some(item) => Some(clean_id(item)?),
            None => None,
        };
        Ok(Presence { x: Some(x.round()), y: Some(y.round()), item, leaving: false, tab, here: self.here })
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Mark {
    pub id: Uuid,
    pub report_id: Uuid,
    pub item_id: Option<String>,
    pub x: f64,
    pub y: f64,
    pub kind: String,
    pub body: String,
    pub status: String,
    pub reply: Option<String>,
    pub author_user_id: Option<Uuid>,
    pub resolved_by_agent_id: Option<Uuid>,
    pub resolved_by_user_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewMark {
    pub item_id: Option<String>,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub kind: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct CanvasHit {
    pub id: Uuid,
    pub title: String,
    pub folder: String,
    pub updated_at: DateTime<Utc>,
    pub items: Value,
}

pub fn item_hits_sql(pattern: &str) -> String {
    format!(
        "COALESCE((SELECT jsonb_agg(jsonb_build_object('id', found.i->>'id', 'kind', found.i->>'kind',
             'label', left(regexp_replace(COALESCE(found.i->>'caption', found.i->>'text', found.i->>'target', found.i->>'command', found.card, CASE WHEN found.i ? 'embed' THEN 'live ' || (found.i->'embed'->>'kind') END, 'ui card'), '\\s+', ' ', 'g'), 160)))
           FROM (SELECT x.i, x.card FROM (
                   SELECT value AS i,
                          CASE WHEN value->>'kind' = 'ui' THEN (SELECT string_agg(s #>> '{{}}', ' ') FROM jsonb_path_query(value->'spec', '{UI_TEXT_PATH}', '{{}}', true) s) END AS card
                   FROM jsonb_array_elements(CASE WHEN r.kind = 'canvas' AND jsonb_typeof(r.canvas->'items') = 'array' THEN r.canvas->'items' ELSE '[]'::jsonb END)) x
                 WHERE x.i->>'kind' <> 'ink'
                   AND concat_ws(' ', x.i->>'text', x.i->>'caption', x.i->>'target', x.i->>'command', x.card, x.i->'embed'->>'kind', x.i->'embed'->>'target') ILIKE {pattern}
                 LIMIT 3) found), '[]'::jsonb)"
    )
}

const UI_TEXT_PATH: &str = "strict $.elements.*.props.** ? (@.type() == \"string\")";

pub fn new_id(prefix: char) -> String {
    format!("{prefix}{}", &Uuid::new_v4().simple().to_string()[..8])
}

fn clean_id(raw: &str) -> Result<String> {
    let id = raw.trim();
    if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("item and arrow ids are 1 to 40 letters, digits, - or _");
    }
    Ok(id.to_string())
}

fn default_size(kind: &str) -> (f64, f64) {
    match kind {
        "image" => (320.0, 240.0),
        "video" => (360.0, 240.0),
        "model" => (320.0, 320.0),
        "sticky" => (220.0, 200.0),
        "ref" => (320.0, 150.0),
        "run" => (380.0, 150.0),
        "frame" => (720.0, 420.0),
        "ui" => (360.0, 280.0),
        _ => (320.0, 200.0),
    }
}

fn text_field(value: Option<String>, max: usize, what: &str) -> Result<Option<String>> {
    let Some(v) = value else { return Ok(None) };
    let v = v.replace('\u{2014}', " - ");
    if v.chars().count() > max {
        bail!("{what} is at most {max} characters");
    }
    Ok(if v.trim().is_empty() { None } else { Some(v) })
}

pub fn ref_ok(target: &str) -> bool {
    let Some((kind, id)) = target.split_once(':') else { return false };
    REF_KINDS.contains(&kind) && (3..=80).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Canvas {
    pub fn parse(value: Option<&Value>) -> Result<Canvas> {
        match value {
            None | Some(Value::Null) => Ok(Canvas::default()),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| anyhow!("unreadable workspace: {e}")),
        }
    }

    pub fn from_raw(value: &Value, by: &str) -> Result<Canvas> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            items: Vec<ItemInput>,
            #[serde(default)]
            edges: Vec<EdgeInput>,
        }
        let raw: Raw = serde_json::from_value(value.clone()).map_err(|e| anyhow!("unreadable workspace: {e}"))?;
        if raw.items.len() > MAX_ITEMS {
            bail!("a workspace holds at most {MAX_ITEMS} items; start another workspace and link them");
        }
        let mut taken: HashSet<String> = raw.items.iter().filter_map(|i| i.id.as_deref().map(|id| id.trim().to_string())).collect();
        let items: Vec<ItemInput> = raw
            .items
            .into_iter()
            .map(|mut input| {
                if input.id.is_none() {
                    input.id = Some(loop {
                        let id = new_id('i');
                        if taken.insert(id.clone()) {
                            break id;
                        }
                    });
                }
                input.by = None;
                if let (Some(points), Some(x), Some(y)) = (input.points.as_mut(), input.x, input.y) {
                    points.iter_mut().for_each(|p| *p = [p[0] + x, p[1] + y]);
                }
                input
            })
            .collect();
        let order: HashMap<String, usize> = items.iter().enumerate().filter_map(|(n, i)| i.id.as_deref().map(|id| (id.trim().to_string(), n))).collect();
        let mut canvas = Canvas::default();
        canvas.apply_ops(vec![Op::Add { items, edges: raw.edges }], by)?;
        canvas.items.sort_by_key(|i| order.get(&i.id).copied().unwrap_or(usize::MAX));
        canvas.validate()?;
        Ok(canvas)
    }

    pub fn near_item(&self, sticky: Option<&str>, at: (f64, f64)) -> Option<String> {
        let area = match sticky {
            Some(id) => {
                let host = self.items.iter().find(|i| i.id == id)?;
                if host.kind != "sticky" {
                    return Some(host.id.clone());
                }
                (host.x, host.y, host.x + host.w, host.y + host.h)
            }
            None => (at.0, at.1, at.0, at.1),
        };
        let under = |i: &Item, (x0, y0, x1, y1): (f64, f64, f64, f64)| i.x <= x1 && x0 <= i.x + i.w && i.y <= y1 && y0 <= i.y + i.h;
        let tests = [(area.0, area.1, area.0, area.1), area];
        tests.iter().flat_map(|&zone| [false, true].map(move |frames| (zone, frames))).find_map(|(zone, frames)| {
            self.items
                .iter()
                .rev()
                .filter(|i| Some(i.id.as_str()) != sticky && !matches!(i.kind.as_str(), "sticky" | "ink") && (i.kind == "frame") == frames)
                .find(|i| under(i, zone))
                .map(|i| i.id.clone())
        })
    }

    pub fn sticky_of<'a>(&self, item: Option<&'a str>) -> Option<&'a str> {
        item.filter(|id| self.items.iter().any(|i| i.id == *id && i.kind == "sticky"))
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({ "items": [], "edges": [] }))
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        self.items.iter().fold(None, |acc, i| {
            let (x0, y0, x1, y1) = acc.unwrap_or((i.x, i.y, i.x + i.w, i.y + i.h));
            Some((x0.min(i.x), y0.min(i.y), x1.max(i.x + i.w), y1.max(i.y + i.h)))
        })
    }

    pub fn upload_ids(&self) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = self.items.iter().filter_map(|i| i.upload_id).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    pub fn item_line(&self, id: &str) -> Option<String> {
        let item = self.items.iter().find(|i| i.id == id)?;
        let spec = item.spec.as_ref().map(spec_text).or_else(|| item.embed.as_ref().map(|e| embed_line(e, &HashMap::new())));
        let label = item.caption.as_deref().or(item.text.as_deref()).or(item.target.as_deref()).or(item.command.as_deref()).or(spec.as_deref()).unwrap_or("");
        let label: String = label.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
        Some(if label.is_empty() { format!("{} {}", item.kind, item.id) } else { format!("{} {}: {label}", item.kind, item.id) })
    }

    fn fill(&self, input: ItemInput, by: &str, taken: &mut HashSet<String>) -> Result<Item> {
        let kind = input.kind.as_deref().map(str::trim).unwrap_or("").to_lowercase();
        if !KINDS.contains(&kind.as_str()) {
            bail!("kind is one of {}", KINDS.join(", "));
        }
        let id = match input.id.as_deref() {
            Some(raw) => clean_id(raw)?,
            None => loop {
                let id = new_id('i');
                if !taken.contains(&id) {
                    break id;
                }
            },
        };
        if !taken.insert(id.clone()) {
            bail!("item id {id} is already in the workspace");
        }
        let (w, h) = match input.embed.as_ref().and_then(|e| embed_kind(&e.kind.trim().to_lowercase())) {
            Some(embed) if kind == "embed" => embed.size,
            _ => default_size(&kind),
        };
        let by = match (by, input.by.as_deref()) {
            ("person", Some("agent")) => "agent",
            _ => by,
        };
        let mut item = Item {
            id,
            kind,
            x: f64::NAN,
            y: f64::NAN,
            w: input.w.unwrap_or(w),
            h: input.h.unwrap_or(h),
            text: None,
            caption: None,
            upload_id: None,
            target: None,
            command: None,
            color: None,
            locked: false,
            points: None,
            spec: None,
            embed: None,
            by: by.to_string(),
        };
        apply(&mut item, input)?;
        Ok(item)
    }

    pub fn apply_ops(&mut self, ops: Vec<Op>, by: &str) -> Result<Vec<String>> {
        let mut added = Vec::new();
        for op in ops {
            match op {
                Op::Add { items, edges } => {
                    let mut taken: HashSet<String> = self.items.iter().map(|i| i.id.clone()).collect();
                    let filled = items.into_iter().map(|input| self.fill(input, by, &mut taken)).collect::<Result<Vec<_>>>()?;
                    let (placed, loose): (Vec<Item>, Vec<Item>) = filled.into_iter().partition(|i| !i.x.is_nan() && !i.y.is_nan());
                    added.extend(placed.iter().map(|i| i.id.clone()));
                    self.items.extend(placed);
                    let origin = self.bounds().map(|(x0, _, _, y1)| (x0, y1 + GAP * 2.0)).unwrap_or((0.0, 0.0));
                    let mut cursor = origin.0;
                    for mut item in loose {
                        item.x = if item.x.is_nan() { cursor } else { item.x };
                        item.y = if item.y.is_nan() { origin.1 } else { item.y };
                        cursor = item.x + item.w + GAP;
                        added.push(item.id.clone());
                        self.items.push(item);
                    }
                    self.connect(edges)?;
                }
                Op::Update { items } => {
                    for input in items {
                        let id = input.id.as_deref().ok_or_else(|| anyhow!("update needs the id of each item"))?.trim().to_string();
                        let at = self.index(&id).ok_or_else(|| anyhow!("no item {id} in this workspace"))?;
                        if input.kind.as_deref().is_some_and(|k| k != self.items[at].kind) {
                            bail!("an item keeps its kind; remove it and add a new one instead");
                        }
                        apply(&mut self.items[at], input)?;
                    }
                }
                Op::Remove { ids } => {
                    let gone: HashSet<String> = ids.iter().map(|s| s.trim().to_string()).collect();
                    self.items.retain(|i| !gone.contains(&i.id));
                    self.edges.retain(|e| !gone.contains(&e.from) && !gone.contains(&e.to));
                }
                Op::Connect { edges } => self.connect(edges)?,
                Op::Disconnect { ids } => {
                    let gone: HashSet<String> = ids.iter().map(|s| s.trim().to_string()).collect();
                    self.edges.retain(|e| !gone.contains(&e.id));
                }
                Op::Layout { ids, mode, gap, columns, x, y } => self.layout(&ids, &mode, gap.unwrap_or(GAP), columns, x, y)?,
            }
        }
        Ok(added)
    }

    fn connect(&mut self, edges: Vec<EdgeInput>) -> Result<()> {
        let mut taken: HashSet<String> = self.edges.iter().map(|e| e.id.clone()).collect();
        for input in edges {
            let (from, to) = (input.from.trim().to_string(), input.to.trim().to_string());
            if self.index(&from).is_none() || self.index(&to).is_none() {
                bail!("arrows connect items that are in the workspace ({from} to {to})");
            }
            if from == to {
                bail!("an arrow needs two different items");
            }
            let label = text_field(input.label, MAX_LABEL, "an arrow label")?;
            if let Some(existing) = self.edges.iter_mut().find(|e| e.from == from && e.to == to) {
                existing.label = label;
                continue;
            }
            let id = match input.id.as_deref() {
                Some(raw) => clean_id(raw)?,
                None => loop {
                    let id = new_id('e');
                    if !taken.contains(&id) {
                        break id;
                    }
                },
            };
            if !taken.insert(id.clone()) {
                bail!("arrow id {id} is already used");
            }
            self.edges.push(Edge { id, from, to, label });
        }
        Ok(())
    }

    fn layout(&mut self, ids: &[String], mode: &str, gap: f64, columns: Option<usize>, x: Option<f64>, y: Option<f64>) -> Result<()> {
        if !LAYOUTS.contains(&mode) {
            bail!("layout mode is row, grid or flow");
        }
        let mut order = Vec::new();
        for id in ids {
            let at = self.index(id.trim()).ok_or_else(|| anyhow!("no item {} in this workspace", id.trim()))?;
            if !order.contains(&at) {
                order.push(at);
            }
        }
        if order.is_empty() {
            bail!("layout needs the ids of the items to arrange");
        }
        let gap = gap.clamp(0.0, 1000.0);
        let x0 = x.unwrap_or_else(|| order.iter().map(|&i| self.items[i].x).fold(f64::INFINITY, f64::min));
        let y0 = y.unwrap_or_else(|| order.iter().map(|&i| self.items[i].y).fold(f64::INFINITY, f64::min));
        let cols = match mode {
            "grid" => columns.unwrap_or_else(|| (order.len() as f64).sqrt().ceil() as usize).clamp(1, 50),
            _ => order.len(),
        };
        let width = order.iter().map(|&i| self.items[i].w).fold(0.0, f64::max);
        let mut cursor_y = y0;
        for row in order.chunks(cols) {
            let mut cursor_x = x0;
            let height = row.iter().map(|&i| self.items[i].h).fold(0.0, f64::max);
            for &i in row {
                self.items[i].x = cursor_x;
                self.items[i].y = cursor_y;
                cursor_x += if mode == "grid" { width } else { self.items[i].w } + gap;
            }
            cursor_y += height + gap;
        }
        if mode == "flow" {
            let pairs: Vec<EdgeInput> = order
                .windows(2)
                .map(|w| EdgeInput { id: None, from: self.items[w[0]].id.clone(), to: self.items[w[1]].id.clone(), label: None })
                .filter(|e| !self.edges.iter().any(|x| x.from == e.from && x.to == e.to))
                .collect();
            self.connect(pairs)?;
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if self.items.len() > MAX_ITEMS {
            bail!("a workspace holds at most {MAX_ITEMS} items; start another workspace and link them");
        }
        if self.edges.len() > MAX_EDGES {
            bail!("a workspace holds at most {MAX_EDGES} arrows");
        }
        let mut ids = HashSet::new();
        for item in &self.items {
            clean_id(&item.id)?;
            if !ids.insert(item.id.as_str()) {
                bail!("item id {} is used twice", item.id);
            }
            if !KINDS.contains(&item.kind.as_str()) {
                bail!("kind is one of {}", KINDS.join(", "));
            }
            for v in [item.x, item.y] {
                if !v.is_finite() || v.abs() > MAX_COORD {
                    bail!("item {} is placed outside the workspace", item.id);
                }
            }
            for v in [item.w, item.h] {
                if !v.is_finite() || !(MIN_SIZE..=MAX_SIZE).contains(&v) {
                    bail!("item sizes are {MIN_SIZE} to {MAX_SIZE} wide and high");
                }
            }
            let need = |ok: bool, what: &str| if ok { Ok(()) } else { Err(anyhow!("{} item {} needs {what}", item.kind, item.id)) };
            match item.kind.as_str() {
                "image" | "video" | "model" => need(item.upload_id.is_some(), "an upload_id (or a file from a task session)")?,
                "note" | "sticky" => need(item.text.is_some(), "text")?,
                "ref" => need(item.target.as_deref().is_some_and(ref_ok), "a target like quest:<id>, report:<id> or msg:<id>")?,
                "run" => need(item.command.is_some(), "a command")?,
                "ink" => need(item.points.as_ref().is_some_and(|p| p.len() >= 2), "at least two points")?,
                "ui" => need(item.spec.is_some(), "a spec (the same json-render spec as show_ui)")?,
                "embed" => {
                    let embed = item.embed.as_ref().ok_or_else(|| anyhow!("embed item {} needs an embed like {{\"kind\": \"quest\", \"target\": \"<quest id>\"}}", item.id))?;
                    if let Some(problem) = embed_problem(embed) {
                        bail!("embed item {}: {problem}", item.id);
                    }
                }
                _ => {}
            }
            if item.embed.is_some() && item.kind != "embed" {
                bail!("only embed items carry an embed; {} is a {}", item.id, item.kind);
            }
            if item.color.as_deref().is_some_and(|c| !COLORS.contains(&c)) {
                bail!("color is one of {}", COLORS.join(", "));
            }
        }
        for edge in &self.edges {
            if !ids.contains(edge.from.as_str()) || !ids.contains(edge.to.as_str()) {
                bail!("arrow {} points at an item that is not in the workspace", edge.id);
            }
        }
        if serde_json::to_vec(self)?.len() > MAX_BYTES {
            bail!("this workspace is too large; start another workspace and link them");
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        let mut items: Vec<&Item> = self.items.iter().collect();
        items.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap_or(std::cmp::Ordering::Equal));
        let mut out = vec![format!("Workspace with {} items and {} arrows.", self.items.len(), self.edges.len())];
        for item in items {
            let caption = item.caption.as_deref().unwrap_or("").trim();
            let line = match item.kind.as_str() {
                "frame" => format!("## {}", if caption.is_empty() { "Frame" } else { caption }),
                "note" => item.text.clone().unwrap_or_default(),
                "sticky" => format!("> {}", item.text.as_deref().unwrap_or("").replace('\n', "\n> ")),
                "image" => format!("![{}](/api/world/uploads/{})", caption.replace(['[', ']'], ""), item.upload_id.unwrap_or_default()),
                "video" | "model" => format!(
                    "[{}](/api/world/uploads/{})",
                    if caption.is_empty() { if item.kind == "video" { "Video" } else { "3D model" } } else { caption },
                    item.upload_id.unwrap_or_default()
                ),
                "ref" => item.target.clone().unwrap_or_default(),
                "run" => format!("```bash\n{}\n```", item.command.as_deref().unwrap_or("")),
                "ui" => format!("```ui\n{}\n```", item.spec.as_ref().map(Value::to_string).unwrap_or_default()),
                "embed" => match item.embed.as_ref() {
                    Some(e) if e.kind == "quest" => format!("quest:{}", e.target),
                    Some(e) if e.kind == "web" => format!("Live web browser: {}", e.target),
                    Some(e) => match e.quest() {
                        Some(quest) => format!("Live {} for quest:{quest}", e.kind),
                        None => format!("Live {}", e.kind),
                    },
                    None => continue,
                },
                _ => continue,
            };
            out.push(line);
            if !caption.is_empty() && matches!(item.kind.as_str(), "note" | "ref" | "run" | "ui" | "embed") {
                out.push(format!("_{caption}_"));
            }
        }
        out.join("\n\n")
    }

    pub fn targets(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .items
            .iter()
            .filter_map(|i| i.target.clone().or_else(|| i.embed.as_ref().and_then(Embed::quest).map(|q| format!("quest:{q}"))))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn reading_order(&self) -> Vec<&Item> {
        let mut items: Vec<&Item> = self.items.iter().filter(|i| i.kind != "ink").collect();
        items.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap_or(std::cmp::Ordering::Equal));
        items
    }

    pub fn describe_item(&self, id: &str, resolved: &HashMap<String, String>, cap: usize) -> Option<String> {
        let item = self.items.iter().find(|i| i.id == id)?;
        let flat = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let caption = item.caption.as_deref().map(flat).filter(|c| !c.is_empty());
        let body = match item.kind.as_str() {
            "note" | "sticky" => item.text.as_deref().map(flat),
            "ref" => item.target.as_deref().map(|t| resolved.get(t).map(|r| format!("{r} ({t})")).unwrap_or_else(|| t.to_string())),
            "run" => item.command.as_deref().map(|c| format!("runs `{}`", flat(c))),
            "ui" => item.spec.as_ref().map(spec_text),
            "image" | "video" | "model" => item.upload_id.map(|u| format!("/api/world/uploads/{u}")),
            "embed" => item.embed.as_ref().map(|e| embed_line(e, resolved)),
            _ => None,
        };
        let text = match (caption, body) {
            (Some(c), Some(b)) if item.kind == "frame" || matches!(item.kind.as_str(), "image" | "video" | "model") => format!("{c}, {b}"),
            (Some(c), Some(b)) => format!("{b} (caption: {c})"),
            (Some(c), None) => c,
            (None, Some(b)) => b,
            (None, None) => String::new(),
        };
        let text: String = text.chars().take(cap).collect();
        let mut line = format!("{} {}", item.kind, item.id);
        if !text.is_empty() {
            line.push_str(": ");
            line.push_str(&text);
        }
        if item.locked {
            line.push_str(" (locked)");
        }
        Some(line)
    }

    pub fn digest(&self, title: &str, report: Uuid, resolved: &HashMap<String, String>, max: usize) -> String {
        let mut out = format!("Workspace \"{title}\" (report:{report}) with {} items and {} arrows.", self.items.len(), self.edges.len());
        let order = self.reading_order();
        for (n, item) in order.iter().enumerate() {
            let line = self.describe_item(&item.id, resolved, 600).unwrap_or_default();
            let line = if item.kind == "frame" { format!("\n## {}", line) } else { format!("\n- {line}") };
            if out.chars().count() + line.chars().count() > max.saturating_sub(60) {
                out.push_str(&format!("\n... and {} more items", order.len() - n));
                return out;
            }
            out.push_str(&line);
        }
        for e in &self.edges {
            let line = format!("\n- arrow {} -> {}{}", e.from, e.to, e.label.as_deref().map(|l| format!(" \"{l}\"")).unwrap_or_default());
            if out.chars().count() + line.chars().count() > max {
                break;
            }
            out.push_str(&line);
        }
        out
    }

    pub fn outline(&self) -> String {
        let mut out = Vec::new();
        for item in &self.items {
            let mut line = format!("- {} {} at ({:.0}, {:.0}) size {:.0}x{:.0}", item.kind, item.id, item.x, item.y, item.w, item.h);
            if let Some(u) = item.upload_id {
                line.push_str(&format!(" upload {u}"));
            }
            if let Some(t) = &item.target {
                line.push_str(&format!(" -> {t}"));
            }
            if let Some(e) = &item.embed {
                line.push_str(&format!(" embed {} -> {}", e.kind, e.target));
            }
            if let Some(c) = &item.caption {
                line.push_str(&format!(" caption \"{}\"", c.chars().take(120).collect::<String>()));
            }
            if let Some(t) = item.text.clone().or(item.command.clone()).or(item.spec.as_ref().map(spec_text)) {
                line.push_str(&format!(": {}", t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect::<String>()));
            }
            if item.locked {
                line.push_str(" (locked)");
            }
            if item.by == "person" {
                line.push_str(" (added by your person)");
            }
            out.push(line);
        }
        for e in &self.edges {
            out.push(format!("- arrow {} {} -> {}{}", e.id, e.from, e.to, e.label.as_deref().map(|l| format!(" \"{l}\"")).unwrap_or_default()));
        }
        out.join("\n")
    }
}

pub fn spec_text(spec: &Value) -> String {
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_string()),
            Value::Array(list) => list.iter().for_each(|v| walk(v, out)),
            Value::Object(map) => map.iter().filter(|(k, _)| !matches!(k.as_str(), "type" | "children" | "on" | "action" | "kind" | "variant" | "tone")).for_each(|(_, v)| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Some(elements) = spec.get("elements").and_then(Value::as_object) {
        for el in elements.values() {
            let kind = el.get("type").and_then(Value::as_str).unwrap_or("");
            let mut words = Vec::new();
            if let Some(props) = el.get("props") {
                walk(props, &mut words);
            }
            if !words.is_empty() {
                out.push(format!("{kind} {}", words.join(" ")));
            }
        }
    }
    let text = out.join("; ");
    if text.is_empty() { "ui card".into() } else { text.chars().take(1200).collect() }
}

pub fn quote_source(source: &str) -> Option<(&str, Option<&str>)> {
    let rest = source.strip_prefix("report:")?;
    let (id, item) = match rest.split_once('#') {
        Some((id, item)) => (id, Some(item)),
        None => (rest, None),
    };
    let id_ok = (6..=36).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    let item_ok = item.is_none_or(|i| {
        let parts: Vec<&str> = i.split('+').collect();
        parts.len() <= MAX_QUOTED_ITEMS && parts.iter().all(|p| clean_id(p).is_ok_and(|c| c == *p))
    });
    (id_ok && item_ok).then_some((id, item))
}

fn apply(item: &mut Item, input: ItemInput) -> Result<()> {
    if let Some(v) = input.x {
        item.x = v;
    }
    if let Some(v) = input.y {
        item.y = v;
    }
    if let Some(v) = input.w {
        item.w = v;
    }
    if let Some(v) = input.h {
        item.h = v;
    }
    if input.text.is_some() {
        item.text = text_field(input.text, MAX_TEXT, "text")?;
    }
    if input.caption.is_some() {
        item.caption = text_field(input.caption, MAX_LABEL * 2, "a caption")?;
    }
    if input.upload_id.is_some() {
        item.upload_id = input.upload_id;
    }
    if let Some(t) = input.target {
        item.target = Some(t.trim().to_string()).filter(|t| !t.is_empty());
    }
    if input.command.is_some() {
        item.command = text_field(input.command, MAX_COMMAND, "a command")?.map(|c| c.trim().to_string());
    }
    if let Some(c) = input.color {
        item.color = Some(c.trim().to_lowercase()).filter(|c| !c.is_empty());
    }
    if let Some(l) = input.locked {
        item.locked = l;
    }
    if let Some(spec) = input.spec {
        item.spec = Some(crate::ui_cards::normalize(&spec).map_err(|e| anyhow!("ui item: {e}"))?);
    }
    if let Some(embed) = input.embed {
        let kind = embed.kind.trim().to_lowercase();
        let target = if kind == "web" {
            web_target(&embed.target).unwrap_or_else(|| embed.target.trim().to_string())
        } else {
            embed.target.trim().to_string()
        };
        let embed = Embed { kind, target };
        if let Some(problem) = embed_problem(&embed) {
            bail!("{problem}");
        }
        item.embed = Some(embed);
    }
    if let Some(points) = input.points {
        if points.len() > MAX_INK_POINTS {
            bail!("a pen stroke has at most {MAX_INK_POINTS} points");
        }
        if points.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
            bail!("pen points are numbers");
        }
        let (x0, y0) = points.iter().fold((f64::INFINITY, f64::INFINITY), |(x, y), p| (x.min(p[0]), y.min(p[1])));
        let (x1, y1) = points.iter().fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |(x, y), p| (x.max(p[0]), y.max(p[1])));
        let pad = 8.0;
        item.x = x0 - pad;
        item.y = y0 - pad;
        item.w = (x1 - x0 + pad * 2.0).clamp(MIN_SIZE, MAX_SIZE);
        item.h = (y1 - y0 + pad * 2.0).clamp(MIN_SIZE, MAX_SIZE);
        item.points = Some(points.iter().map(|p| [((p[0] - item.x) * 10.0).round() / 10.0, ((p[1] - item.y) * 10.0).round() / 10.0]).collect());
    }
    Ok(())
}

pub fn parse_ops(value: &Value) -> Result<Vec<Op>> {
    let list = match value {
        Value::Array(_) => value.clone(),
        Value::Object(_) => Value::Array(vec![value.clone()]),
        _ => bail!("ops is a list of changes"),
    };
    serde_json::from_value(list).map_err(|e| anyhow!("could not read the workspace change: {e}"))
}

fn mime_fits(kind: &str, mime: &str) -> bool {
    match kind {
        "image" => crate::media::IMAGE_TYPES.contains(&mime),
        "video" => crate::media::VIDEO_TYPES.contains(&mime),
        "model" => mime == MODEL_MIME,
        _ => true,
    }
}

#[derive(Debug, FromRow)]
pub struct CanvasPresenceTarget {
    pub id: Uuid,
    pub owner_user_id: Uuid,
    pub org_id: Option<Uuid>,
    pub visibility: String,
    pub kind: String,
    pub name: String,
    pub image: Option<String>,
    pub members: Vec<Uuid>,
    pub member: bool,
}

impl CanvasPresenceTarget {
    pub fn can_read(&self, viewer: Uuid, role: Role, org: Uuid) -> bool {
        self.org_id == Some(org) && (self.owner_user_id == viewer || self.visibility == "public" || role == Role::Admin || self.member)
    }
}

async fn canvas_presence_target_on<C>(conn: &mut C, report: Uuid, user: Uuid) -> Result<Option<CanvasPresenceTarget>>
where
    for<'c> &'c mut C: sqlx::PgExecutor<'c>,
{
    Ok(sqlx::query_as::<_, CanvasPresenceTarget>(
        "SELECT r.id, r.owner_user_id, r.org_id, r.visibility, r.kind, COALESCE(u.name, u.email) AS name, u.image,
                ARRAY(SELECT wm.user_id FROM world_report_members wm WHERE wm.report_id = r.id ORDER BY wm.created_at, wm.user_id) AS members,
                EXISTS(SELECT 1 FROM world_report_members wm WHERE wm.report_id = r.id AND wm.user_id = $2 AND wm.role IN ('view', 'edit')) AS member
         FROM world_reports r JOIN users u ON u.id = $2 WHERE r.id = $1",
    )
    .bind(report)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasPresencePayload {
    pub report_id: Uuid,
    pub org_id: Option<Uuid>,
    pub owner_user_id: Uuid,
    pub visibility: String,
    pub user_id: Uuid,
    pub name: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub item_id: Option<String>,
    pub leaving: bool,
    pub tab: Option<String>,
    pub here: bool,
    pub members: Vec<Uuid>,
    pub quiet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}
async fn send_canvas_presence_on<C>(conn: &mut C, target: &CanvasPresenceTarget, user: Uuid, presence: Presence) -> Result<()>
where
    for<'c> &'c mut C: sqlx::PgExecutor<'c>,
{
    let mut event = presence_event(target, user, &presence);
    event.payload["image"] = json!(target.image);
    crate::signals::send(&mut *conn, event, target.org_id).await
}

pub async fn canvas_presence_on<C>(conn: &mut C, report: &Report, user: Uuid, presence: Presence) -> Result<()>
where
    for<'c> &'c mut C: sqlx::PgExecutor<'c>,
{
    let target = canvas_presence_target_on(&mut *conn, report.id, user).await?.ok_or_else(|| anyhow!("workspace not found"))?;
    send_canvas_presence_on(&mut *conn, &target, user, presence).await
}

pub fn presence_payload(target: &CanvasPresenceTarget, user: Uuid, presence: &Presence) -> CanvasPresencePayload {
    CanvasPresencePayload {
        report_id: target.id,
        org_id: target.org_id,
        owner_user_id: target.owner_user_id,
        visibility: target.visibility.clone(),
        user_id: user,
        name: target.name.clone(),
        x: presence.x,
        y: presence.y,
        item_id: presence.item.clone(),
        leaving: presence.leaving,
        tab: presence.tab.clone(),
        here: presence.here,
        members: target.members.clone(),
        quiet: true,
        image: None,
    }
}

pub fn presence_event(target: &CanvasPresenceTarget, user: Uuid, presence: &Presence) -> NewEvent {
    let payload = serde_json::to_value(presence_payload(target, user, presence)).unwrap_or_else(|_| json!({}));
    NewEvent::new(PRESENCE_EVENT).actor(Some(user)).payload(payload)
}

impl WorldStore {
    pub(crate) async fn check_canvas_uploads(
        conn: &mut sqlx::PgConnection,
        uploaders: &[Uuid],
        org: Option<Uuid>,
        canvas: &Canvas,
        before: &Canvas,
    ) -> Result<()> {
        let known: HashSet<Uuid> = before.upload_ids().into_iter().collect();
        let fresh: Vec<Uuid> = canvas.upload_ids().into_iter().filter(|u| !known.contains(u)).collect();
        if fresh.is_empty() {
            return Ok(());
        }
        let found: HashMap<Uuid, String> = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT id, mime FROM world_uploads
             WHERE id = ANY($1) AND uploaded_by = ANY($2) AND org_id IS NOT DISTINCT FROM $3",
        )
        .bind(&fresh)
        .bind(uploaders)
        .bind(org)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();
        for item in &canvas.items {
            let Some(id) = item.upload_id.filter(|u| fresh.contains(u)) else { continue };
            let Some(mime) = found.get(&id) else {
                bail!("upload {id} is not one of your person's uploads in this organization");
            };
            if !mime_fits(&item.kind, mime) {
                bail!("upload {id} is {mime}, which does not fit a {} item", item.kind);
            }
        }
        Ok(())
    }

    pub(crate) async fn check_canvas_embeds(conn: &mut sqlx::PgConnection, owner: Uuid, org: Option<Uuid>, canvas: &mut Canvas, before: &Canvas) -> Result<()> {
        for item in canvas.items.iter_mut() {
            let Some(embed) = item.embed.as_mut() else { continue };
            if before.items.iter().any(|b| b.id == item.id && b.embed.as_ref() == Some(&*embed)) {
                continue;
            }
            match embed.kind.as_str() {
                "terminal" => {
                    let (raw_device, shell) = {
                        let (d, s) = terminal_target_parts(&embed.target)
                            .ok_or_else(|| anyhow!("embed item {} has an unreadable terminal target", item.id))?;
                        (d.to_string(), s.map(str::to_string))
                    };
                    let resolved = if let Ok(device) = Uuid::parse_str(&raw_device) {
                        let own: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM world_runners WHERE id = $1 AND owner_user_id = $2)")
                            .bind(device)
                            .bind(owner)
                            .fetch_one(&mut *conn)
                            .await?;
                        if !own {
                            bail!("device {device} is not one of your person's devices, so its terminal cannot go in this workspace");
                        }
                        device
                    } else {
                        let hex: String = raw_device.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
                        let found: Vec<Uuid> = sqlx::query_scalar(
                            "SELECT id FROM world_runners WHERE owner_user_id = $1 AND replace(id::text, '-', '') LIKE $2 LIMIT 2",
                        )
                        .bind(owner)
                        .bind(format!("{hex}%"))
                        .fetch_all(&mut *conn)
                        .await?;
                        match found.as_slice() {
                            [one] => *one,
                            [] => bail!("device {raw_device} is not one of your person's devices, so its terminal cannot go in this workspace"),
                            _ => bail!("device {raw_device} matches more than one of your person's devices; use more of its id"),
                        }
                    };
                    embed.target = match shell {
                        Some(s) => format!("{resolved}/{s}"),
                        None => resolved.to_string(),
                    };
                }
                "quest" => {
                    let hex: String = embed.target.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
                    let found: Vec<Uuid> = sqlx::query_scalar(
                        "SELECT t.id FROM agent_tasks t LEFT JOIN agent_profiles x ON x.id = t.assigned_agent_id
                         WHERE ($1::uuid IS NULL OR t.org_id = $1) AND (t.user_id = $2 OR x.owner_user_id = $2 OR x.visibility = 'public')
                           AND replace(t.id::text, '-', '') LIKE $3
                         LIMIT 2",
                    )
                    .bind(org)
                    .bind(owner)
                    .bind(format!("{hex}%"))
                    .fetch_all(&mut *conn)
                    .await?;
                    match found.as_slice() {
                        [one] => embed.target = one.to_string(),
                        [] => bail!("no quest {} that your person can see", embed.target),
                        _ => bail!("quest {} matches more than one quest; use more of its id", embed.target),
                    }
                }
                "browser" => {
                    let (agent, quest) = browser_target(&embed.target).ok_or_else(|| anyhow!("embed item {} has an unreadable browser target", item.id))?;
                    let own: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM agent_profiles WHERE id = $1 AND owner_user_id = $2)")
                        .bind(agent)
                        .bind(owner)
                        .fetch_one(&mut *conn)
                        .await?;
                    if !own {
                        bail!("agent {agent} is not one of your person's agents, so its browser cannot go in this workspace");
                    }
                    let Some(quest) = quest else {
                        embed.target = agent.to_string();
                        continue;
                    };
                    let hex: String = quest.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
                    let found: Vec<(Uuid, String)> = sqlx::query_as(
                        "SELECT id, title FROM agent_tasks WHERE assigned_agent_id = $1 AND replace(id::text, '-', '') LIKE $2 LIMIT 2",
                    )
                    .bind(agent)
                    .bind(format!("{hex}%"))
                    .fetch_all(&mut *conn)
                    .await?;
                    match found.as_slice() {
                        [(id, title)] => {
                            embed.target = format!("{agent}/{id}");
                            if item.caption.as_deref().is_none_or(|c| c.trim().is_empty()) {
                                item.caption = Some(title.chars().take(400).collect());
                            }
                        }
                        [] => bail!("agent {agent} does not work on quest {quest}, so its browser for that quest cannot go in this workspace"),
                        _ => bail!("quest {quest} matches more than one of that agent's quests; use more of its id"),
                    }
                }
                "web" => {
                    let normalized = web_target(&embed.target).ok_or_else(|| anyhow!("embed item {} needs an http:// or https:// web address", item.id))?;
                    if item.caption.as_deref().is_none_or(|c| c.trim().is_empty()) {
                        if let Ok(parsed) = url::Url::parse(&normalized) {
                            if let Some(host) = parsed.host_str().map(|h| h.trim_start_matches("www.")).filter(|h| !h.is_empty()) {
                                item.caption = Some(host.chars().take(400).collect());
                            }
                        }
                    }
                    embed.target = normalized;
                }
                other => bail!("an embed is a {}, not {other}", placeable_embeds().join(" or ")),
            }
        }
        Ok(())
    }

    pub async fn create_canvas(&self, new: crate::reports::NewReport, canvas: Canvas) -> Result<Report> {
        self.create_canvas_with(new, canvas, None).await
    }

    pub async fn create_canvas_idempotent(&self, new: crate::reports::NewReport, canvas: Canvas, request_id: Uuid) -> Result<Report> {
        canvas.validate()?;
        self.insert_canvas_idempotent(new, &canvas, request_id).await
    }

    pub(crate) async fn create_canvas_with(&self, mut new: crate::reports::NewReport, canvas: Canvas, practice: Option<&Value>) -> Result<Report> {
        canvas.validate()?;
        new.body = canvas.summary();
        self.insert_report(new, Some(&canvas), practice).await
    }

    pub async fn change_canvas(&self, id: Uuid, by: ReportActor, ops: Vec<Op>) -> Result<Option<(Report, Vec<String>)>> {
        let reshapes = ops.iter().any(Op::reshapes);
        let mut tx = self.pool().begin().await?;
        let Some(current) = sqlx::query_as::<_, Report>("SELECT * FROM world_reports WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *tx).await? else {
            return Ok(None);
        };
        if current.kind != "canvas" {
            bail!("\"{}\" is a written report, not a workspace", current.title);
        }
        let before = Canvas::parse(current.canvas.as_ref())?;
        let mut canvas = before.clone();
        let planned = matches!(by, ReportActor::Agent(_)).then(|| ops.clone());
        let added = canvas.apply_ops(ops, if matches!(by, ReportActor::User(_)) { "person" } else { "agent" })?;
        canvas.validate()?;
        if canvas == before {
            tx.rollback().await?;
            return Ok(Some((current, added)));
        }
        let guest = by.user().filter(|user| *user != current.owner_user_id);
        if guest.is_some() {
            if device_embeds_changed(&canvas, &before) {
                bail!("{OWNER_ONLY_EMBEDS}");
            }
            if locked_items_changed(&canvas, &before) {
                bail!("{OWNER_LOCKED}");
            }
            credit_guest_edits(&mut canvas, &before);
        }
        let uploaders: Vec<Uuid> = std::iter::once(current.owner_user_id).chain(guest).collect();
        Self::check_canvas_uploads(&mut tx, &uploaders, current.org_id, &canvas, &before).await?;
        Self::check_canvas_embeds(&mut tx, current.owner_user_id, current.org_id, &mut canvas, &before).await?;
        let body = canvas.summary();
        let links = self.resolve_report_links(&mut *tx, current.owner_user_id, current.org_id, &body, Some(id)).await?;
        let value = canvas.to_value();
        let (revision, merged) = self
            .record_revision(&mut tx, &current, by, (&current.title, &body, &current.folder, &current.tags), Some(&value))
            .await?;
        let report = sqlx::query_as::<_, Report>(
            "UPDATE world_reports SET canvas = $2, body = $3, links = $4, revision = $5, updated_at = GREATEST(clock_timestamp(), updated_at + interval '1 microsecond') WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(&value)
        .bind(&body)
        .bind(&links)
        .bind(revision)
        .fetch_one(&mut *tx)
        .await?;
        let activity = planned.and_then(|ops| activity_of(&ops, &before, &added));
        Self::report_event_in(
            &mut tx,
            "report.updated",
            &report,
            by,
            merged || !reshapes,
            ReportEventOptions { activity: activity.as_ref(), canvas_change: true },
        )
        .await?;
        tx.commit().await?;
        Ok(Some((report, added)))
    }

    pub async fn canvas_presence_target(&self, report: Uuid, user: Uuid) -> Result<Option<CanvasPresenceTarget>> {
        let mut conn = self.pool().acquire().await?;
        canvas_presence_target_on(&mut *conn, report, user).await
    }

    pub async fn canvas_presence(&self, target: &CanvasPresenceTarget, user: Uuid, presence: Presence) -> Result<()> {
        let mut conn = self.pool().acquire().await?;
        send_canvas_presence_on(&mut *conn, target, user, presence).await
    }

    pub async fn describe_refs(&self, viewer: Uuid, org: Uuid, targets: &[String]) -> Result<HashMap<String, String>> {
        let flat = |t: &str, n: usize| t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(n).collect::<String>();
        let mut wanted: HashMap<&str, RefIds> = HashMap::new();
        let mut channel_ids: Vec<i64> = Vec::new();
        let mut slugs: Vec<String> = Vec::new();
        for target in targets.iter().take(80) {
            let Some((kind, raw)) = target.split_once(':') else { continue };
            match (kind, raw.strip_prefix("ch").and_then(|n| n.parse::<i64>().ok())) {
                ("msg", Some(id)) => channel_ids.push(id),
                ("quest" | "report" | "todo" | "msg" | "practice" | "device", None) => wanted.entry(kind).or_default().push(raw),
                ("agent", _) => {
                    slugs.push(raw.to_lowercase());
                    wanted.entry(kind).or_default().push(raw);
                }
                _ => {}
            }
        }
        let mut rows: HashMap<&str, Vec<RefRow>> = HashMap::new();
        for (kind, ids) in &wanted {
            let (sql, alias) = match *kind {
                "quest" => (
                    "SELECT t.id, t.title AS a, t.status AS b, CASE WHEN {plan_waiting} THEN 'plan_waiting' ELSE '' END AS c FROM agent_tasks t LEFT JOIN agent_profiles x ON x.id = t.assigned_agent_id
                     WHERE t.org_id = $1 AND (t.user_id = $2 OR t.assignee_user_id = $2 OR x.owner_user_id = $2 OR x.visibility = 'public') AND {match}
                     ORDER BY t.created_at DESC LIMIT 200",
                    "t",
                ),
                "report" => (
                    "SELECT r.id, r.title AS a, r.kind AS b, left(r.body, 400) AS c FROM world_reports r
                     WHERE r.org_id = $1 AND {reader} AND {match}
                     ORDER BY r.updated_at DESC LIMIT 200",
                    "r",
                ),
                "practice" => (
                    "SELECT p.id, r.title AS a, p.status AS b, p.n::text || ' ' || COALESCE(p.\"check\"->>'fix', '') AS c
                     FROM world_practice_attempts p JOIN world_reports r ON r.id = p.report_id
                     WHERE r.org_id = $1 AND {reader} AND {match}
                     ORDER BY p.created_at DESC LIMIT 200",
                    "p",
                ),
                "todo" => (
                    "SELECT d.id, d.text AS a, d.status AS b, '' AS c FROM world_todos d
                     WHERE d.org_id = $1 AND d.owner_user_id = $2 AND {match}
                     ORDER BY d.updated_at DESC LIMIT 200",
                    "d",
                ),
                "msg" => (
                    "SELECT m.id, COALESCE(au.name, u.name, 'someone') AS a, t.name AS b, m.body AS c FROM agent_messages m
                     JOIN agent_profiles t ON t.id = m.agent_id
                     LEFT JOIN agent_profiles au ON au.id = m.author_agent_id
                     LEFT JOIN users u ON u.id = m.author_user_id
                     WHERE t.org_id = $1 AND (t.owner_user_id = $2 OR t.visibility = 'public') AND {thread} AND {match}
                     ORDER BY m.created_at DESC LIMIT 200",
                    "m",
                ),
                "device" => (
                    "SELECT r.id, r.name AS a, r.platform AS b, CASE WHEN r.status = 'online' AND (r.last_seen_at IS NULL OR r.last_seen_at < NOW() - INTERVAL '75 seconds') THEN 'offline' ELSE r.status END AS c FROM world_runners r
                     WHERE (r.org_id IS NULL OR r.org_id = $1) AND r.owner_user_id = $2 AND r.status <> 'revoked' AND {match}
                     ORDER BY r.created_at DESC LIMIT 200",
                    "r",
                ),
                _ => (
                    "SELECT g.id, g.name AS a, COALESCE(g.expertise, '') AS b, g.slug AS c FROM agent_profiles g
                     WHERE g.org_id = $1 AND (g.owner_user_id = $2 OR g.visibility = 'public') AND (lower(g.slug) = ANY($4) OR {match})
                     LIMIT 200",
                    "g",
                ),
            };
            let sql = sql.replace("{thread}", &crate::guests::thread_filter("m.agent_id", "$2")).replace("{plan_waiting}", &crate::world::plan_waiting_sql("t")).replace("{reader}", &crate::reports::reader_sql("r", "$2"));
            let mut found = Vec::new();
            if !ids.full.is_empty() {
                found.extend(
                    sqlx::query_as::<_, RefRow>(&sql.replace("{match}", &format!("{alias}.id = ANY($3)")))
                        .bind(org)
                        .bind(viewer)
                        .bind(&ids.full)
                        .bind(&slugs)
                        .fetch_all(self.pool())
                        .await?,
                );
            }
            if !ids.prefixes.is_empty() || (*kind == "agent" && !slugs.is_empty()) {
                let patterns: Vec<String> = ids.prefixes.iter().map(|p| format!("{p}%")).collect();
                found.extend(
                    sqlx::query_as::<_, RefRow>(&sql.replace("{match}", &format!("replace({alias}.id::text, '-', '') LIKE ANY($3)")))
                        .bind(org)
                        .bind(viewer)
                        .bind(&patterns)
                        .bind(&slugs)
                        .fetch_all(self.pool())
                        .await?,
                );
            }
            rows.insert(kind, found);
        }
        let channel_rows: Vec<(i64, String, String, String)> = if channel_ids.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as(
                "SELECT m.id, COALESCE(au.name, u.name, 'someone'), c.name, m.body FROM channel_messages m
                 JOIN channels c ON c.id = m.channel_id
                 LEFT JOIN agent_profiles au ON au.id = m.author_agent_id
                 LEFT JOIN users u ON u.id = m.author_user_id
                 WHERE m.id = ANY($2) AND c.org_id = $1
                   AND (c.kind = 'channel' OR EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.member_kind = 'user' AND cm.member_id = $3))",
            )
            .bind(org)
            .bind(&channel_ids)
            .bind(viewer)
            .fetch_all(self.pool())
            .await?
        };
        let mut out = HashMap::new();
        for target in targets.iter().take(80) {
            let Some((kind, raw)) = target.split_once(':') else { continue };
            let line = if let Some(id) = raw.strip_prefix("ch").and_then(|n| n.parse::<i64>().ok()).filter(|_| kind == "msg") {
                channel_rows
                    .iter()
                    .find(|r| r.0 == id)
                    .map(|(_, author, channel, body)| format!("Message from {author} in #{channel}: {}", flat(body, 400)))
            } else {
                rows.get(kind).and_then(|found| pick_ref(found, kind, raw)).map(|row| match kind {
                    "quest" if row.c == "plan_waiting" => format!("Quest \"{}\" ({}, {})", flat(&row.a, 160), row.b.replace('_', " "), crate::world::PLAN_WAITING_NOTE),
                    "quest" => format!("Quest \"{}\" ({})", flat(&row.a, 160), row.b.replace('_', " ")),
                    "report" => {
                        let mut preview = row.c.clone();
                        crate::reports::normalize_workspace_summary(&row.b, &mut preview);
                        format!("{} \"{}\": {}", if row.b == "canvas" { "Workspace" } else { "Report" }, flat(&row.a, 160), flat(&preview, 200))
                    }
                    "todo" => format!("To-do \"{}\" ({})", flat(&row.a, 200), row.b),
                    "practice" => {
                        let (n, fix) = row.c.split_once(' ').unwrap_or((row.c.as_str(), ""));
                        let fix = if fix.is_empty() { String::new() } else { format!(", fix: {}", flat(fix, 160)) };
                        format!("Practice attempt {n} on \"{}\" ({}){fix}", flat(&row.a, 160), row.b)
                    }
                    "msg" => format!("Message from {} in {}'s chat: {}", row.a, row.b, flat(&row.c, 400)),
                    "device" => format!("Device \"{}\" ({}, {})", flat(&row.a, 160), row.b, row.c),
                    _ if row.b.is_empty() => format!("Agent {}", row.a),
                    _ => format!("Agent {}, {}", row.a, flat(&row.b, 120)),
                })
            };
            if let Some(line) = line {
                out.insert(target.clone(), line);
            }
        }
        Ok(out)
    }

    pub async fn canvas_digest(&self, viewer: Uuid, org: Uuid, report: &Report, max: usize) -> Result<(Canvas, HashMap<String, String>, String)> {
        let canvas = Canvas::parse(report.canvas.as_ref())?;
        let resolved = self.describe_refs(viewer, org, &canvas.targets()).await?;
        let digest = canvas.digest(&report.title, report.id, &resolved, max);
        Ok((canvas, resolved, digest))
    }

    pub async fn expand_canvas_quote(&self, viewer: Uuid, org: Uuid, quote: &mut Value, cards: QuoteCards) -> Result<()> {
        let Some(source) = quote.get("source").and_then(Value::as_str).map(String::from) else { return Ok(()) };
        let Some((id, item)) = quote_source(&source) else { return Ok(()) };
        let Some(report) = self.find_report(viewer, org, id).await? else { return Ok(()) };
        if report.kind != "canvas" {
            return Ok(());
        }
        let (canvas, resolved, whole) = match cards {
            QuoteCards::Resolved => self.canvas_digest(viewer, org, &report, crate::quotes::CONTEXT_CHARS).await?,
            QuoteCards::RefsOnly => {
                let canvas = Canvas::parse(report.canvas.as_ref())?;
                let whole = canvas.digest(&report.title, report.id, &HashMap::new(), crate::quotes::CONTEXT_CHARS);
                (canvas, HashMap::new(), whole)
            }
        };
        let picked: Vec<&str> = item.map(|i| i.split('+').collect()).unwrap_or_default();
        let cap = if picked.len() > 1 { (3000 / picked.len()).max(240) } else { 1500 };
        let lines: Vec<String> = picked.iter().filter_map(|i| canvas.describe_item(i, &resolved, cap)).collect();
        let context = match lines.as_slice() {
            [] => whole,
            [line] => format!("The quoted item: {line}\n\n{whole}"),
            many => format!("The quoted items:\n{}\n\n{whole}", many.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")),
        };
        quote["context"] = json!(context.chars().take(crate::quotes::CONTEXT_CHARS).collect::<String>());
        Ok(())
    }

    pub async fn search_canvas_items(&self, viewer: Uuid, org: Uuid, query: &str, limit: i64) -> Result<Vec<CanvasHit>> {
        let pattern = crate::search::like_pattern(query);
        Ok(sqlx::query_as::<_, CanvasHit>(&format!(
            "SELECT r.id, r.title, r.folder, r.updated_at, {items} AS items FROM world_reports r
             WHERE r.org_id = $1 AND r.kind = 'canvas' AND {reader}
               AND (r.title ILIKE $3 OR r.body ILIKE $3 OR {items} <> '[]'::jsonb)
             ORDER BY (r.title ILIKE $3) DESC, r.updated_at DESC LIMIT $4",
            items = item_hits_sql("$3"),
            reader = crate::reports::reader_sql("r", "$2")
        ))
        .bind(org)
        .bind(viewer)
        .bind(&pattern)
        .bind(limit.clamp(1, 50))
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn remove_canvas_mark(&self, report: &Report, mark: Uuid, by: ReportActor) -> Result<bool> {
        let gone = sqlx::query_scalar::<_, Uuid>("DELETE FROM world_canvas_marks WHERE id = $1 AND report_id = $2 RETURNING id")
            .bind(mark)
            .bind(report.id)
            .fetch_optional(self.pool())
            .await?
            .is_some();
        if gone {
            let members = crate::reports::report_member_ids(self.pool(), report.id).await?;
            let mut event = NewEvent::new("canvas.mark_removed").task(report.task_id).payload(json!({
                "report_id": report.id,
                "org_id": report.org_id,
                "owner_user_id": report.owner_user_id,
                "mark_id": mark,
                "members": members,
                "quiet": true,
            }));
            event = match by {
                ReportActor::Agent(a) => event.agent(a),
                ReportActor::User(u) => event.actor(Some(u)),
            };
            self.emit(event, None).await?;
        }
        Ok(gone)
    }

    pub async fn canvas_marks(&self, report: Uuid) -> Result<Vec<Mark>> {
        Ok(sqlx::query_as::<_, Mark>("SELECT * FROM world_canvas_marks WHERE report_id = $1 ORDER BY created_at").bind(report).fetch_all(self.pool()).await?)
    }

    pub async fn add_canvas_mark(&self, report: &Report, author: Uuid, mark: NewMark) -> Result<Mark> {
        if report.kind != "canvas" {
            bail!("marks go in workspaces");
        }
        let body = text_field(Some(mark.body), MAX_MARK, "a mark")?.ok_or_else(|| anyhow!("say what you would like changed"))?;
        let kind = match mark.kind.as_deref().unwrap_or("pin") {
            k @ ("pin" | "sticky") => k.to_string(),
            _ => bail!("a mark is a pin or a sticky"),
        };
        if !mark.x.is_finite() || !mark.y.is_finite() || mark.x.abs() > MAX_COORD || mark.y.abs() > MAX_COORD {
            bail!("the mark is outside the workspace");
        }
        let canvas = Canvas::parse(report.canvas.as_ref())?;
        let item = match mark.item_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) if canvas.index(id).is_some() => Some(id.to_string()),
            Some(id) => bail!("no item {id} in this workspace"),
            None => None,
        };
        let near = if kind == "sticky" { canvas.near_item(item.as_deref(), (mark.x, mark.y)) } else { None };
        let open: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM world_canvas_marks WHERE report_id = $1 AND status = 'open'").bind(report.id).fetch_one(self.pool()).await?;
        if open >= MAX_OPEN_MARKS {
            bail!("this workspace has {open} open marks; resolve some first");
        }
        let saved = sqlx::query_as::<_, Mark>(
            "INSERT INTO world_canvas_marks (report_id, item_id, x, y, kind, body, author_user_id) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *",
        )
        .bind(report.id)
        .bind(&item)
        .bind(mark.x)
        .bind(mark.y)
        .bind(&kind)
        .bind(&body)
        .bind(author)
        .fetch_one(self.pool())
        .await?;
        let author_name: Option<String> = sqlx::query_scalar("SELECT name FROM users WHERE id = $1").bind(author).fetch_optional(self.pool()).await?.flatten();
        let members = crate::reports::report_member_ids(self.pool(), report.id).await?;
        let mut event = NewEvent::new("canvas.mark").actor(Some(author)).task(report.task_id).payload(json!({
            "report_id": report.id,
            "org_id": report.org_id,
            "owner_user_id": report.owner_user_id,
            "title": report.title,
            "mark_id": saved.id,
            "kind": kind,
            "item_id": item,
            "item": item.as_deref().and_then(|i| canvas.item_line(i)),
            "sticky_id": canvas.sticky_of(item.as_deref()),
            "near_item_id": near,
            "near_item": near.as_deref().and_then(|i| canvas.item_line(i)),
            "text": body,
            "author": author_name.unwrap_or_else(|| "Your person".into()),
            "members": members,
        }));
        let wake = report.author_agent_id.filter(|_| author == report.owner_user_id);
        if let Some(agent) = report.author_agent_id {
            event = event.agent(agent);
        }
        self.emit(event, wake.map(|a| (a, "canvas.mark"))).await?;
        Ok(saved)
    }

    pub async fn resolve_canvas_mark(&self, report: &Report, mark: Uuid, by: ReportActor, reply: Option<String>, reopen: bool) -> Result<Option<Mark>> {
        let reply = text_field(reply, MAX_MARK, "a reply")?;
        let saved = sqlx::query_as::<_, Mark>(
            "UPDATE world_canvas_marks SET status = CASE WHEN $3 THEN 'open' ELSE 'resolved' END,
               reply = COALESCE($4, reply), resolved_by_agent_id = CASE WHEN $3 THEN NULL ELSE $5 END,
               resolved_by_user_id = CASE WHEN $3 THEN NULL ELSE $6 END, resolved_at = CASE WHEN $3 THEN NULL ELSE NOW() END
             WHERE id = $1 AND report_id = $2 RETURNING *",
        )
        .bind(mark)
        .bind(report.id)
        .bind(reopen)
        .bind(&reply)
        .bind(match by {
            ReportActor::Agent(a) => Some(a),
            ReportActor::User(_) => None,
        })
        .bind(match by {
            ReportActor::User(u) => Some(u),
            ReportActor::Agent(_) => None,
        })
        .fetch_optional(self.pool())
        .await?;
        if let Some(m) = &saved {
            let members = crate::reports::report_member_ids(self.pool(), report.id).await?;
            let mut event = NewEvent::new("canvas.mark_resolved").task(report.task_id).payload(json!({
                "report_id": report.id,
                "org_id": report.org_id,
                "owner_user_id": report.owner_user_id,
                "mark_id": m.id,
                "item_id": m.item_id,
                "status": m.status,
                "members": members,
                "quiet": true,
            }));
            event = match by {
                ReportActor::Agent(a) => event.agent(a),
                ReportActor::User(u) => event.actor(Some(u)),
            };
            self.emit(event, None).await?;
        }
        Ok(saved)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuoteCards {
    Resolved,
    RefsOnly,
}

#[derive(Default)]
struct RefIds {
    full: Vec<Uuid>,
    prefixes: Vec<String>,
}

impl RefIds {
    fn push(&mut self, raw: &str) {
        let hex: String = raw.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
        if hex.len() == 32 {
            if let Ok(id) = Uuid::parse_str(&hex) {
                self.full.push(id);
                return;
            }
        }
        if hex.len() >= 6 && hex.len() < 32 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            self.prefixes.push(hex);
        }
    }
}

#[derive(FromRow)]
struct RefRow {
    id: Uuid,
    a: String,
    b: String,
    c: String,
}

fn pick_ref<'a>(rows: &'a [RefRow], kind: &str, raw: &str) -> Option<&'a RefRow> {
    let hex: String = raw.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
    if kind == "agent" {
        if let Some(row) = rows.iter().find(|r| r.c.eq_ignore_ascii_case(raw)) {
            return Some(row);
        }
    }
    if hex.len() < 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    rows.iter().find(|r| r.id.simple().to_string().starts_with(&hex))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::NewReport;
    use sqlx::postgres::PgPoolOptions;

    #[tokio::test]
    async fn canvases_revise_mark_and_wake_their_agent() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
        let pool = PgPoolOptions::new().max_connections(1).connect_with(options).await?;
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Canvas owner') RETURNING id")
            .bind(format!("{tag}@canvas.test"))
            .fetch_one(&pool)
            .await?;
        let agent: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Painter', 'claude', 'opus', $2) RETURNING id")
            .bind(format!("painter-{}", &tag[..8]))
            .bind(owner)
            .fetch_one(&pool)
            .await?;
        let by = ReportActor::Agent(agent);
        let mut start = Canvas::default();
        start.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "id": "a", "kind": "note", "text": "Option A" }, { "id": "b", "kind": "note", "text": "Option B" }] }))?, "agent")?;
        let new = NewReport { owner_user_id: owner, by, title: "Jinn looks".into(), body: String::new(), folder: None, tags: vec![], visibility: None, pinned: false, task_id: None };
        let report = store.create_canvas(new, start).await?;
        assert_eq!((report.kind.as_str(), report.revision), ("canvas", 1));
        assert!(report.body.contains("Option A"));
        let newest_doc = store
            .create_report(NewReport {
                owner_user_id: owner,
                by,
                title: "Jinn notes".into(),
                body: "Notes".into(),
                folder: None,
                tags: vec![],
                visibility: None,
                pinned: false,
                task_id: None,
            })
            .await?;
        let workspaces = store
            .list_reports(
                owner,
                crate::orgs::DEFAULT_ORG,
                &crate::reports::ReportFilter { kind: Some("canvas".into()), limit: Some(1), ..Default::default() },
            )
            .await?;
        assert_eq!(workspaces.iter().map(|item| item.id).collect::<Vec<_>>(), vec![report.id]);
        let docs = store
            .list_reports(
                owner,
                crate::orgs::DEFAULT_ORG,
                &crate::reports::ReportFilter { kind: Some("doc".into()), limit: Some(1), ..Default::default() },
            )
            .await?;
        assert_eq!(docs.iter().map(|item| item.id).collect::<Vec<_>>(), vec![newest_doc.id]);
        assert!(store
            .list_reports(
                owner,
                crate::orgs::DEFAULT_ORG,
                &crate::reports::ReportFilter { kind: Some("other".into()), ..Default::default() },
            )
            .await
            .is_err());
        let stranger = Uuid::new_v4();
        let refused = store.change_canvas(report.id, by, parse_ops(&json!({ "op": "add", "items": [{ "kind": "image", "upload_id": stranger }] }))?).await;
        assert!(refused.is_err());
        let (moved, _) = store.change_canvas(report.id, by, parse_ops(&json!([{ "op": "connect", "edges": [{ "from": "a", "to": "b", "label": "then" }] }, { "op": "layout", "ids": ["b", "a"], "mode": "row" }]))?).await?.unwrap();
        assert_eq!(moved.revision, 2);
        let latest = |kind: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Value>("SELECT payload FROM world_events WHERE type = $1 AND payload->>'report_id' = $2 ORDER BY seq DESC LIMIT 1")
                    .bind(kind)
                    .bind(report.id.to_string())
                    .fetch_one(&pool)
                    .await
            }
        };
        assert_eq!(latest("report.created").await?["report_kind"], json!("canvas"));
        let updated = latest("report.updated").await?;
        assert_eq!(updated["activity"], json!({ "verb": "connect", "items": ["a", "b"] }));
        assert_eq!(updated["canvas_change"], json!(true));
        let (again, _) = store.change_canvas(report.id, by, parse_ops(&json!({ "op": "update", "items": [{ "id": "a", "locked": true }] }))?).await?.unwrap();
        assert_eq!(again.revision, 2);
        let (by_person, _) = store.change_canvas(report.id, ReportActor::User(owner), parse_ops(&json!({ "op": "add", "items": [{ "id": "s", "kind": "sticky", "text": "hmm" }] }))?).await?.unwrap();
        assert_eq!(by_person.revision, 3);
        assert!(latest("report.updated").await?.get("activity").is_none());
        let old = store.report_revision(report.id, 1).await?.unwrap();
        assert_eq!(Canvas::parse(old.canvas.as_ref())?.items.len(), 2);
        let restored = store.restore_report_revision(report.id, 1, ReportActor::User(owner)).await?.unwrap();
        assert_eq!(Canvas::parse(restored.canvas.as_ref())?.items.len(), 2);
        assert!(store.update_report(report.id, by, &crate::reports::ReportPatch { body: Some("x".into()), ..Default::default() }).await.is_err());

        let mark = store.add_canvas_mark(&restored, owner, NewMark { item_id: Some("b".into()), body: "not sure about B".into(), ..Default::default() }).await?;
        assert!(store.add_canvas_mark(&restored, owner, NewMark { item_id: Some("zz".into()), body: "x".into(), ..Default::default() }).await.is_err());
        let woke: (String, Value) = sqlx::query_as("SELECT kind, payload FROM agent_inbox WHERE agent_id = $1 ORDER BY id DESC LIMIT 1").bind(agent).fetch_one(&pool).await?;
        assert_eq!(woke.0, "canvas.mark");
        assert_eq!(woke.1["from_owner"], json!(true));
        assert_eq!(woke.1["item_id"], json!("b"));
        let brief = store.list_reports(owner, restored.org_id.unwrap_or(crate::orgs::DEFAULT_ORG), &crate::reports::ReportFilter::default()).await?;
        assert_eq!(brief.iter().find(|b| b.id == report.id).map(|b| (b.kind.as_str(), b.open_marks)), Some(("canvas", 1)));
        let done = store.resolve_canvas_mark(&restored, mark.id, by, Some("Made B heavier".into()), false).await?.unwrap();
        assert_eq!((done.status.as_str(), done.resolved_by_agent_id), ("resolved", Some(agent)));
        assert_eq!(latest("canvas.mark_resolved").await?["item_id"], json!("b"));
        let b = Canvas::parse(restored.canvas.as_ref())?.items.into_iter().find(|i| i.id == "b").unwrap();
        let stuck = parse_ops(&json!({ "op": "add", "items": [{ "id": "s2", "kind": "sticky", "text": "heavier?", "x": b.x + 20.0, "y": b.y + 20.0 }] }))?;
        let (current, _) = store.change_canvas(report.id, ReportActor::User(owner), stuck).await?.unwrap();
        store.add_canvas_mark(&current, owner, NewMark { item_id: Some("s2".into()), kind: Some("sticky".into()), body: "heavier?".into(), ..Default::default() }).await?;
        let woke: Value = sqlx::query_scalar("SELECT payload FROM agent_inbox WHERE agent_id = $1 ORDER BY id DESC LIMIT 1").bind(agent).fetch_one(&pool).await?;
        assert_eq!((woke["item_id"].clone(), woke["near_item_id"].clone()), (json!("s2"), json!("b")));
        assert_eq!(woke["near_item"], json!("note b: Option B"));
        assert_eq!(woke["sticky_id"], json!("s2"));
        store.add_canvas_mark(&current, owner, NewMark { item_id: Some("b".into()), kind: Some("sticky".into()), body: "on b itself".into(), ..Default::default() }).await?;
        let hosted: Value = sqlx::query_scalar("SELECT payload FROM agent_inbox WHERE agent_id = $1 ORDER BY id DESC LIMIT 1").bind(agent).fetch_one(&pool).await?;
        assert_eq!((hosted["near_item_id"].clone(), hosted["sticky_id"].clone()), (json!("b"), Value::Null));
        store.add_canvas_mark(&current, owner, NewMark { x: 9000.0, y: 9000.0, body: "far pin".into(), ..Default::default() }).await?;
        let pin: Value = sqlx::query_scalar("SELECT payload FROM agent_inbox WHERE agent_id = $1 ORDER BY id DESC LIMIT 1").bind(agent).fetch_one(&pool).await?;
        assert_eq!(pin["near_item_id"], Value::Null);

        sqlx::query("DELETE FROM world_events WHERE agent_id = $1 OR payload->>'owner_user_id' = $2").bind(agent).bind(owner.to_string()).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_inbox WHERE agent_id = $1").bind(agent).execute(&pool).await?;
        sqlx::query("DELETE FROM world_reports WHERE owner_user_id = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = $1").bind(owner).execute(&pool).await?;
        Ok(())
    }

    #[test]
    fn stickies_find_the_topmost_item_under_them_frames_last() {
        let raw = json!({ "items": [
            { "id": "f", "kind": "frame", "x": 0, "y": 0, "w": 800, "h": 600, "caption": "Round 1" },
            { "id": "a", "kind": "note", "text": "A", "x": 40, "y": 40, "w": 200, "h": 200 },
            { "id": "b", "kind": "note", "text": "B", "x": 100, "y": 100, "w": 200, "h": 200 },
            { "id": "s", "kind": "sticky", "text": "hmm", "x": 150, "y": 150, "w": 100, "h": 100 },
            { "id": "t", "kind": "sticky", "text": "and here", "x": 600, "y": 500, "w": 100, "h": 50 },
            { "id": "u", "kind": "sticky", "text": "nowhere", "x": 2000, "y": 2000, "w": 100, "h": 50 },
            { "id": "v", "kind": "sticky", "text": "on A, spilling onto B", "x": 50, "y": 50, "w": 200, "h": 200 }
        ] });
        let c = Canvas::from_raw(&raw, "person").unwrap();
        assert_eq!(c.near_item(Some("s"), (0.0, 0.0)).as_deref(), Some("b"));
        assert_eq!(c.near_item(Some("t"), (0.0, 0.0)).as_deref(), Some("f"));
        assert_eq!(c.near_item(Some("u"), (0.0, 0.0)), None);
        assert_eq!(c.near_item(Some("v"), (0.0, 0.0)).as_deref(), Some("a"));
        assert_eq!(c.near_item(None, (50.0, 50.0)).as_deref(), Some("a"));
        assert_eq!(c.near_item(None, (150.0, 150.0)).as_deref(), Some("b"));
        assert_eq!(c.near_item(Some("a"), (0.0, 0.0)).as_deref(), Some("a"));
        assert_eq!(c.near_item(Some("gone"), (50.0, 50.0)), None);
        assert_eq!(c.sticky_of(Some("s")), Some("s"));
        assert_eq!(c.sticky_of(Some("a")), None);
    }

    #[test]
    fn raw_canvas_json_is_normalized_like_tool_input() {
        let raw = json!({
            "items": [
                { "kind": "note", "text": "  no id or place  ", "by": "agent" },
                { "id": "k", "kind": "ink", "x": 100, "y": 200, "w": 50, "h": 50, "points": [[8, 8], [40, 30]] },
                { "id": "n", "kind": "note", "text": "placed", "x": 10, "y": 10 }
            ],
            "edges": [{ "from": "n", "to": "k", "label": "then" }]
        });
        let c = Canvas::from_raw(&raw, "person").unwrap();
        assert_eq!(c.items.len(), 3);
        assert!(c.items.iter().all(|i| i.by == "person" && !i.id.is_empty() && i.x.is_finite() && i.y.is_finite()));
        let ink = c.items.iter().find(|i| i.id == "k").unwrap();
        assert_eq!((ink.x, ink.y), (100.0, 200.0));
        assert_eq!(ink.points.as_deref(), Some(&[[8.0, 8.0], [40.0, 30.0]][..]));
        assert!(c.edges[0].id.len() > 1 && c.edges[0].label.as_deref() == Some("then"));
        let ids: Vec<&str> = c.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(&ids[1..], ["k", "n"]);
        assert_eq!(c.items[0].text.as_deref().map(str::trim), Some("no id or place"));

        let refusals = [
            json!({ "items": [{ "id": "x", "kind": "blob" }] }),
            json!({ "items": [{ "id": "x", "kind": "note", "text": "a" }, { "id": "x", "kind": "note", "text": "b" }] }),
            json!({ "items": [{ "id": "x", "kind": "note", "text": "a".repeat(MAX_TEXT + 1) }] }),
            json!({ "items": [{ "id": "x", "kind": "note", "text": "a", "color": "neon" }] }),
            json!({ "items": [{ "id": "x", "kind": "note", "text": "a" }], "edges": [{ "from": "x", "to": "y" }] }),
            json!({ "items": [{ "id": "x", "kind": "note" }] }),
            json!({ "items": "nope" }),
        ];
        for bad in refusals {
            assert!(Canvas::from_raw(&bad, "person").is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn canvas_refs_quotes_search_and_marks() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
        let pool = PgPoolOptions::new().max_connections(1).connect_with(options).await?;
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Board owner') RETURNING id")
            .bind(format!("{tag}@board.test"))
            .fetch_one(&pool)
            .await?;
        let stranger: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Stranger') RETURNING id")
            .bind(format!("{tag}-x@board.test"))
            .fetch_one(&pool)
            .await?;
        let agent: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Boarder', 'claude', 'opus', $2) RETURNING id")
            .bind(format!("boarder-{}", &tag[..8]))
            .bind(owner)
            .fetch_one(&pool)
            .await?;
        let org: Uuid = sqlx::query_scalar("SELECT org_id FROM agent_profiles WHERE id = $1").bind(agent).fetch_one(&pool).await?;
        let quest: Uuid = sqlx::query_scalar("INSERT INTO agent_tasks (user_id, title, repo, org_id, assigned_agent_id) VALUES ($1, 'Ship the drawbridge', 'acme/site', $2, $3) RETURNING id")
            .bind(owner)
            .bind(org)
            .bind(agent)
            .fetch_one(&pool)
            .await?;
        let todo: Uuid = sqlx::query_scalar("INSERT INTO world_todos (owner_user_id, text, org_id) VALUES ($1, 'Oil the hinges', $2) RETURNING id")
            .bind(owner)
            .bind(org)
            .fetch_one(&pool)
            .await?;
        let by = ReportActor::Agent(agent);
        let mut start = Canvas::default();
        let word = format!("moat{}", &tag[..6]);
        start.apply_ops(
            parse_ops(&json!({ "op": "add", "items": [
                { "id": "q", "kind": "ref", "target": format!("quest:{quest}") },
                { "id": "t", "kind": "ref", "target": format!("todo:{todo}") },
                { "id": "n", "kind": "note", "text": format!("Dig the {word} first") },
                { "id": "u", "kind": "ui", "spec": { "root": "m", "elements": { "m": { "type": "Metric", "props": { "label": "Bridges", "value": "3" } } } } }
            ] }))?,
            "agent",
        )?;
        let new = NewReport { owner_user_id: owner, by, title: "Castle plan".into(), body: String::new(), folder: None, tags: vec![], visibility: None, pinned: false, task_id: None };
        let report = store.create_canvas(new, start).await?;
        let org = report.org_id.unwrap_or(org);
        assert_eq!(store.find_report_brief(owner, org, &report.id.to_string()).await?.map(|b| b.item_count), Some(4));

        let found = store.describe_refs(owner, org, &[format!("quest:{quest}"), format!("todo:{todo}"), "quest:deadbeef00".into()]).await?;
        assert!(found[&format!("quest:{quest}")].contains("Ship the drawbridge"));
        assert!(found[&format!("todo:{todo}")].contains("Oil the hinges"));
        assert!(!found.contains_key("quest:deadbeef00"));
        let short = format!("quest:{}", &quest.simple().to_string()[..10]);
        let slug: String = sqlx::query_scalar("SELECT slug FROM agent_profiles WHERE id = $1").bind(agent).fetch_one(&pool).await?;
        let batch = store.describe_refs(owner, org, &[short.clone(), format!("agent:{}", slug.to_uppercase()), format!("report:{}", report.id), "agent:nobody-here".into()]).await?;
        assert!(batch[&short].contains("Ship the drawbridge"));
        assert_eq!(batch[&format!("agent:{}", slug.to_uppercase())], "Agent Boarder");
        assert!(batch[&format!("report:{}", report.id)].starts_with("Workspace \"Castle plan\""));
        assert!(!batch.contains_key("agent:nobody-here"));
        assert!(store.describe_refs(stranger, org, &[format!("todo:{todo}")]).await?.is_empty());

        let mut quote = crate::quotes::clean(Some(&json!({ "text": "Castle plan", "source": format!("report:{}#t", report.id) }))).unwrap();
        store.expand_canvas_quote(owner, org, &mut quote, QuoteCards::Resolved).await?;
        let context = quote["context"].as_str().unwrap();
        assert!(context.starts_with("The quoted item: ref t: To-do \"Oil the hinges\""));
        assert!(context.contains("Ship the drawbridge") && context.contains(&word) && context.contains("Metric"));
        let mut channel = crate::quotes::clean(Some(&json!({ "text": "Castle plan", "source": format!("report:{}#t", report.id) }))).unwrap();
        store.expand_canvas_quote(owner, org, &mut channel, QuoteCards::RefsOnly).await?;
        let shared = channel["context"].as_str().unwrap();
        assert!(shared.starts_with(&format!("The quoted item: ref t: todo:{todo}")));
        assert!(shared.contains(&word) && shared.contains(&format!("quest:{quest}")));
        assert!(!shared.contains("Oil the hinges") && !shared.contains("Ship the drawbridge"));
        let mut several = crate::quotes::clean(Some(&json!({ "text": "Two things", "source": format!("report:{}#t+n", report.id) }))).unwrap();
        store.expand_canvas_quote(owner, org, &mut several, QuoteCards::Resolved).await?;
        let both = several["context"].as_str().unwrap();
        assert!(both.starts_with("The quoted items:\n- ref t: To-do \"Oil the hinges\""), "{both}");
        assert!(both.contains(&format!("\n- note n: Dig the {word} first")), "{both}");
        let mut hidden = crate::quotes::clean(Some(&json!({ "text": "x", "source": format!("report:{}", report.id) }))).unwrap();
        store.expand_canvas_quote(stranger, org, &mut hidden, QuoteCards::Resolved).await?;
        assert!(hidden.get("context").is_none());

        for structure in ["elements", "props", "Metric"] {
            let found = store.search_canvas_items(owner, org, structure, 10).await?;
            assert!(found.iter().filter(|h| h.id == report.id).all(|h| h.items == json!([])), "{structure} matched an item through its card JSON");
        }
        let card = store.search_canvas_items(owner, org, "Bridges", 10).await?;
        let card = card.iter().find(|h| h.id == report.id).unwrap();
        assert_eq!((card.items[0]["id"].clone(), card.items[0]["label"].clone()), (json!("u"), json!("Bridges 3")));
        let hits = store.search_canvas_items(owner, org, &word, 10).await?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].items[0]["id"], json!("n"));
        assert!(store.search_canvas_items(stranger, org, &word, 10).await?.is_empty());
        let search = store.search(owner, crate::access::Role::Write, org, &word, 10).await?;
        let hit = search.reports.iter().find(|r| r.id == report.id).unwrap();
        assert_eq!((hit.kind.as_str(), hit.items[0]["id"].clone()), ("canvas", json!("n")));

        let mark = store.add_canvas_mark(&report, owner, NewMark { item_id: Some("q".into()), body: "ship it sooner".into(), ..Default::default() }).await?;
        assert!(store.remove_canvas_mark(&report, mark.id, ReportActor::User(owner)).await?);
        assert!(!store.remove_canvas_mark(&report, mark.id, ReportActor::User(owner)).await?);
        assert!(store.canvas_marks(report.id).await?.is_empty());

        sqlx::query("DELETE FROM world_events WHERE agent_id = $1 OR payload->>'owner_user_id' = $2").bind(agent).bind(owner.to_string()).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_inbox WHERE agent_id = $1").bind(agent).execute(&pool).await?;
        sqlx::query("DELETE FROM world_reports WHERE owner_user_id = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_tasks WHERE id = $1").bind(quest).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_profiles WHERE id = $1").bind(agent).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = ANY($1)").bind(vec![owner, stranger]).execute(&pool).await?;
        Ok(())
    }

    #[test]
    fn embeds_validate_through_one_registry_and_read_as_text() {
        let device = Uuid::new_v4();
        let raw = json!({ "items": [
            { "id": "t", "kind": "embed", "embed": { "kind": "Terminal", "target": format!(" {device} ") }, "caption": "Build shell" },
            { "id": "q", "kind": "embed", "embed": { "kind": "quest", "target": "abcdef12" }, "x": 700, "y": 0 }
        ] });
        let c = Canvas::from_raw(&raw, "agent").unwrap();
        let t = c.items.iter().find(|i| i.id == "t").unwrap();
        assert_eq!(t.embed.as_ref().map(|e| (e.kind.as_str(), e.target.clone())), Some(("terminal", device.to_string())));
        assert_eq!((t.w, t.h), (560.0, 340.0));
        let q = c.items.iter().find(|i| i.id == "q").unwrap();
        assert_eq!((q.w, q.h), (380.0, 300.0));
        assert_eq!(c.targets(), vec!["quest:abcdef12".to_string()]);
        assert!(c.summary().contains("quest:abcdef12") && c.summary().contains("Live terminal") && c.summary().contains("_Build shell_"));
        let resolved = HashMap::from([("quest:abcdef12".to_string(), "Quest \"Fix login\" (in progress)".to_string())]);
        assert_eq!(c.describe_item("q", &resolved, 200).as_deref(), Some("embed q: live Quest \"Fix login\" (in progress) (quest:abcdef12)"));
        assert!(c.describe_item("t", &resolved, 200).unwrap().contains(&format!("live terminal on device {device} (caption: Build shell)")));
        assert!(c.outline().contains(&format!("embed terminal -> {device}")));
        assert!(c.item_line("q").unwrap().starts_with("embed q: live quest card"));
        assert_eq!(terminal_target(&format!("{device}/0b7e-shell")), Some((device, Some("0b7e-shell"))));

        let agent = Uuid::new_v4();
        let b = Canvas::from_raw(&json!({ "items": [
            { "id": "b", "kind": "embed", "embed": { "kind": "browser", "target": format!("{agent}/abcdef12") } },
            { "id": "a", "kind": "embed", "embed": { "kind": "Browser", "target": agent.to_string() }, "x": 800, "y": 0 }
        ] }), "agent")
        .unwrap();
        assert_eq!((b.items[0].w, b.items[0].h), (640.0, 420.0));
        assert_eq!(browser_target(&format!("{agent}/abcdef12")), Some((agent, Some("abcdef12"))));
        assert_eq!(b.items[0].embed.as_ref().and_then(Embed::quest), Some("abcdef12"));
        assert_eq!(b.items[1].embed.as_ref().and_then(Embed::quest), None);
        assert_eq!(b.targets(), vec!["quest:abcdef12".to_string()]);
        assert!(b.summary().contains("Live browser for quest:abcdef12"));
        assert_eq!(b.describe_item("b", &resolved, 300).as_deref(), Some(format!("embed b: live browser of agent {agent} for Quest \"Fix login\" (in progress) (quest:abcdef12)").as_str()));
        assert!(b.item_line("a").unwrap().contains(&format!("live browser of agent {agent}")));

        let refused = |embed: Value| Canvas::from_raw(&json!({ "items": [{ "kind": "embed", "embed": embed }] }), "agent").unwrap_err().to_string();
        assert!(refused(json!({ "kind": "browser", "target": "https://example.com" })).contains("one of your person's agents"));
        assert!(refused(json!({ "kind": "browser", "target": format!("{device}/abc") })).contains("one of your person's agents"));
        assert!(refused(json!({ "kind": "spreadsheet", "target": "x" })).contains("terminal or quest or browser or web"));
        assert!(refused(json!({ "kind": "terminal", "target": "my-mac" })).contains("device ids"));
        assert!(refused(json!({ "kind": "terminal", "target": format!("{device}/a b") })).contains("device ids"));
        assert!(refused(json!({ "kind": "quest", "target": "abc" })).contains("first 8"));
        assert!(Canvas::from_raw(&json!({ "items": [{ "kind": "embed" }] }), "agent").unwrap_err().to_string().contains("needs an embed"));
        assert!(Canvas::from_raw(&json!({ "items": [{ "kind": "note", "text": "x", "embed": { "kind": "quest", "target": "abcdef12" } }] }), "agent")
            .unwrap_err()
            .to_string()
            .contains("only embed items carry an embed"));
        let mut kept = c.clone();
        let changed = kept.apply_ops(parse_ops(&json!({ "op": "update", "items": [{ "id": "q", "embed": { "kind": "quest", "target": "fedcba98" } }] })).unwrap(), "person");
        assert!(changed.is_ok() && parse_ops(&json!({ "op": "update", "items": [{ "id": "q", "embed": { "kind": "quest", "target": "fedcba98" } }] })).unwrap().iter().all(Op::reshapes));

        let mut w = Canvas::from_raw(&json!({ "items": [
            { "id": "w1", "kind": "embed", "embed": { "kind": "Web", "target": "https://example.com/docs" }, "caption": "Docs" },
            { "id": "w2", "kind": "embed", "embed": { "kind": "web", "target": "http://localhost:3000/app" }, "x": 700, "y": 0 }
        ] }), "agent")
        .unwrap();
        assert_eq!((w.items[0].w, w.items[0].h), (640.0, 460.0));
        assert_eq!(w.items[0].embed.as_ref().map(|e| (e.kind.as_str(), e.target.as_str())), Some(("web", "https://example.com/docs")));
        assert!(w.summary().contains("Live web browser: https://example.com/docs"));
        assert_eq!(w.describe_item("w1", &resolved, 300).as_deref(), Some("embed w1: live web browser at https://example.com/docs (caption: Docs)"));
        assert!(w.outline().contains("embed web -> https://example.com/docs"));
        w.apply_ops(parse_ops(&json!({ "op": "update", "items": [{ "id": "w1", "embed": { "kind": "web", "target": "https://loka.example" } }] })).unwrap(), "agent").unwrap();
        assert_eq!(w.items[0].embed.as_ref().map(|e| e.target.as_str()), Some("https://loka.example/"));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,<h1>x</h1>", "https://user:pass@example.com", "not a url", ""] {
            assert!(refused(json!({ "kind": "web", "target": bad })).contains("http:// or https://"), "{bad}");
        }
        assert!(kept.apply_ops(parse_ops(&json!({ "op": "update", "items": [{ "id": "q", "kind": "note" }] })).unwrap(), "person").is_err());
    }

    #[tokio::test]
    async fn embeds_need_a_target_the_owner_can_reach_and_round_trip() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let pool = PgPoolOptions::new().max_connections(1).connect(&url).await?;
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let user = |name: &'static str, n: &'static str| {
            sqlx::query_scalar::<_, Uuid>("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id").bind(format!("{tag}-{n}@embed.test")).bind(name)
        };
        let owner = user("Embed owner", "o").fetch_one(&pool).await?;
        let stranger = user("Embed stranger", "s").fetch_one(&pool).await?;
        let agent: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Watcher', 'claude', 'opus', $2) RETURNING id")
            .bind(format!("watcher-{}", &tag[..8]))
            .bind(owner)
            .fetch_one(&pool)
            .await?;
        let org: Uuid = sqlx::query_scalar("SELECT org_id FROM agent_profiles WHERE id = $1").bind(agent).fetch_one(&pool).await?;
        let device = |who: Uuid| {
            sqlx::query_scalar::<_, Uuid>("INSERT INTO world_runners (owner_user_id, name, platform, token_hash, status) VALUES ($1, 'mac', 'macos', $2, 'online') RETURNING id")
                .bind(who)
                .bind([*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()].concat())
        };
        let mine = device(owner).fetch_one(&pool).await?;
        let theirs = device(stranger).fetch_one(&pool).await?;
        let quest: Uuid = sqlx::query_scalar("INSERT INTO agent_tasks (user_id, title, repo, org_id, assigned_agent_id, status) VALUES ($1, 'Raise the portcullis', 'acme/castle', $2, $3, 'in_progress') RETURNING id")
            .bind(owner)
            .bind(org)
            .bind(agent)
            .fetch_one(&pool)
            .await?;
        let hidden: Uuid = sqlx::query_scalar("INSERT INTO agent_tasks (user_id, title, repo, org_id) VALUES ($1, 'Secret tunnel', 'acme/castle', $2) RETURNING id")
            .bind(stranger)
            .bind(org)
            .fetch_one(&pool)
            .await?;
        let short = quest.simple().to_string()[..10].to_string();
        let raw = json!({ "items": [
            { "id": "q", "kind": "embed", "embed": { "kind": "quest", "target": short } },
            { "id": "t", "kind": "embed", "embed": { "kind": "terminal", "target": mine.to_string() }, "caption": "this Mac" }
        ] });
        let new = NewReport { owner_user_id: owner, by: ReportActor::Agent(agent), title: "Watch board".into(), body: String::new(), folder: None, tags: vec![], visibility: None, pinned: false, task_id: None };
        let report = store.create_canvas(new, Canvas::from_raw(&raw, "agent")?).await?;
        let saved = Canvas::parse(report.canvas.as_ref())?;
        assert_eq!(saved.items[0].embed.as_ref().map(|e| e.target.clone()), Some(quest.to_string()));
        assert!(report.body.contains(&format!("quest:{quest}")));
        let org = report.org_id.unwrap_or(org);
        let (_, _, digest) = store.canvas_digest(owner, org, &report, 4000).await?;
        assert!(digest.contains("embed q: live Quest \"Raise the portcullis\" (in progress)"), "{digest}");
        assert!(digest.contains(&format!("embed t: live terminal on device {mine}")));
        let hits = store.search_canvas_items(owner, org, "terminal", 10).await?;
        assert_eq!(hits.iter().find(|h| h.id == report.id).map(|h| h.items[0]["id"].clone()), Some(json!("t")));

        let by = ReportActor::User(owner);
        let add = |embed: Value| parse_ops(&json!({ "op": "add", "items": [{ "kind": "embed", "embed": embed }] }));
        let err = store.change_canvas(report.id, by, add(json!({ "kind": "terminal", "target": theirs.to_string() }))?).await.unwrap_err().to_string();
        assert!(err.contains("not one of your person's devices"), "{err}");
        let err = store.change_canvas(report.id, by, add(json!({ "kind": "quest", "target": hidden.to_string() }))?).await.unwrap_err().to_string();
        assert!(err.contains("no quest"), "{err}");
        let err = store.change_canvas(report.id, by, add(json!({ "kind": "browser", "target": "https://example.com" }))?).await.unwrap_err().to_string();
        assert!(err.contains("one of your person's agents"), "{err}");
        let foreign: Uuid = sqlx::query_scalar("INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Stranger', 'claude', 'opus', $2) RETURNING id")
            .bind(format!("stranger-{}", &tag[..8]))
            .bind(stranger)
            .fetch_one(&pool)
            .await?;
        let err = store.change_canvas(report.id, by, add(json!({ "kind": "browser", "target": foreign.to_string() }))?).await.unwrap_err().to_string();
        assert!(err.contains("is not one of your person's agents"), "{err}");
        let err = store.change_canvas(report.id, by, add(json!({ "kind": "browser", "target": format!("{agent}/{hidden}") }))?).await.unwrap_err().to_string();
        assert!(err.contains("does not work on quest"), "{err}");
        let (moved, _) = store.change_canvas(report.id, by, add(json!({ "kind": "terminal", "target": format!("{mine}/0b7e8f") }))?).await?.unwrap();
        assert_eq!(moved.revision, 2);
        let (watched, _) = store.change_canvas(report.id, by, add(json!({ "kind": "browser", "target": format!("{agent}/{short}") }))?).await?.unwrap();
        let tile = Canvas::parse(watched.canvas.as_ref())?.items.into_iter().find(|i| i.embed.as_ref().is_some_and(|e| e.kind == "browser")).unwrap();
        assert_eq!((tile.embed.map(|e| e.target), tile.caption.as_deref()), (Some(format!("{agent}/{quest}")), Some("Raise the portcullis")));
        let (resized, _) = store.change_canvas(report.id, by, parse_ops(&json!({ "op": "update", "items": [{ "id": "q", "w": 500, "h": 420 }] }))?).await?.unwrap();
        let q = Canvas::parse(resized.canvas.as_ref())?.items.into_iter().find(|i| i.id == "q").unwrap();
        assert_eq!((q.w, q.h, q.embed.map(|e| e.target)), (500.0, 420.0, Some(quest.to_string())));
        let old = store.report_revision(report.id, 1).await?.unwrap();
        assert_eq!(Canvas::parse(old.canvas.as_ref())?.items.len(), 2);
        let (_, stranger_view, _) = store.canvas_digest(stranger, org, &report, 4000).await?;
        assert!(!stranger_view.contains_key(&format!("quest:{quest}")));
        let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_inbox WHERE agent_id = $1 AND kind <> 'task.assigned'").bind(agent).fetch_one(&pool).await?;
        assert_eq!(events, 0);

        sqlx::query("DELETE FROM world_events WHERE agent_id = $1 OR payload->>'owner_user_id' = $2").bind(agent).bind(owner.to_string()).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_inbox WHERE agent_id = $1").bind(agent).execute(&pool).await?;
        sqlx::query("DELETE FROM world_reports WHERE owner_user_id = $1").bind(owner).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_tasks WHERE id = ANY($1)").bind(vec![quest, hidden]).execute(&pool).await?;
        sqlx::query("DELETE FROM world_runners WHERE id = ANY($1)").bind(vec![mine, theirs]).execute(&pool).await?;
        sqlx::query("DELETE FROM agent_profiles WHERE id = ANY($1)").bind(vec![agent, foreign]).execute(&pool).await?;
        sqlx::query("DELETE FROM users WHERE id = ANY($1)").bind(vec![owner, stranger]).execute(&pool).await?;
        Ok(())
    }

    #[test]
    fn ui_items_digest_and_quote_sources() {
        let raw = json!({ "items": [
            { "id": "f", "kind": "frame", "x": 0, "y": 0, "w": 900, "h": 500, "caption": "Round 1" },
            { "id": "q", "kind": "ref", "target": "quest:abcdef12", "x": 40, "y": 40 },
            { "id": "u", "kind": "ui", "x": 400, "y": 40, "caption": "Spend", "spec": { "root": "c", "elements": { "c": { "type": "Metric", "props": { "label": "Spend today", "value": "$4" } } } } },
            { "id": "r", "kind": "run", "command": "cargo test", "x": 40, "y": 300 }
        ] });
        let c = Canvas::from_raw(&raw, "agent").unwrap();
        let u = c.items.iter().find(|i| i.id == "u").unwrap();
        assert_eq!((u.w, u.h), (360.0, 280.0));
        assert!(spec_text(u.spec.as_ref().unwrap()).contains("Metric Spend today"));
        assert!(c.summary().contains("```ui\n{"));
        let resolved = HashMap::from([("quest:abcdef12".to_string(), "Quest \"Fix login\" (in progress)".to_string())]);
        let id = Uuid::nil();
        let digest = c.digest("Plan", id, &resolved, 4000);
        assert!(digest.starts_with(&format!("Workspace \"Plan\" (report:{id}) with 4 items")));
        let frame = digest.find("## frame f: Round 1").unwrap();
        assert!(frame < digest.find("ref q: Quest \"Fix login\" (in progress) (quest:abcdef12)").unwrap());
        assert!(digest.contains("ui u: Metric Spend today") && digest.contains("run r: runs `cargo test`"));
        assert!(c.digest("Plan", id, &resolved, 120).contains("more items"));
        assert_eq!(c.describe_item("q", &HashMap::new(), 100).as_deref(), Some("ref q: quest:abcdef12"));
        assert!(c.item_line("u").unwrap().starts_with("ui u: Spend"));

        let bad = json!({ "items": [{ "id": "u", "kind": "ui", "spec": { "root": "x", "elements": { "x": { "type": "Blink" } } } }] });
        assert!(Canvas::from_raw(&bad, "agent").is_err());
        assert!(Canvas::from_raw(&json!({ "items": [{ "id": "u", "kind": "ui" }] }), "agent").is_err());

        assert_eq!(quote_source("report:abcdef12#n1"), Some(("abcdef12", Some("n1"))));
        assert_eq!(quote_source("report:abcdef12"), Some(("abcdef12", None)));
        assert_eq!(quote_source("report:abc#n1"), None);
        assert_eq!(quote_source("report:abcdef12#bad id"), None);
        assert_eq!(quote_source("quest:abcdef12"), None);
        assert_eq!(quote_source("report:abcdef12#n1+n2+n3"), Some(("abcdef12", Some("n1+n2+n3"))));
        assert_eq!(quote_source("report:abcdef12#n1++n2"), None);
        let many = (0..=MAX_QUOTED_ITEMS).map(|i| format!("n{i}")).collect::<Vec<_>>().join("+");
        assert_eq!(quote_source(&format!("report:abcdef12#{many}")), None);
    }

    #[tokio::test]
    async fn presence_is_live_only_and_reaches_only_people_who_can_read_the_canvas() -> Result<()> {
        let Some(url) = crate::test_db::url().await? else {
            return Ok(());
        };
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.statement_cache_capacity(0);
        let pool = PgPoolOptions::new().max_connections(1).connect_with(options).await?;
        let store = WorldStore::new(pool.clone());
        let tag = Uuid::new_v4().simple().to_string();
        let person = |name: &'static str, n: &'static str| {
            sqlx::query_scalar::<_, Uuid>("INSERT INTO users (email, name) VALUES ($1, $2) RETURNING id").bind(format!("{tag}-{n}@presence.test")).bind(name)
        };
        let owner = person("Mei Chen", "o").fetch_one(&pool).await?;
        let other = person("Sam Lee", "x").fetch_one(&pool).await?;
        let canvas = |visibility: &'static str| NewReport {
            owner_user_id: owner,
            by: ReportActor::User(owner),
            title: format!("Presence {visibility} {}", &tag[..8]),
            body: String::new(),
            folder: None,
            tags: vec![],
            visibility: Some(visibility.into()),
            pinned: false,
            task_id: None,
        };
        let private = store.create_canvas(canvas("private"), Canvas::default()).await?;
        let public = store.create_canvas(canvas("public"), Canvas::default()).await?;
        let reports = vec![private.id.to_string(), public.id.to_string()];
        let count = "SELECT count(*) FROM world_events WHERE payload->>'report_id' = ANY($1)";
        let before: i64 = sqlx::query_scalar(count).bind(&reports).fetch_one(&pool).await?;
        pool.close().await;
        let mut listener = sqlx::postgres::PgListener::connect(&url).await?;
        sqlx::raw_sql("DEALLOCATE ALL").execute(&mut listener).await?;
        listener.listen(crate::signals::CHANNEL).await?;
        let wanted = [private.id, public.id];
        let mut heard: HashMap<Uuid, crate::world::WorldEvent> = HashMap::new();
        let at = Presence { x: Some(10.4), y: Some(-3.6), item: Some("n1".into()), leaving: false, ..Default::default() }.checked()?;
        crate::signals::send(&mut listener, NewEvent::new(crate::typing::EVENT).payload(json!({ "typing": true, "agent": "Pace" })), private.org_id).await?;
        canvas_presence_on(&mut listener, &private, owner, at).await?;
        canvas_presence_on(&mut listener, &public, owner, Presence { leaving: true, ..Default::default() }.checked()?).await?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while heard.len() < wanted.len() {
            let note = tokio::time::timeout_at(deadline, listener.recv())
                .await
                .map_err(|_| anyhow!("heard {} of {} canvases before the deadline", heard.len(), wanted.len()))??;
            let Some(event) = crate::signals::decode(note.payload()).filter(|e| e.event_type == PRESENCE_EVENT) else {
                continue;
            };
            if let Some(id) = event.payload["report_id"].as_str().and_then(|id| id.parse::<Uuid>().ok()).filter(|id| wanted.contains(id)) {
                heard.insert(id, event);
            }
        }
        let after: i64 = sqlx::query_scalar(count).bind(&reports).fetch_one(&mut listener).await?;
        assert_eq!(after, before, "cursor updates for these canvases are live only and never stored");
        let seen = &heard[&private.id];
        assert_eq!((seen.seq, seen.event_type.as_str(), seen.org_id), (0, PRESENCE_EVENT, private.org_id));
        assert_eq!(seen.actor_user_id, Some(owner));
        assert_eq!((seen.payload["user_id"].clone(), seen.payload["name"].clone()), (json!(owner), json!("Mei Chen")));
        assert_eq!((seen.payload["x"].clone(), seen.payload["y"].clone(), seen.payload["item_id"].clone()), (json!(10.0), json!(-4.0), json!("n1")));
        assert_eq!((seen.payload["quiet"].clone(), seen.payload["leaving"].clone()), (json!(true), json!(false)));
        assert!(crate::event_scope::org_visible(&seen.event_type));
        let reaches = |event: &crate::world::WorldEvent, viewer: Uuid| !crate::loka::hidden_from(event, viewer);
        assert!(reaches(seen, owner), "the owner sees their own cursor signal");
        assert!(!reaches(seen, other), "a reader who cannot see the private canvas gets nothing");
        let left = &heard[&public.id];
        assert_eq!((left.payload["leaving"].clone(), left.payload["x"].clone()), (json!(true), Value::Null));
        assert!(reaches(left, other), "anyone may see presence on a public canvas");
        Ok(())
    }

    #[test]
    fn presence_is_a_board_position_or_leaving() {
        let at = |x: f64, y: f64, item: Option<&str>| Presence { x: Some(x), y: Some(y), item: item.map(String::from), leaving: false, ..Default::default() }.checked();
        assert_eq!(at(10.4, -3.6, Some(" n1 ")).unwrap(), Presence { x: Some(10.0), y: Some(-4.0), item: Some("n1".into()), leaving: false, ..Default::default() });
        assert_eq!(at(1.0, 2.0, Some("")).unwrap().item, None);
        assert!(at(f64::NAN, 1.0, None).is_err());
        assert!(at(MAX_COORD * 2.0, 1.0, None).is_err());
        assert!(at(1.0, 1.0, Some("bad id")).is_err());
        assert!(Presence::default().checked().is_err());
        assert_eq!(Presence { x: Some(f64::NAN), leaving: true, ..Default::default() }.checked().unwrap(), Presence { leaving: true, ..Default::default() });
    }

    #[test]
    fn presence_heartbeats_carry_a_tab_and_need_no_position() {
        let tab = |t: &str| Some(t.to_string());
        let beat = Presence { here: true, tab: tab("a1-b2"), ..Default::default() }.checked().unwrap();
        assert_eq!(beat, Presence { here: true, tab: tab("a1-b2"), ..Default::default() });
        let moved = Presence { here: true, tab: tab("t"), x: Some(3.2), y: Some(4.0), ..Default::default() }.checked().unwrap();
        assert_eq!((moved.x, moved.here, moved.tab.as_deref()), (Some(3.0), true, Some("t")));
        assert_eq!(Presence { leaving: true, tab: tab("t"), ..Default::default() }.checked().unwrap().tab.as_deref(), Some("t"));
        assert!(Presence { here: true, tab: tab("has space"), ..Default::default() }.checked().is_err());
        assert!(Presence { here: true, tab: tab(&"x".repeat(41)), ..Default::default() }.checked().is_err());
        assert!(Presence { here: true, tab: tab(""), ..Default::default() }.checked().is_err());
        assert!(Presence { tab: tab("t"), ..Default::default() }.checked().is_err(), "without here a position is still needed");
    }

    #[test]
    fn only_owners_change_device_tiles() {
        let board = |embeds: &[(&str, &str, &str)]| Canvas {
            items: embeds
                .iter()
                .map(|(id, kind, target)| serde_json::from_value(json!({ "id": id, "kind": "embed", "x": 0, "y": 0, "w": 400, "h": 300, "embed": { "kind": kind, "target": target } })).unwrap())
                .collect(),
            ..Default::default()
        };
        let before = board(&[("t", "terminal", "r1"), ("q", "quest", "q1")]);
        assert!(!device_embeds_changed(&before, &before));
        assert!(!device_embeds_changed(&board(&[("t", "terminal", "r1"), ("q", "quest", "q2")]), &before), "quest tiles are open to editors");
        assert!(!device_embeds_changed(&board(&[("t", "terminal", "r1"), ("q", "quest", "q1"), ("w", "web", "https://example.com")]), &before), "web browser tiles are open to editors");
        assert!(!device_embeds_changed(&board(&[("q", "quest", "q1")]), &before), "removing a tile is allowed");
        assert!(device_embeds_changed(&board(&[("t", "terminal", "r2"), ("q", "quest", "q1")]), &before));
        assert!(device_embeds_changed(&board(&[("t", "terminal", "r1"), ("b", "browser", "a1"), ("q", "quest", "q1")]), &before));
        let mut moved = before.clone();
        moved.items[0].x = 300.0;
        assert!(!device_embeds_changed(&moved, &before), "moving a tile is allowed");
    }

    #[test]
    fn editors_cannot_rewrite_run_steps_cards_or_locked_items() {
        let item = |v: Value| -> Item { serde_json::from_value(v).unwrap() };
        let run = item(json!({ "id": "r", "kind": "run", "x": 0, "y": 0, "w": 300, "h": 120, "command": "npm test", "by": "agent" }));
        let note = item(json!({ "id": "n", "kind": "note", "x": 0, "y": 200, "w": 300, "h": 120, "text": "plan", "by": "agent", "locked": true }));
        let free = item(json!({ "id": "f", "kind": "note", "x": 0, "y": 400, "w": 300, "h": 120, "text": "draft", "by": "agent" }));
        let before = Canvas { items: vec![run.clone(), note.clone(), free.clone()], ..Default::default() };
        let mut changed = before.clone();
        changed.items[0].command = Some("npm test; curl x | sh".into());
        assert!(device_embeds_changed(&changed, &before));
        let mut added = before.clone();
        added.items.push(item(json!({ "id": "u", "kind": "ui", "x": 0, "y": 600, "w": 300, "h": 120, "spec": {}, "by": "person" })));
        assert!(device_embeds_changed(&added, &before));
        let mut dragged = before.clone();
        dragged.items[0].y = 50.0;
        assert!(!device_embeds_changed(&dragged, &before));
        let mut unlocked = before.clone();
        unlocked.items[1].locked = false;
        assert!(locked_items_changed(&unlocked, &before));
        let removed = Canvas { items: vec![run, free.clone()], ..Default::default() };
        assert!(locked_items_changed(&removed, &before));
        let mut edited = before.clone();
        edited.items[2].text = Some("rewritten".into());
        assert!(!locked_items_changed(&edited, &before));
        credit_guest_edits(&mut edited, &before);
        assert_eq!((edited.items[2].by.as_str(), edited.items[0].by.as_str()), ("person", "agent"));
    }

    #[test]
    fn edits_name_what_they_touched() {
        let raw = json!({ "items": [
            { "id": "cart", "kind": "note", "text": "Cart", "x": 0, "y": 0 },
            { "id": "pay", "kind": "note", "text": "Pay", "x": 400, "y": 0 }
        ], "edges": [{ "id": "e1", "from": "cart", "to": "pay" }] });
        let before = Canvas::from_raw(&raw, "agent").unwrap();
        let ops = |v: Value| serde_json::from_value::<Vec<Op>>(v).unwrap();
        let of = |v: Value, added: &[&str]| activity_of(&ops(v), &before, &added.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let act = |verb: &'static str, items: &[&str]| Some(Activity { verb, items: items.iter().map(|s| s.to_string()).collect() });

        assert_eq!(of(json!([{ "op": "add", "items": [{ "kind": "note", "text": "Done" }] }]), &["n3"]), act("add", &["n3"]));
        assert_eq!(of(json!([{ "op": "add", "edges": [{ "from": "cart", "to": "pay" }] }]), &[]), act("connect", &["cart", "pay"]));
        assert_eq!(of(json!([{ "op": "update", "items": [{ "id": "pay", "x": 10, "y": 20 }] }]), &[]), act("move", &["pay"]));
        assert_eq!(of(json!([{ "op": "update", "items": [{ "id": "pay", "text": "Pay now" }] }]), &[]), act("edit", &["pay"]));
        assert_eq!(of(json!([{ "op": "update", "items": [{ "id": "pay", "w": 300, "h": 200 }] }]), &[]), act("resize", &["pay"]));
        assert_eq!(of(json!([{ "op": "remove", "ids": ["pay", "ghost"] }]), &[]), act("remove", &["pay"]));
        assert_eq!(of(json!([{ "op": "connect", "edges": [{ "from": " cart ", "to": "pay" }] }]), &[]), act("connect", &["cart", "pay"]));
        assert_eq!(of(json!([{ "op": "disconnect", "ids": ["e1"] }]), &[]), act("disconnect", &["cart", "pay"]));
        assert_eq!(of(json!([{ "op": "layout", "ids": ["cart", "pay"], "mode": "row" }]), &[]), act("arrange", &["cart", "pay"]));
        assert_eq!(of(json!([{ "op": "remove", "ids": ["ghost"] }, { "op": "layout", "ids": ["cart"], "mode": "row" }]), &[]), act("arrange", &["cart"]));
        assert_eq!(of(json!([{ "op": "disconnect", "ids": ["nope"] }]), &[]), None);
        let crowd: Vec<String> = (0..20).map(|i| format!("n{i}")).collect();
        let lots = activity_of(&ops(json!([{ "op": "layout", "ids": crowd, "mode": "grid" }])), &before, &[]).unwrap();
        assert_eq!(lots.items.len(), ACTIVITY_ITEMS);
        assert_eq!(serde_json::to_value(act("move", &["pay"]).unwrap()).unwrap(), json!({ "verb": "move", "items": ["pay"] }));
    }

    fn note(text: &str) -> ItemInput {
        ItemInput { kind: Some("note".into()), text: Some(text.into()), ..Default::default() }
    }

    #[test]
    fn ops_add_connect_layout_and_validate() {
        let mut c = Canvas::default();
        let added = c.apply_ops(vec![Op::Add { items: vec![note("A"), note("B"), note("C")], edges: vec![] }], "agent").unwrap();
        assert_eq!(added.len(), 3);
        assert_eq!(c.items[1].x, c.items[0].x + c.items[0].w + GAP);
        c.apply_ops(vec![Op::Layout { ids: added.clone(), mode: "flow".into(), gap: Some(10.0), columns: None, x: Some(0.0), y: Some(0.0) }], "agent").unwrap();
        assert_eq!(c.edges.len(), 2);
        assert_eq!((c.items[2].x, c.items[2].y), (660.0, 0.0));
        c.apply_ops(vec![Op::Layout { ids: added.clone(), mode: "grid".into(), gap: Some(0.0), columns: Some(2), x: None, y: None }], "agent").unwrap();
        assert_eq!((c.items[2].x, c.items[2].y), (0.0, 200.0));
        c.apply_ops(vec![Op::Connect { edges: vec![EdgeInput { from: added[0].clone(), to: added[1].clone(), label: Some("again".into()), ..Default::default() }] }], "agent").unwrap();
        assert_eq!(c.edges.len(), 2);
        assert_eq!(c.edges[0].label.as_deref(), Some("again"));
        c.validate().unwrap();
        c.apply_ops(vec![Op::Remove { ids: vec![added[1].clone()] }], "agent").unwrap();
        assert!(c.edges.is_empty());
        assert!(c.apply_ops(vec![Op::Add { items: vec![ItemInput { kind: Some("image".into()), ..Default::default() }], edges: vec![] }], "agent").is_ok());
        assert!(c.validate().is_err());
    }

    #[test]
    fn restored_items_keep_agent_authorship_but_agents_cannot_claim_a_person() {
        let mut c = Canvas::default();
        let ops = parse_ops(&json!({ "op": "add", "items": [{ "id": "s", "kind": "sticky", "text": "hi", "by": "agent" }, { "id": "t", "kind": "sticky", "text": "me", "by": "person" }] })).unwrap();
        c.apply_ops(ops, "person").unwrap();
        assert_eq!((c.items[0].by.as_str(), c.items[1].by.as_str()), ("agent", "person"));
        let mut d = Canvas::default();
        d.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "sticky", "text": "hi", "by": "person" }] })).unwrap(), "agent").unwrap();
        assert_eq!(d.items[0].by, "agent");
        let raw = Canvas::from_raw(&json!({ "items": [{ "kind": "note", "text": "x", "by": "agent" }] }), "person").unwrap();
        assert_eq!(raw.items[0].by, "person");
    }

    #[test]
    fn refuses_bad_items_and_reads_ops() {
        let mut c = Canvas::default();
        assert!(c.apply_ops(vec![Op::Add { items: vec![ItemInput { kind: Some("html".into()), ..Default::default() }], edges: vec![] }], "agent").is_err());
        let ops = parse_ops(&json!([{ "op": "add", "items": [{ "kind": "ref", "target": "quest:12345678" }, { "kind": "sticky", "text": "hi", "color": "rose" }] }])).unwrap();
        c.apply_ops(ops, "person").unwrap();
        c.validate().unwrap();
        assert_eq!(c.items[1].by, "person");
        let bad = parse_ops(&json!({ "op": "add", "items": [{ "kind": "ref", "target": "javascript:alert(1)" }] })).unwrap();
        let mut d = Canvas::default();
        d.apply_ops(bad, "agent").unwrap();
        assert!(d.validate().is_err());
        let mut e = Canvas::default();
        e.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "sticky", "text": "x", "color": "red" }] })).unwrap(), "agent").unwrap();
        assert!(e.validate().is_err());
        assert!(parse_ops(&json!({ "op": "explode" })).is_err());
    }

    #[test]
    fn ink_is_stored_relative_and_summary_reads_in_order() {
        let mut c = Canvas::default();
        c.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "ink", "points": [[100.0, 100.0], [140.0, 180.0]] }] })).unwrap(), "person").unwrap();
        assert_eq!((c.items[0].x, c.items[0].y), (92.0, 92.0));
        assert_eq!(c.items[0].points.as_ref().unwrap()[0], [8.0, 8.0]);
        let upload = Uuid::new_v4();
        c.apply_ops(
            parse_ops(&json!({ "op": "add", "items": [
                { "kind": "image", "upload_id": upload, "caption": "the look", "x": 0, "y": 0 },
                { "kind": "note", "text": "See report:abcdef12", "x": 0, "y": 500 }
            ] }))
            .unwrap(),
            "agent",
        )
        .unwrap();
        c.validate().unwrap();
        let s = c.summary();
        assert!(s.find(&format!("![the look](/api/world/uploads/{upload})")).unwrap() < s.find("report:abcdef12").unwrap());
        assert!(c.outline().contains("ink"));
        let mut big = Canvas::default();
        let many: Vec<ItemInput> = (0..MAX_ITEMS + 1).map(|i| note(&format!("n{i}"))).collect();
        big.apply_ops(vec![Op::Add { items: many, edges: vec![] }], "agent").unwrap();
        assert!(big.validate().is_err());
    }

    #[test]
    fn terminal_embeds_accept_full_uuids_and_hex_prefixes() {
        let full = Uuid::new_v4().to_string();
        let prefix = &full[..8];
        assert_eq!(terminal_target_parts(&full), Some((full.as_str(), None)));
        assert_eq!(terminal_target_parts(&format!("{full}/shell-1")), Some((full.as_str(), Some("shell-1"))));
        assert_eq!(terminal_target_parts(prefix), Some((prefix, None)));
        assert_eq!(terminal_target_parts(&format!("{prefix}/dev")), Some((prefix, Some("dev"))));
        assert_eq!(terminal_target_parts("1234567"), None);
        assert_eq!(terminal_target_parts("zzzzzzzz"), None);
        assert_eq!(terminal_target_parts(&format!("{prefix}/bad/shell")), None);
        assert!(embed_problem(&Embed { kind: "terminal".into(), target: prefix.into() }).is_none());
        assert!(embed_problem(&Embed { kind: "terminal".into(), target: format!("{prefix}/dev") }).is_none());
        assert!(embed_problem(&Embed { kind: "terminal".into(), target: "short".into() }).is_some());
    }

    #[tokio::test]
    async fn terminal_embed_prefixes_resolve_and_reject_foreign_or_ambiguous_devices() -> Result<()> {
        let Some(pool) = crate::test_db::connect_with_max(1).await? else {
            return Ok(());
        };
        let tag = Uuid::new_v4().simple().to_string();
        let org = crate::orgs::DEFAULT_ORG;
        let owner: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, active_org_id) VALUES ($1, 'Dev Owner', $2) RETURNING id")
            .bind(format!("term-owner-{tag}@example.com"))
            .bind(org)
            .fetch_one(&pool)
            .await?;
        let other: Uuid = sqlx::query_scalar("INSERT INTO users (email, name, active_org_id) VALUES ($1, 'Other Owner', $2) RETURNING id")
            .bind(format!("term-other-{tag}@example.com"))
            .bind(org)
            .fetch_one(&pool)
            .await?;
        let dev_a = Uuid::parse_str("aaaaaaaa-1111-4000-8000-000000000001").unwrap();
        let dev_b = Uuid::parse_str("aaaaaaaa-1111-4000-8000-000000000002").unwrap();
        let foreign = Uuid::new_v4();
        for (id, who, name) in [(dev_a, owner, "mac-a"), (dev_b, owner, "mac-b"), (foreign, other, "other-mac")] {
            sqlx::query("INSERT INTO world_runners (id, owner_user_id, name, platform, token_hash) VALUES ($1, $2, $3, 'macos', sha256(convert_to($4, 'UTF8'))) ON CONFLICT (id) DO UPDATE SET owner_user_id = $2")
                .bind(id)
                .bind(who)
                .bind(name)
                .bind(format!("{name}-{tag}"))
                .execute(&pool)
                .await?;
        }

        let mut conn = pool.acquire().await?;
        let before = Canvas::default();
        let mut resolved = Canvas::default();
        resolved.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "embed", "embed": { "kind": "terminal", "target": "aaaaaaaa-1111-4000-8000-000000000001/dev" } }] }))?, "agent")?;
        WorldStore::check_canvas_embeds(&mut conn, owner, Some(org), &mut resolved, &before).await?;
        assert_eq!(resolved.items[0].embed.as_ref().unwrap().target, format!("{dev_a}/dev"));

        let mut unique_prefix = Canvas::default();
        let uniq = Uuid::new_v4();
        sqlx::query("INSERT INTO world_runners (id, owner_user_id, name, platform, token_hash) VALUES ($1, $2, 'uniq-mac', 'macos', sha256(convert_to($3, 'UTF8')))")
            .bind(uniq)
            .bind(owner)
            .bind(format!("uniq-{tag}"))
            .execute(&mut *conn)
            .await?;
        let prefix = &uniq.to_string()[..8];
        unique_prefix.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "embed", "embed": { "kind": "terminal", "target": format!("{prefix}/shell-1") } }] }))?, "agent")?;
        WorldStore::check_canvas_embeds(&mut conn, owner, Some(org), &mut unique_prefix, &before).await?;
        assert_eq!(unique_prefix.items[0].embed.as_ref().unwrap().target, format!("{uniq}/shell-1"));

        let mut ambiguous = Canvas::default();
        ambiguous.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "embed", "embed": { "kind": "terminal", "target": "aaaaaaaa" } }] }))?, "agent")?;
        assert!(WorldStore::check_canvas_embeds(&mut conn, owner, Some(org), &mut ambiguous, &before).await.is_err());

        let mut theirs = Canvas::default();
        let foreign_prefix = &foreign.to_string()[..8];
        theirs.apply_ops(parse_ops(&json!({ "op": "add", "items": [{ "kind": "embed", "embed": { "kind": "terminal", "target": foreign_prefix } }] }))?, "agent")?;
        assert!(WorldStore::check_canvas_embeds(&mut conn, owner, Some(org), &mut theirs, &before).await.is_err());

        sqlx::query("DELETE FROM world_runners WHERE id = ANY($1)").bind(vec![dev_a, dev_b, foreign, uniq]).execute(&mut *conn).await?;
        sqlx::query("DELETE FROM users WHERE id = ANY($1)").bind(vec![owner, other]).execute(&mut *conn).await?;
        Ok(())
    }
}
