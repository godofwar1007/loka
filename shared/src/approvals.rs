use crate::world::WorldRule;

pub const ENV: &str = "LOKA_APPROVED_ACTIONS";
pub const SCOPE: &str = "allow";
const MAX_BYTES: usize = 48_000;

pub const SUMMARY_CHARS: usize = 140;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalIndex {
    pub id: uuid::Uuid,
    pub summary: String,
}

pub struct Approved {
    pub actions: Vec<String>,
    pub left_out: usize,
    pub overflow: Vec<ApprovalIndex>,
}

pub fn summary_line(body: &str) -> String {
    let first = body.trim().lines().next().unwrap_or_default().trim();
    let sentence = first.find(". ").map(|end| &first[..=end]).unwrap_or(first);
    if sentence.chars().count() <= SUMMARY_CHARS {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(SUMMARY_CHARS).collect();
    let words = cut.rsplit_once(' ').map(|(head, _)| head).unwrap_or(&cut);
    format!("{}...", words.trim_end_matches([',', ';', ':', ' ']))
}

pub fn from_rules(rules: &[WorldRule]) -> Approved {
    from_rules_with_brief(rules, None)
}

pub fn from_rules_with_brief(rules: &[WorldRule], brief: Option<&str>) -> Approved {
    let mut approvals: Vec<&WorldRule> = rules.iter().filter(|rule| rule.enabled && rule.scope == SCOPE && !rule.body.trim().is_empty()).collect();
    let brief_lower = brief.map(str::to_ascii_lowercase);
    let cited = |rule: &WorldRule| -> bool {
        let Some(text) = brief_lower.as_deref() else { return false };
        let id = rule.id.to_string();
        text.contains(&id) || text.contains(&id[..8])
    };
    let mut ordered = approvals.clone();
    ordered.sort_by(|a, b| {
        cited(b)
            .cmp(&cited(a))
            .then(b.updated_at.cmp(&a.updated_at))
            .then(b.created_at.cmp(&a.created_at))
    });
    let kept = within_budget(ordered.iter().map(|rule| rule.body.as_str()));
    let fits: std::collections::HashSet<uuid::Uuid> = ordered.iter().zip(kept.fitted).filter(|(_, fits)| *fits).map(|(rule, _)| rule.id).collect();
    let overflow: Vec<ApprovalIndex> = approvals
        .iter()
        .filter(|rule| !fits.contains(&rule.id))
        .map(|rule| ApprovalIndex { id: rule.id, summary: summary_line(&rule.body) })
        .collect();
    approvals.retain(|rule| fits.contains(&rule.id));
    Approved {
        actions: approvals.iter().map(|rule| rule.body.trim().to_string()).collect(),
        left_out: kept.left_out,
        overflow,
    }
}
struct Budgeted {
    fitted: Vec<bool>,
    left_out: usize,
}

fn within_budget<'a>(bodies: impl Iterator<Item = &'a str>) -> Budgeted {
    let mut used = 0;
    let mut budgeted = Budgeted { fitted: Vec::new(), left_out: 0 };
    for body in bodies.map(str::trim) {
        let fits = !body.is_empty() && used + body.len() <= MAX_BYTES;
        if fits {
            used += body.len();
        } else if !body.is_empty() {
            budgeted.left_out += 1;
        }
        budgeted.fitted.push(fits);
    }
    budgeted
}

pub fn classifier_entry(action: &str) -> String {
    format!(
        "Owner Approved: the person who owns this agent saved this as a standing approval, so it counts as their explicit request whenever the task needs it: {}. This approval covers only the action it names; every rule about credentials, sensitive data and exfiltration still applies to what the action touches.",
        action.trim().trim_end_matches('.')
    )
}

pub fn parse_env(value: &str) -> Vec<String> {
    let actions = serde_json::from_str::<Vec<String>>(value).unwrap_or_default();
    let fitted = within_budget(actions.iter().map(String::as_str)).fitted;
    actions.into_iter().zip(fitted).filter(|(_, fits)| *fits).map(|(action, _)| action.trim().to_string()).collect()
}

pub fn domains_from_env(value: &str) -> Vec<String> {
    domains_from_actions(&parse_env(value))
}

const INTERNAL_TLDS: &[&str] = &["local", "localhost", "internal", "lan", "arpa", "localdomain", "test", "invalid", "example"];

const FILE_EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "rb", "go", "java", "kt", "swift", "c", "h", "cpp", "hpp", "cs", "php",
    "sh", "bash", "zsh", "fish", "sql", "json", "toml", "yaml", "yml", "xml", "html", "htm", "css", "scss", "md", "txt", "log",
    "csv", "tsv", "env", "lock", "bak", "tmp", "swp", "cfg", "conf", "ini", "pem", "key", "pub", "crt", "cer", "p12", "sock",
    "pid", "db", "sqlite", "png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "pdf", "zip", "tar", "gz", "tgz", "bz2", "xz",
    "dmg", "pkg", "app", "exe", "dll", "dylib", "so", "wasm", "bin", "out", "map", "min", "plist", "xcodeproj", "pbxproj",
    "gradle", "mod", "sum",
];

fn clean_domain_candidate(raw: &str, from_url: bool) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | ':' | '.'));
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    let without_port = match trimmed.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => trimmed,
    };
    let lower = without_port.to_ascii_lowercase();
    let labels: Vec<&str> = lower.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    let (wildcard, rest) = if labels[0] == "*" {
        if labels.len() < 3 {
            return None;
        }
        (true, &labels[1..])
    } else {
        (false, labels.as_slice())
    };
    for label in rest {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return None;
        }
    }
    let tld = *rest.last()?;
    if tld.len() < 2 || tld.len() > 24 || !tld.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    if INTERNAL_TLDS.contains(&tld) {
        return None;
    }
    if !from_url && FILE_EXTENSIONS.contains(&tld) {
        return None;
    }
    if wildcard {
        Some(format!("*.{}", rest.join(".")))
    } else {
        Some(rest.join("."))
    }
}

fn is_limits_boundary(line: &str) -> bool {
    let lower = line.trim_start().to_ascii_lowercase();
    ["limits:", "limit:", "restrictions:", "restriction:", "do not:", "never:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn before_inline_limits(line: &str) -> &str {
    let lower = line.to_ascii_lowercase();
    for marker in [" limits:", " restrictions:"] {
        if let Some(pos) = lower.find(marker) {
            return &line[..pos];
        }
    }
    line
}

fn clause_is_negated(clause: &str) -> bool {
    clause
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '\'')
        .any(|word| {
            matches!(
                word.to_ascii_lowercase().as_str(),
                "never"
                    | "not"
                    | "no"
                    | "don't"
                    | "dont"
                    | "cannot"
                    | "can't"
                    | "cant"
                    | "forbid"
                    | "forbidden"
                    | "disallow"
                    | "disallowed"
                    | "deny"
                    | "denied"
                    | "block"
                    | "blocked"
                    | "except"
                    | "without"
                    | "refuse"
                    | "prohibit"
                    | "prohibited"
                    | "skip"
                    | "exclude"
                    | "excluded"
                    | "nothing"
            )
        })
}

fn clause_has_write_intent(clause: &str) -> bool {
    let lower = clause.to_ascii_lowercase();
    if lower.contains("read-only") || lower.contains("read only") || lower.contains("readonly") {
        return false;
    }
    clause
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .any(|word| {
            matches!(
                word.to_ascii_lowercase().as_str(),
                "write"
                    | "writes"
                    | "writable"
                    | "writing"
                    | "create"
                    | "creates"
                    | "creating"
                    | "mkdir"
                    | "edit"
                    | "edits"
                    | "editing"
                    | "modify"
                    | "modifies"
                    | "modifying"
                    | "save"
                    | "saves"
                    | "saving"
                    | "copy"
                    | "copies"
                    | "copying"
                    | "cp"
                    | "install"
                    | "installs"
                    | "installing"
                    | "delete"
                    | "deletes"
                    | "deleting"
                    | "remove"
                    | "removes"
                    | "removing"
                    | "rm"
                    | "clean"
                    | "cleans"
                    | "cleaning"
                    | "move"
                    | "moves"
                    | "moving"
                    | "mv"
                    | "touch"
                    | "update"
                    | "updates"
                    | "updating"
                    | "stage"
                    | "staging"
                    | "init"
                    | "commit"
                    | "read-write"
                    | "readwrite"
            )
        })
}
fn clause_has_read_intent(clause: &str) -> bool {
    let lower = clause.to_ascii_lowercase();
    if lower.contains("read-only") || lower.contains("read only") || lower.contains("readonly") {
        return true;
    }
    clause
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .any(|word| matches!(word.to_ascii_lowercase().as_str(), "read" | "reads" | "reading" | "open" | "access" | "use" | "point" | "load"))
}

fn clean_readable_adc_candidate(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | ':'))
        .trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return None;
    }
    if trimmed.contains("://")
        || trimmed.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\0')
        })
    {
        return None;
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("$HOME/") {
        format!("~/{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("${HOME}/") {
        format!("~/{rest}")
    } else {
        trimmed.to_string()
    };
    let path = normalized.trim_end_matches('/');
    if path.is_empty() || path.contains('$') {
        return None;
    }
    let sub = if let Some(rest) = path.strip_prefix("~/") {
        if rest.contains('~') {
            return None;
        }
        rest
    } else {
        let rest = path.strip_prefix("/Users/").or_else(|| path.strip_prefix("/home/"))?;
        if path.contains('~') {
            return None;
        }
        let (user, sub) = rest.split_once('/')?;
        if user.is_empty() || user.starts_with('.') || user == ".." {
            return None;
        }
        sub
    };
    let mut parts = sub.split('/');
    if parts.next() != Some(".config") {
        return None;
    }
    let dir = parts.next()?;
    let file = parts.next()?;
    if parts.next().is_some()
        || dir.is_empty()
        || dir.starts_with('.')
        || dir == ".."
        || dir.eq_ignore_ascii_case("gcloud")
        || file != "application_default_credentials.json"
    {
        return None;
    }
    Some(path.to_string())
}

pub fn readable_adc_paths_from_env(value: &str) -> Vec<String> {
    readable_adc_paths_from_actions(&parse_env(value))
}

pub fn readable_adc_paths_from_actions(actions: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for action in actions {
        for clause in allow_clauses(action) {
            if !clause_has_read_intent(clause) {
                continue;
            }
            for word in clause.split(|c: char| {
                c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`')
            }) {
                let word = word.trim();
                if word.is_empty() {
                    continue;
                }
                if let Some(path) = clean_readable_adc_candidate(word) {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn clean_path_components(rest: &str) -> Option<Vec<&str>> {
    if rest.is_empty() {
        return None;
    }
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.iter().any(|part| part.is_empty() || *part == "." || *part == ".." || part.starts_with('.')) {
        return None;
    }
    Some(parts)
}

fn safe_home_subpath(rest: &str) -> bool {
    let Some(parts) = clean_path_components(rest) else {
        return false;
    };
    !matches!(parts[0], "Library" | "Applications" | "bin" | "sbin")
}

pub fn safe_macos_app_bundle(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.contains('/')
        || name.contains("..")
        || !name.ends_with(".app")
        || name == ".app"
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !lower.starts_with("loka")
        && !lower.starts_with("karna")
        && !matches!(
            lower.as_str(),
            "safari.app" | "terminal.app" | "system settings.app" | "system preferences.app" | "keychain access.app"
        )
}

fn clean_writable_path_candidate(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | ':'))
        .trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return None;
    }
    if trimmed.contains("://")
        || trimmed.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\0')
        })
    {
        return None;
    }
    let normalized = if let Some(rest) = trimmed.strip_prefix("$HOME/") {
        format!("~/{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("${HOME}/") {
        format!("~/{rest}")
    } else {
        trimmed.to_string()
    };
    let path = normalized.trim_end_matches('/');
    if path.is_empty() || path == "/" || path == "~" || path.contains('$') {
        return None;
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if rest.contains('~') || !safe_home_subpath(rest) {
            return None;
        }
        return Some(path.to_string());
    }
    if path.contains('~') {
        return None;
    }
    if let Some(rest) = path.strip_prefix("/Users/").or_else(|| path.strip_prefix("/home/")) {
        let (user, sub) = rest.split_once('/')?;
        if user.is_empty() || user.starts_with('.') || user == ".." || !safe_home_subpath(sub) {
            return None;
        }
        return Some(path.to_string());
    }
    if let Some(rest) = path.strip_prefix("/Volumes/") {
        let (volume, sub) = rest.split_once('/')?;
        if volume.is_empty() || volume.starts_with('.') || volume == ".." || clean_path_components(sub).is_none() {
            return None;
        }
        return Some(path.to_string());
    }
    if let Some(rest) = path.strip_prefix("/Applications/") {
        if safe_macos_app_bundle(rest) {
            return Some(path.to_string());
        }
    }
    None
}

pub fn writable_paths_from_env(value: &str) -> Vec<String> {
    writable_paths_from_actions(&parse_env(value))
}

pub fn writable_paths_from_actions(actions: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for action in actions {
        for clause in allow_clauses(action) {
            if !clause_has_write_intent(clause) {
                continue;
            }
            for word in clause.split(|c: char| {
                c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`')
            }) {
                let word = word.trim();
                if word.is_empty() {
                    continue;
                }
                if let Some(path) = clean_writable_path_candidate(word) {
                    out.push(path);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn allow_clauses(action: &str) -> Vec<&str> {
    let mut clauses = Vec::new();
    for line in action.lines() {
        if is_limits_boundary(line) {
            break;
        }
        let trimmed = before_inline_limits(line);
        for semi in trimmed.split(';') {
            for sentence in semi.split(". ") {
                let sentence = sentence.trim();
                if !sentence.is_empty() && !clause_is_negated(sentence) {
                    clauses.push(sentence);
                }
            }
        }
    }
    clauses
}

pub fn domains_from_actions(actions: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for action in actions {
        for clause in allow_clauses(action) {
            for word in clause.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`')) {
                let word = word.trim();
                if word.is_empty() {
                    continue;
                }
                if let Some(rest) = word.strip_prefix("https://").or_else(|| word.strip_prefix("http://")) {
                    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
                    let host = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
                    if let Some(domain) = clean_domain_candidate(host, true) {
                        out.push(domain);
                    }
                    continue;
                }
                if word.starts_with('/') || word.starts_with("./") || word.starts_with("../") || word.starts_with("~/") || word.contains('/') || word.contains('@') {
                    continue;
                }
                if let Some(domain) = clean_domain_candidate(word, false) {
                    out.push(domain);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn rule(scope: &str, body: &str, enabled: bool) -> WorldRule {
        WorldRule { id: Uuid::new_v4(), user_id: None, scope: scope.into(), body: body.into(), enabled, position: 0, created_at: Utc::now(), updated_at: Utc::now(), github_repos: Vec::new(), agent_ids: Vec::new(), team_ids: Vec::new(), task_kinds: Vec::new(), default_key: None, stock: false, model: None, domain: None }
    }

    #[test]
    fn only_enabled_allow_rules_become_approvals() {
        let rules = [rule("allow", " Delete folders under /tmp the quest made ", true), rule("allow", "off", false), rule("work", "no comments", true)];
        assert_eq!(from_rules(&rules).actions, vec!["Delete folders under /tmp the quest made".to_string()]);
        assert_eq!(parse_env(&serde_json::to_string(&from_rules(&rules).actions).unwrap()), from_rules(&rules).actions);
        assert!(parse_env("not json").is_empty());
        assert!(classifier_entry("Run scripts in ./scripts.").contains("Run scripts in ./scripts. This approval"));
    }

    #[test]
    fn extracts_only_safe_public_domains_from_allow_rules() {
        let actions = vec![
            "Allow API calls to api.fal.ai, queue.fal.run:443, *.fal.media and https://huggingface.co/models.\nLimits: never call evil.com or https://blocked.org/api".to_string(),
            "Delete /tmp/build.tmp, edit config.json or main.rs; never call 169.254.169.254, metadata.local, *.com, user@example.org or denied.example.net. Do not contact forbidden.io; except skipped.dev".to_string(),
        ];
        assert_eq!(
            domains_from_actions(&actions),
            vec!["*.fal.media", "api.fal.ai", "huggingface.co", "queue.fal.run"]
        );
        let encoded = serde_json::to_string(&actions).unwrap();
        assert_eq!(domains_from_env(&encoded), domains_from_actions(&actions));
    }

    #[test]
    fn extracts_only_safe_explicit_writable_paths_from_allow_rules() {
        let actions = vec![
            "Castle local Godot repo: quests may (1) create and write inside ~/dev/castle only (mkdir -p ~/dev/castle, copy project files in); (2) copy Godot into /Applications/Godot.app; (3) save exports in /Volumes/Data/builds and $HOME/Projects/out.\nLimits: never write to ~/dev/other, ~/.ssh, ~/.aws, ~/.config/gcloud, /etc, or /Applications/Loka Pro.app".to_string(),
            "Read-only check on ~/dev/readonly and /Volumes/Data/ro. Run ~/tools/runner.sh without editing.".to_string(),
            "Write to /, ~, ~/, $HOME, ~/dev/*, ~/dev/../.ssh, ~/.ssh/id_ed25519, ~/.config/gcloud, ~/Library/Keychains, ~/Applications/x, ~/bin/tool, /etc/hosts, /tmp/loka-q-other, /var/folders/x/T/y, /Applications, /Applications/Loka.app, /Volumes/Data; never touch ~/dev/denied".to_string(),
        ];
        assert_eq!(
            writable_paths_from_actions(&actions),
            vec![
                "/Applications/Godot.app",
                "/Volumes/Data/builds",
                "~/Projects/out",
                "~/dev/castle",
            ]
        );
        let encoded = serde_json::to_string(&actions).unwrap();
        assert_eq!(writable_paths_from_env(&encoded), writable_paths_from_actions(&actions));
    }
    #[test]
    fn extracts_only_safe_non_gcloud_adc_paths_from_allow_rules() {
        let actions = vec![
            "Vertex login file for Vertex agents: quests may read the dedicated Google login file ~/.config/vertex-login/application_default_credentials.json. Loka's quest sandbox gives read-only access to that one file. Limits: never read or change ~/.config/gcloud/application_default_credentials.json or ~/.config/other/application_default_credentials.json".to_string(),
            "Read $HOME/.config/vertex-team/application_default_credentials.json and /Users/me/.config/alt-adc/application_default_credentials.json; never read ~/.config/blocked/application_default_credentials.json".to_string(),
            "May read ~/.config/gcloud/application_default_credentials.json, ~/.config/GCLOUD/application_default_credentials.json, ~/.config/vertex-login/other.json, ~/.config/../.ssh/id_ed25519, ~/.config/.hidden/application_default_credentials.json, ~/.config/a/b/application_default_credentials.json, /etc/application_default_credentials.json".to_string(),
        ];
        assert_eq!(
            readable_adc_paths_from_actions(&actions),
            vec![
                "/Users/me/.config/alt-adc/application_default_credentials.json",
                "~/.config/vertex-login/application_default_credentials.json",
                "~/.config/vertex-team/application_default_credentials.json",
            ]
        );
        let encoded = serde_json::to_string(&actions).unwrap();
        assert_eq!(readable_adc_paths_from_env(&encoded), readable_adc_paths_from_actions(&actions));
    }

    #[test]
    fn long_and_late_approvals_arrive_whole() {
        let long = format!("Run the restore steps {}", "on node a, then node b. ".repeat(100));
        let mut rules: Vec<WorldRule> = (0..60).map(|i| rule("allow", &format!("Approval number {i}"), true)).collect();
        rules.push(rule("allow", &long, true));
        let approved = from_rules(&rules);
        assert_eq!((approved.actions.len(), approved.left_out), (61, 0), "no count cap");
        assert_eq!(approved.actions.last(), Some(&long.trim().to_string()), "never cut inside a rule");
        assert_eq!(parse_env(&serde_json::to_string(&approved.actions).unwrap()), approved.actions);
        let huge: Vec<WorldRule> = (0..3).map(|i| rule("allow", &format!("{i}{}", "x".repeat(MAX_BYTES / 2)), true)).collect();
        let over = from_rules(&huge);
        assert_eq!((over.actions.len(), over.left_out), (1, 2), "whole rules until the budget, the rest counted");
    }

    #[test]
    fn a_full_budget_keeps_the_newest_approvals_in_their_order() {
        let base = Utc::now();
        let mut rules: Vec<WorldRule> = (0..4)
            .map(|i| {
                let mut r = rule("allow", &format!("{i}{}", "x".repeat(MAX_BYTES / 3)), true);
                r.created_at = base + chrono::Duration::seconds(i);
                r.updated_at = r.created_at;
                r
            })
            .collect();
        rules[0].updated_at = base + chrono::Duration::seconds(10);
        let kept = from_rules(&rules);
        let first: Vec<char> = kept.actions.iter().filter_map(|a| a.chars().next()).collect();
        assert_eq!(first, vec!['0', '3'], "the edited and the newest approvals win, listed in rule order");
        assert_eq!(kept.left_out, 2);
    }

    #[test]
    fn a_rule_reaches_only_the_agents_teams_and_repos_it_names() {
        use crate::world::{rules_for_main, rules_reaching, RulePlace};
        let (agent, other, team) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut fleet = rule("work", "Fleet only", true);
        fleet.team_ids = vec![team];
        let mut repo = rule("allow", "Merge in acme/api", true);
        repo.github_repos = vec!["acme/api".into()];
        let mut mine = rule("allow", "Restart node a", true);
        mine.agent_ids = vec![other];
        let everyone = rule("all", "Be brief", true);
        let rules = vec![fleet, repo, mine, everyone];
        let bodies = |rules: Vec<WorldRule>| rules.into_iter().map(|r| r.body).collect::<Vec<_>>();
        let teams = [team];
        assert_eq!(bodies(rules_reaching(rules.clone(), &RulePlace { agent, teams: &teams, repo: Some("ACME/api"), kind: Some("task"), domains: &[] })), vec!["Fleet only", "Merge in acme/api", "Be brief"]);
        assert_eq!(bodies(rules_reaching(rules.clone(), &RulePlace { agent, teams: &[], repo: None, kind: Some("task"), domains: &[] })), vec!["Be brief"]);
        assert_eq!(bodies(rules_reaching(rules.clone(), &RulePlace { agent: other, teams: &[], repo: Some("acme/web"), kind: Some("task"), domains: &[] })), vec!["Restart node a", "Be brief"]);
        assert_eq!(bodies(rules_for_main(rules.clone(), agent, &[])), vec!["Be brief"], "main turns exclude other agents' and repo-scoped approvals");
        assert_eq!(bodies(rules_for_main(rules, other, &[])), vec!["Restart node a", "Be brief"], "main turns keep approvals targeting that agent without a repo scope");
    }

    #[test]
    fn task_kind_and_org_wildcard_scope_rules_and_cited_approvals_beat_budget_overflow() {
        use crate::world::{rules_reaching, RulePlace};
        let agent = Uuid::new_v4();
        let mut org_rule = rule("work", "Fal org rule", true);
        org_rule.github_repos = vec!["acme/*".into()];
        let mut review_only = rule("work", "Review only rule", true);
        review_only.task_kinds = vec!["review".into()];
        let matched_task = rules_reaching(vec![org_rule.clone(), review_only.clone()], &RulePlace { agent, teams: &[], repo: Some("acme/infra"), kind: Some("task"), domains: &[] });
        assert_eq!(matched_task.iter().map(|r| r.body.as_str()).collect::<Vec<_>>(), vec!["Fal org rule"]);
        let matched_review = rules_reaching(vec![org_rule, review_only], &RulePlace { agent, teams: &[], repo: Some("acme/infra"), kind: Some("review"), domains: &[] });
        assert_eq!(matched_review.iter().map(|r| r.body.as_str()).collect::<Vec<_>>(), vec!["Fal org rule", "Review only rule"]);

        let base = Utc::now();
        let mut old_cited = rule("allow", &format!("Utah trial. {}", "u".repeat(19_980)), true);
        old_cited.updated_at = base;
        let mut newer_a = rule("allow", &format!("Newer A. {}", "a".repeat(19_980)), true);
        newer_a.updated_at = base + chrono::Duration::seconds(10);
        let mut newer_b = rule("allow", &format!("Newer B. {}", "b".repeat(19_980)), true);
        newer_b.updated_at = base + chrono::Duration::seconds(20);
        let brief = format!("Follow allow rule {}", &old_cited.id.to_string()[..8]);
        let approved = from_rules_with_brief(&[old_cited.clone(), newer_a.clone(), newer_b], Some(&brief));
        assert_eq!(approved.left_out, 1);
        assert_eq!(approved.overflow.len(), 1);
        assert_eq!(approved.overflow[0].id, newer_a.id);
        assert!(approved.actions.iter().any(|a| a.starts_with("Utah trial.")));
    }
}
