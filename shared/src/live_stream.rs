use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::redaction::Redactor;

pub const EVENT: &str = "run.live";
pub const MAX_FRAME_BYTES: usize = 3_500;
pub const MAX_BATCH_FRAMES: usize = 20;
pub const COALESCE_WINDOW_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveKind {
    Thinking,
    Submessage,
    Text,
}

impl LiveKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LiveKind::Thinking => "thinking",
            LiveKind::Submessage => "submessage",
            LiveKind::Text => "text",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveFrame {
    pub kind: LiveKind,
    pub block_id: u32,
    pub seq: u32,
    #[serde(default)]
    pub delta: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerLiveFrames {
    pub frames: Vec<LiveFrame>,
}

#[derive(Debug, Clone, Default)]
pub struct LiveTarget {
    pub run_kind: String,
    pub chat: bool,
    pub chat_surface: Option<String>,
    pub quick_session_id: Option<Uuid>,
    pub reply_to: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLivePayload {
    pub kind: LiveKind,
    pub run_kind: String,
    pub block_id: u32,
    pub seq: u32,
    pub delta: String,
    pub done: bool,
    pub started_at_ms: u64,
    pub chat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_session_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<Uuid>,
}

impl LiveFrame {
    pub fn live_payload(&self, target: &LiveTarget) -> RunLivePayload {
        RunLivePayload {
            kind: self.kind,
            run_kind: target.run_kind.clone(),
            block_id: self.block_id,
            seq: self.seq,
            delta: self.delta.clone(),
            done: self.done,
            started_at_ms: self.started_at_ms,
            chat: target.chat,
            chat_surface: target.chat_surface.clone(),
            duration_ms: self.duration_ms,
            quick_session_id: target.quick_session_id,
            reply_to: target.reply_to,
        }
    }

    pub fn payload(&self, target: &LiveTarget) -> Value {
        serde_json::to_value(self.live_payload(target)).unwrap_or_else(|_| json!({}))
    }
    pub fn redacted(&self, redactor: &Redactor) -> Self {
        let mut copy = self.clone();
        copy.delta = truncate_utf8(&redactor.redact(&self.delta), MAX_FRAME_BYTES);
        copy
    }
}

pub async fn broadcast(
    store: &crate::world::WorldStore,
    agent_id: Uuid,
    session_id: Option<Uuid>,
    run_id: Uuid,
    ctx: &crate::world::RunLiveContext,
    redactor: &Redactor,
    frames: Vec<LiveFrame>,
) {
    if !ctx.owner_allowed() {
        return;
    }
    let Some(owner_id) = ctx.owner_user_id else {
        return;
    };
    for frame in frames.into_iter().take(MAX_BATCH_FRAMES) {
        let clean = frame.redacted(redactor);
        if clean.delta.is_empty() && !clean.done {
            continue;
        }
        let mut event = crate::world::NewEvent::new(EVENT)
            .agent(agent_id)
            .run(run_id)
            .task(ctx.task_id)
            .actor(Some(owner_id))
            .payload(clean.payload(&ctx.target));
        if let Some(sid) = session_id {
            event = event.session(sid);
        }
        let _ = crate::signals::send(store.pool(), event, ctx.org_id).await;
    }
}

pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

pub fn chunk_utf8(text: &str, max_bytes: usize) -> Vec<String> {
    if text.is_empty() || max_bytes == 0 {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + max_bytes).min(text.len());
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = text[start..].chars().next().map(|c| start + c.len_utf8()).unwrap_or(text.len());
        }
        chunks.push(text[start..end].to_string());
        start = end;
    }
    chunks
}

pub fn plain_dashes(text: &str) -> String {
    if !text.contains('\u{2014}') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{2014}' {
            let need_before = out.chars().last().is_some_and(|p| !p.is_whitespace());
            let need_after = chars.peek().is_some_and(|n| !n.is_whitespace());
            if need_before {
                out.push(' ');
            }
            out.push('-');
            if need_after {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct StreamingRedactor {
    redactor: Redactor,
    pending: String,
}

impl StreamingRedactor {
    pub fn new(redactor: Redactor) -> Self {
        Self {
            redactor,
            pending: String::new(),
        }
    }

    pub fn push(&mut self, chunk: &str, done: bool) -> String {
        if !chunk.is_empty() {
            self.pending.push_str(chunk);
        }
        if self.pending.is_empty() {
            return String::new();
        }
        let redacted = self.redactor.redact(&self.pending);
        if done || self.redactor.values().is_empty() {
            self.pending.clear();
            return redacted;
        }
        let hold = self.suffix_prefix_len(&redacted);
        let split = redacted.len() - hold;
        let emit = redacted[..split].to_string();
        self.pending = redacted[split..].to_string();
        emit
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    fn suffix_prefix_len(&self, text: &str) -> usize {
        let max_hold = self.redactor.longest().saturating_sub(1).min(text.len());
        if max_hold == 0 {
            return 0;
        }
        let min_start = text.len() - max_hold;
        for (idx, _) in text.char_indices() {
            if idx < min_start {
                continue;
            }
            let suffix = &text[idx..];
            if self.redactor.values().iter().any(|secret| secret.starts_with(suffix)) {
                return suffix.len();
            }
        }
        0
    }
}

const CONTROL_TAGS: [&str; 4] = ["actions", "report", "verdict", "clarify"];
const REPLY_ACTION_TYPES: [&str; 4] = ["reply", "ask", "escalate", "drafts"];

#[derive(Debug, Clone, PartialEq, Eq)]
enum FilterMode {
    Prose,
    ControlSkip { close_tail: String },
    ActionsExtract(ActionsExtractor),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ActionsExtractor {
    depth: usize,
    in_string: bool,
    escape: bool,
    unicode_left: usize,
    unicode_buf: String,
    current_str: String,
    expect_colon: bool,
    expect_value: bool,
    active_key: Option<String>,
    action_type: Option<String>,
    pending_text: String,
    streaming_text: bool,
    captured_reply: bool,
    close_tail: String,
}

impl ActionsExtractor {
    fn feed_char(&mut self, c: char, out: &mut String) -> bool {
        self.close_tail.push(c);
        if self.close_tail.len() > 16 {
            let drop_to = self.close_tail.len() - 16;
            let mut cut = drop_to;
            while cut < self.close_tail.len() && !self.close_tail.is_char_boundary(cut) {
                cut += 1;
            }
            self.close_tail.drain(..cut);
        }
        if !self.in_string && self.close_tail.ends_with("-->") {
            return true;
        }
        if self.in_string {
            if self.unicode_left > 0 {
                self.unicode_buf.push(c);
                self.unicode_left -= 1;
                if self.unicode_left == 0 {
                    if let Ok(code) = u32::from_str_radix(&self.unicode_buf, 16) {
                        if let Some(decoded) = char::from_u32(code) {
                            self.push_string_char(decoded, out);
                        }
                    }
                    self.unicode_buf.clear();
                }
                return false;
            }
            if self.escape {
                self.escape = false;
                match c {
                    'n' => self.push_string_char('\n', out),
                    'r' => self.push_string_char('\r', out),
                    't' => self.push_string_char('\t', out),
                    '"' => self.push_string_char('"', out),
                    '\\' => self.push_string_char('\\', out),
                    '/' => self.push_string_char('/', out),
                    'u' => {
                        self.unicode_left = 4;
                        self.unicode_buf.clear();
                    }
                    other => self.push_string_char(other, out),
                }
                return false;
            }
            if c == '\\' {
                self.escape = true;
                return false;
            }
            if c == '"' {
                self.in_string = false;
                self.finish_string(out);
                return false;
            }
            self.push_string_char(c, out);
            return false;
        }
        match c {
            '{' => {
                self.depth += 1;
                if self.depth == 1 {
                    self.action_type = None;
                    self.pending_text.clear();
                    self.active_key = None;
                    self.expect_colon = false;
                    self.expect_value = false;
                    self.streaming_text = false;
                }
            }
            '}' => {
                if self.depth == 1 {
                    self.action_type = None;
                    self.pending_text.clear();
                    self.active_key = None;
                    self.expect_colon = false;
                    self.expect_value = false;
                    self.streaming_text = false;
                }
                self.depth = self.depth.saturating_sub(1);
            }
            '"' => {
                self.in_string = true;
                self.current_str.clear();
                self.streaming_text = self.depth == 1
                    && self.expect_value
                    && self.active_key.as_deref() == Some("text")
                    && !self.captured_reply
                    && self.action_type.as_deref().is_some_and(|t| REPLY_ACTION_TYPES.contains(&t));
            }
            ':' if self.depth == 1 && self.expect_colon => {
                self.expect_colon = false;
                self.expect_value = true;
            }
            ',' if self.depth == 1 => {
                self.active_key = None;
                self.expect_colon = false;
                self.expect_value = false;
            }
            c if c.is_whitespace() => {}
            _ if self.depth == 1 && self.expect_value => {
                self.expect_value = false;
                self.active_key = None;
            }
            _ => {}
        }
        false
    }

    fn push_string_char(&mut self, c: char, out: &mut String) {
        if self.streaming_text {
            out.push(c);
        } else if self.depth == 1 && self.expect_value && self.active_key.as_deref() == Some("text") && !self.captured_reply {
            self.pending_text.push(c);
        } else if self.depth == 1 {
            self.current_str.push(c);
        }
    }

    fn finish_string(&mut self, out: &mut String) {
        if self.depth != 1 {
            return;
        }
        if self.streaming_text {
            self.streaming_text = false;
            self.captured_reply = true;
            self.expect_value = false;
            self.active_key = None;
            return;
        }
        if self.expect_value {
            match self.active_key.as_deref() {
                Some("type") => {
                    let kind = std::mem::take(&mut self.current_str);
                    let is_reply = REPLY_ACTION_TYPES.contains(&kind.as_str());
                    self.action_type = Some(kind);
                    if is_reply && !self.captured_reply && !self.pending_text.is_empty() {
                        out.push_str(&self.pending_text);
                        self.pending_text.clear();
                        self.captured_reply = true;
                    } else if !is_reply {
                        self.pending_text.clear();
                    }
                }
                Some("text")
                    if self
                        .action_type
                        .as_deref()
                        .is_some_and(|t| !REPLY_ACTION_TYPES.contains(&t)) =>
                {
                    self.pending_text.clear();
                }
                _ => {}
            }
            self.expect_value = false;
            self.active_key = None;
        } else {
            self.active_key = Some(std::mem::take(&mut self.current_str));
            self.expect_colon = true;
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveTextFilter {
    mode: FilterMode,
    hold: String,
    emitted_any_prose: bool,
    extract_actions: bool,
}

impl LiveTextFilter {
    pub fn new(extract_actions: bool) -> Self {
        Self {
            mode: FilterMode::Prose,
            hold: String::new(),
            emitted_any_prose: false,
            extract_actions,
        }
    }

    pub fn reset(&mut self) {
        self.mode = FilterMode::Prose;
        self.hold.clear();
        self.emitted_any_prose = false;
    }

    pub fn push(&mut self, chunk: &str) -> String {
        let mut raw_out = String::new();
        for c in chunk.chars() {
            match &mut self.mode {
                FilterMode::Prose => {
                    self.hold.push(c);
                    self.drain_prose(&mut raw_out);
                }
                FilterMode::ControlSkip { close_tail } => {
                    close_tail.push(c);
                    if close_tail.len() > 16 {
                        let cut = close_tail.len() - 16;
                        let mut boundary = cut;
                        while boundary < close_tail.len() && !close_tail.is_char_boundary(boundary) {
                            boundary += 1;
                        }
                        close_tail.drain(..boundary);
                    }
                    if close_tail.ends_with("-->") {
                        self.mode = FilterMode::Prose;
                    }
                }
                FilterMode::ActionsExtract(extractor) => {
                    if extractor.feed_char(c, &mut raw_out) {
                        self.mode = FilterMode::Prose;
                    }
                }
            }
        }
        plain_dashes(&raw_out)
    }

    pub fn finish(&mut self) -> String {
        if matches!(self.mode, FilterMode::Prose) && !self.hold.is_empty() {
            let tail = std::mem::take(&mut self.hold);
            if !tail.trim().is_empty() {
                self.emitted_any_prose = true;
            }
            return plain_dashes(&tail);
        }
        String::new()
    }

    fn drain_prose(&mut self, out: &mut String) {
        loop {
            if self.hold.is_empty() {
                return;
            }
            if !self.emitted_any_prose {
                let trimmed = self.hold.trim_start();
                if trimmed.is_empty() {
                    if self.hold.len() > 16 {
                        out.push_str(&self.hold);
                        self.hold.clear();
                    }
                    return;
                }
                if self.extract_actions && could_be_bare_actions_json(trimmed) {
                    if is_confirmed_bare_actions_json(trimmed) {
                        let buffered = std::mem::take(&mut self.hold);
                        let mut extractor = ActionsExtractor::default();
                        for ch in buffered.chars() {
                            if extractor.feed_char(ch, out) {
                                return;
                            }
                        }
                        self.mode = FilterMode::ActionsExtract(extractor);
                        return;
                    }
                    return;
                }
            }
            let Some(lt) = self.hold.find('<') else {
                let text = std::mem::take(&mut self.hold);
                if !text.trim().is_empty() {
                    self.emitted_any_prose = true;
                }
                out.push_str(&text);
                return;
            };
            if lt > 0 {
                let prefix = self.hold[..lt].to_string();
                self.hold.drain(..lt);
                if !prefix.trim().is_empty() {
                    self.emitted_any_prose = true;
                }
                out.push_str(&prefix);
            }
            match match_control_opener(&self.hold) {
                OpenerMatch::None => {
                    let ch = self.hold.remove(0);
                    self.emitted_any_prose = true;
                    out.push(ch);
                }
                OpenerMatch::Partial => return,
                OpenerMatch::Matched(tag) => {
                    self.hold.clear();
                    if tag == "actions" && self.extract_actions && !self.emitted_any_prose {
                        self.mode = FilterMode::ActionsExtract(ActionsExtractor::default());
                    } else {
                        self.mode = FilterMode::ControlSkip {
                            close_tail: String::new(),
                        };
                    }
                    return;
                }
            }
        }
    }
}

fn could_be_bare_actions_json(trimmed: &str) -> bool {
    if !trimmed.starts_with('[') {
        return false;
    }
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).take(16).collect();
    let target = r#"[{"type":"#;
    target.starts_with(&compact) || compact.starts_with(target)
}

fn is_confirmed_bare_actions_json(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).take(16).collect();
    compact.starts_with(r#"[{"type":"#)
}

enum OpenerMatch {
    None,
    Partial,
    Matched(&'static str),
}

fn match_control_opener(text: &str) -> OpenerMatch {
    if !text.starts_with('<') {
        return OpenerMatch::None;
    }
    let opener = "<!--";
    if text.len() < opener.len() {
        return if opener.starts_with(text) {
            OpenerMatch::Partial
        } else {
            OpenerMatch::None
        };
    }
    if !text.starts_with(opener) {
        return OpenerMatch::None;
    }
    let after = &text[opener.len()..];
    let trimmed = after.trim_start_matches([' ', '\t', '\r', '\n']);
    if trimmed.is_empty() {
        return if after.len() <= 8 {
            OpenerMatch::Partial
        } else {
            OpenerMatch::None
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    for tag in CONTROL_TAGS {
        if let Some(rest) = lower.strip_prefix(tag) {
            if rest.is_empty() {
                return OpenerMatch::Partial;
            }
            if rest.starts_with(|c: char| c.is_whitespace() || c == '[' || c == '{' || c == '-') {
                return OpenerMatch::Matched(tag);
            }
        }
        if tag.starts_with(&lower) {
            return OpenerMatch::Partial;
        }
    }
    OpenerMatch::None
}

pub struct LiveCoalescer {
    run_kind: String,
    redactor: Redactor,
    next_block_id: u32,
    active: Option<ActiveBlock>,
    last_flush_ms: u64,
    last_text_block: Option<(u32, u32, u64)>,
}

struct ActiveBlock {
    id: u32,
    kind: LiveKind,
    seq: u32,
    started_at_ms: u64,
    buffer: String,
    filter: Option<LiveTextFilter>,
    redactor: StreamingRedactor,
    emitted_any: bool,
}

impl LiveCoalescer {
    pub fn new(run_kind: impl Into<String>, redactor: Redactor) -> Self {
        Self {
            run_kind: run_kind.into(),
            redactor,
            next_block_id: 1,
            active: None,
            last_flush_ms: 0,
            last_text_block: None,
        }
    }

    fn text_kind(&self) -> LiveKind {
        match self.run_kind.as_str() {
            "turn" | "quick" | "aside" => LiveKind::Text,
            _ => LiveKind::Submessage,
        }
    }

    fn extracts_actions(&self) -> bool {
        self.run_kind == "turn"
    }

    pub fn push_thinking(&mut self, text: &str, done: bool, now_ms: u64) -> Vec<LiveFrame> {
        self.push_kind(LiveKind::Thinking, text, done, now_ms)
    }

    pub fn push_submessage(&mut self, text: &str, done: bool, now_ms: u64) -> Vec<LiveFrame> {
        self.push_kind(LiveKind::Submessage, text, done, now_ms)
    }

    pub fn push_text(&mut self, text: &str, done: bool, now_ms: u64) -> Vec<LiveFrame> {
        let kind = self.text_kind();
        self.push_kind(kind, text, done, now_ms)
    }

    pub fn on_tool(&mut self, now_ms: u64) -> Vec<LiveFrame> {
        let mut out = self.close_active(now_ms);
        if let Some((block_id, next_seq, started_at_ms)) = self.last_text_block.take() {
            out.push(LiveFrame {
                kind: LiveKind::Submessage,
                block_id,
                seq: next_seq,
                delta: String::new(),
                done: true,
                started_at_ms,
                duration_ms: Some(now_ms.saturating_sub(started_at_ms)),
            });
        }
        out
    }
    pub fn demote_text_to_submessage(&mut self, now_ms: u64) -> Vec<LiveFrame> {
        let mut out = Vec::new();
        if let Some(active) = self.active.as_mut() {
            if active.kind == LiveKind::Text {
                active.kind = LiveKind::Submessage;
                if active.emitted_any {
                    out.extend(self.close_active(now_ms));
                }
                self.last_text_block = None;
                return out;
            }
        }
        if let Some((block_id, next_seq, started_at_ms)) = self.last_text_block.take() {
            out.push(LiveFrame {
                kind: LiveKind::Submessage,
                block_id,
                seq: next_seq,
                delta: String::new(),
                done: true,
                started_at_ms,
                duration_ms: Some(now_ms.saturating_sub(started_at_ms)),
            });
        }
        out
    }
    pub fn flush_due(&mut self, now_ms: u64) -> Vec<LiveFrame> {
        let Some(active) = &self.active else {
            return Vec::new();
        };
        if active.buffer.is_empty() {
            return Vec::new();
        }
        if now_ms.saturating_sub(self.last_flush_ms) < COALESCE_WINDOW_MS {
            return Vec::new();
        }
        self.flush_active(false, now_ms)
    }

    pub fn finish(&mut self, now_ms: u64) -> Vec<LiveFrame> {
        self.close_active(now_ms)
    }

    pub fn has_pending(&self) -> bool {
        self.active.as_ref().is_some_and(|b| !b.buffer.is_empty())
    }

    fn push_kind(&mut self, kind: LiveKind, text: &str, done: bool, now_ms: u64) -> Vec<LiveFrame> {
        let mut out = Vec::new();
        if self.active.as_ref().is_some_and(|b| b.kind != kind) {
            out.extend(self.close_active(now_ms));
        }
        if self.active.is_none() {
            if text.is_empty() && done {
                return out;
            }
            let id = self.next_block_id;
            self.next_block_id += 1;
            let filter = (kind != LiveKind::Thinking).then(|| LiveTextFilter::new(self.extracts_actions()));
            self.active = Some(ActiveBlock {
                id,
                kind,
                seq: 0,
                started_at_ms: now_ms,
                buffer: String::new(),
                filter,
                redactor: StreamingRedactor::new(self.redactor.clone()),
                emitted_any: false,
            });
            self.last_flush_ms = now_ms;
        }
        let filtered = {
            let block = self.active.as_mut().unwrap();
            let mut clean = match &mut block.filter {
                Some(filter) => {
                    let mut s = filter.push(text);
                    if done {
                        s.push_str(&filter.finish());
                    }
                    s
                }
                None => plain_dashes(text),
            };
            if !clean.is_empty() || done {
                clean = block.redactor.push(&clean, done);
            }
            clean
        };
        if !filtered.is_empty() {
            if let Some(block) = self.active.as_mut() {
                block.buffer.push_str(&filtered);
            }
        }
        if done {
            out.extend(self.flush_active(true, now_ms));
            self.active = None;
        } else if self.active.as_ref().is_some_and(|b| b.buffer.len() >= MAX_FRAME_BYTES)
            || now_ms.saturating_sub(self.last_flush_ms) >= COALESCE_WINDOW_MS
        {
            out.extend(self.flush_active(false, now_ms));
        }
        out
    }

    fn close_active(&mut self, now_ms: u64) -> Vec<LiveFrame> {
        let Some(mut block) = self.active.take() else {
            return Vec::new();
        };
        let mut tail = match &mut block.filter {
            Some(filter) => filter.finish(),
            None => String::new(),
        };
        tail = block.redactor.push(&tail, true);
        if !tail.is_empty() {
            block.buffer.push_str(&tail);
        }
        self.active = Some(block);
        let frames = self.flush_active(true, now_ms);
        self.active = None;
        frames
    }

    fn flush_active(&mut self, done: bool, now_ms: u64) -> Vec<LiveFrame> {
        let Some(block) = self.active.as_mut() else {
            return Vec::new();
        };
        let pending = std::mem::take(&mut block.buffer);
        if pending.is_empty() && !(done && block.emitted_any) {
            return Vec::new();
        }
        self.last_flush_ms = now_ms;
        let duration_ms = done.then(|| now_ms.saturating_sub(block.started_at_ms));
        if pending.is_empty() {
            block.seq += 1;
            if block.kind == LiveKind::Text {
                self.last_text_block = Some((block.id, block.seq + 1, block.started_at_ms));
            }
            return vec![LiveFrame {
                kind: block.kind,
                block_id: block.id,
                seq: block.seq,
                delta: String::new(),
                done: true,
                started_at_ms: block.started_at_ms,
                duration_ms,
            }];
        }
        let chunks = chunk_utf8(&pending, MAX_FRAME_BYTES);
        let total = chunks.len();
        let mut frames = Vec::with_capacity(total);
        for (i, delta) in chunks.into_iter().enumerate() {
            let is_last = i + 1 == total;
            block.seq += 1;
            block.emitted_any = true;
            frames.push(LiveFrame {
                kind: block.kind,
                block_id: block.id,
                seq: block.seq,
                delta,
                done: done && is_last,
                started_at_ms: block.started_at_ms,
                duration_ms: if done && is_last { duration_ms } else { None },
            });
        }
        if block.kind == LiveKind::Text {
            self.last_text_block = Some((block.id, block.seq + 1, block.started_at_ms));
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_strips_control_blocks_across_token_boundaries() {
        let mut filter = LiveTextFilter::new(true);
        let tokens = [
            "Checking ", "the logs now.\n", "<", "!--", " actions\n",
            "[{\"type\":\"reply\",\"text\":\"Checking the logs now.\"}]\nactions -->",
        ];
        let mut out = String::new();
        for tok in tokens {
            out.push_str(&filter.push(tok));
        }
        out.push_str(&filter.finish());
        assert_eq!(out, "Checking the logs now.\n");
    }

    #[test]
    fn filter_extracts_reply_text_from_actions_only_turn_without_raw_json() {
        let mut filter = LiveTextFilter::new(true);
        let input = "<!-- actions\n[{\"type\":\"status\",\"text\":\"Working\"},{\"type\":\"reply\",\"text\":\"Done! Opened PR #42\\nReady to merge.\"}]\nactions -->";
        let mut out = String::new();
        for ch in input.chars() {
            let piece = filter.push(&ch.to_string());
            assert!(!piece.contains("<!--") && !piece.contains("\"type\""), "leaked scaffolding: {piece:?}");
            out.push_str(&piece);
        }
        out.push_str(&filter.finish());
        assert_eq!(out, "Done! Opened PR #42\nReady to merge.");
    }

    #[test]
    fn filter_handles_text_before_type_in_actions_json() {
        let mut filter = LiveTextFilter::new(true);
        let input = r#"<!-- actions [{"text":"Ignored status","type":"status"},{"text":"Hello there","type":"reply"}] actions -->"#;
        let out = format!("{}{}", filter.push(input), filter.finish());
        assert_eq!(out, "Hello there");
    }

    #[test]
    fn filter_strips_report_and_verdict_blocks_and_preserves_angle_brackets() {
        let mut filter = LiveTextFilter::new(false);
        let input = "Found a < b and <div>ok</div>.\n<!-- report\n{\"status\":\"done\"}\nreport -->";
        let mut out = String::new();
        for chunk in input.as_bytes().chunks(3) {
            out.push_str(&filter.push(std::str::from_utf8(chunk).unwrap()));
        }
        out.push_str(&filter.finish());
        assert_eq!(out, "Found a < b and <div>ok</div>.\n");
    }

    #[test]
    fn streaming_redactor_never_leaks_secret_across_chunk_boundaries() {
        let secret = "sk-live-4f9a2c71d8e3b6a0";
        for split in 1..secret.len() {
            let mut sr = StreamingRedactor::new(Redactor::new([secret]));
            let a = format!("token is {}", &secret[..split]);
            let b = format!("{} done", &secret[split..]);
            let first = sr.push(&a, false);
            let second = sr.push(&b, true);
            assert_eq!(first, "token is ", "split {split} leaked in first: {first}");
            assert_eq!(format!("{first}{second}"), "token is [REDACTED] done");
        }
    }

    #[test]
    fn coalescer_batches_within_window_and_flushes_on_boundary_and_cap() {
        let mut coalescer = LiveCoalescer::new("task", Redactor::new(["sk-secret-99999999"]));
        assert!(coalescer.push_thinking("step 1 ", false, 100).is_empty());
        assert!(coalescer.push_thinking("sk-secret-", false, 200).is_empty());
        let flushed = coalescer.push_thinking("99999999 ok", false, 450);
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].kind, LiveKind::Thinking);
        assert_eq!(flushed[0].delta, "step 1 [REDACTED] ok");
        assert!(!flushed[0].done);

        let closed = coalescer.on_tool(900);
        assert_eq!(closed.len(), 1);
        assert!(closed[0].done);
        assert_eq!(closed[0].duration_ms, Some(800));

        let big = "a".repeat(MAX_FRAME_BYTES + 200);
        let frames = coalescer.push_text(&big, true, 1000);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].kind, LiveKind::Submessage);
        assert!(!frames[0].done);
        assert!(frames[1].done);
        assert_eq!(frames[0].delta.len() + frames[1].delta.len(), big.len());
    }

    #[test]
    fn coalescer_demotes_pre_tool_text_to_submessage_and_routes_direct_as_submessage() {
        let mut turn = LiveCoalescer::new("turn", Redactor::new::<&str>([]));
        let first = turn.push_text("Let me check that file.", true, 100);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].kind, LiveKind::Text);
        let block_id = first[0].block_id;

        let demoted = turn.on_tool(200);
        assert_eq!(demoted.len(), 1);
        assert_eq!(demoted[0].block_id, block_id);
        assert_eq!(demoted[0].kind, LiveKind::Submessage);
        assert!(demoted[0].done);
        assert!(demoted[0].delta.is_empty());

        let final_reply = turn.push_text("Here is the answer.", true, 300);
        assert_eq!(final_reply.len(), 1);
        assert_eq!(final_reply[0].kind, LiveKind::Text);
        assert_ne!(final_reply[0].block_id, block_id);

        let mut direct = LiveCoalescer::new("direct", Redactor::new::<&str>([]));
        let direct_frames = direct.push_text("Working in folder.", true, 100);
        assert_eq!(direct_frames.len(), 1);
        assert_eq!(direct_frames[0].kind, LiveKind::Submessage);

        let payload = final_reply[0].payload(&LiveTarget {
            run_kind: "turn".into(),
            chat: true,
            chat_surface: Some("main".into()),
            quick_session_id: None,
            reply_to: None,
        });
        assert_eq!(payload["chat_surface"], json!("main"));
        assert_eq!(payload["chat"], json!(true));
    }

    #[test]
    fn coalescer_demote_text_to_submessage_flips_unflushed_and_demotes_flushed_blocks() {
        let mut unflushed = LiveCoalescer::new("turn", Redactor::new::<&str>([]));
        assert!(unflushed.push_text("I'll check T3 Code.", false, 100).is_empty());
        assert!(unflushed.demote_text_to_submessage(105).is_empty());
        let closed = unflushed.finish(120);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].kind, LiveKind::Submessage);
        assert_eq!(closed[0].delta, "I'll check T3 Code.");
        assert!(closed[0].done);

        let mut flushed = LiveCoalescer::new("turn", Redactor::new::<&str>([]));
        assert!(flushed.push_text("I'll check ", false, 100).is_empty());
        let first = flushed.push_text("T3 Code.", false, 450);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].kind, LiveKind::Text);
        let demoted = flushed.demote_text_to_submessage(460);
        assert_eq!(demoted.len(), 1);
        assert_eq!(demoted[0].block_id, first[0].block_id);
        assert_eq!(demoted[0].kind, LiveKind::Submessage);
        assert!(demoted[0].done);
    }
}
