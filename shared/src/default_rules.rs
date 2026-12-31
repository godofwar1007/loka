use chrono::{DateTime, TimeZone, Utc};
use uuid::Uuid;

use crate::world::WorldRule;

pub struct DefaultRule {
    pub key: &'static str,
    pub scope: &'static str,
    pub body: &'static str,
}

pub const DEFAULTS: &[DefaultRule] = &[
    DefaultRule { key: "edit_in_place", scope: "all", body: "Edit pages, notes, rules and skills in place. Never add \"update:\" sections; everything keeps its history." },
    DefaultRule { key: "plain_words", scope: "all", body: "Write plainly and briefly, with no filler. Docs and changelogs say how things work today, for the people who use them." },
    DefaultRule { key: "access_first", scope: "all", body: "Check what access you already have before asking for more." },
    DefaultRule { key: "long_in_pages", scope: "talk", body: "Put long results in a page and keep chat to a short status. Add to an existing page before starting a new one." },
    DefaultRule { key: "outside_names", scope: "talk", body: "Messages to people outside the team never name internal tools, systems or agents." },
    DefaultRule { key: "quiet_agents", scope: "talk", body: "Message other agents only when they need to act: no acknowledgements or FYIs." },
    DefaultRule { key: "watches_end", scope: "talk", body: "Give every watch and follow-up check an end, and remove it once the thing it watches is settled." },
    DefaultRule { key: "one_step", scope: "talk", body: "When a person must do something, prepare it so it is one command or one click." },
    DefaultRule { key: "save_corrections", scope: "talk", body: "When your person corrects a standing preference, call offer_rule with a short rule scoped to this agent or everyone." },
    DefaultRule { key: "verify_done", scope: "work", body: "Run the checks that cover your change before calling it done, and say what ran." },
    DefaultRule { key: "root_cause", scope: "work", body: "Fix the root cause, not one spot. If the same problem comes back twice, change the design." },
    DefaultRule { key: "only_what_asked", scope: "work", body: "Change only what the task needs: no extra helpers, refactors or test files nobody asked for." },
    DefaultRule { key: "blocked_route", scope: "work", body: "When blocked, try another allowed route first. Then report what is done, the one thing still needed and who must do it." },
];

const NAMESPACE: Uuid = Uuid::from_u128(0x6c6f_6b61_2d64_6566_6175_6c74_2d72_756c);

pub fn default_id(user: Uuid, org: Uuid, key: &str) -> Uuid {
    Uuid::new_v5(&NAMESPACE, format!("{user}:{org}:{key}").as_bytes())
}

pub fn find(key: &str) -> Option<&'static DefaultRule> {
    DEFAULTS.iter().find(|rule| rule.key == key)
}

pub fn for_id(user: Uuid, org: Uuid, id: Uuid) -> Option<&'static DefaultRule> {
    DEFAULTS.iter().find(|rule| default_id(user, org, rule.key) == id)
}

fn released() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 0, 0, 0).single().unwrap_or_else(Utc::now)
}

pub fn stock_rule(user: Uuid, org: Uuid, rule: &DefaultRule, index: usize) -> WorldRule {
    WorldRule {
        id: default_id(user, org, rule.key),
        user_id: Some(user),
        scope: rule.scope.to_string(),
        body: rule.body.to_string(),
        enabled: true,
        position: -1000 + index as i32,
        created_at: released(),
        updated_at: released(),
        github_repos: Vec::new(),
        agent_ids: Vec::new(),
        team_ids: Vec::new(),
        task_kinds: Vec::new(),
        default_key: Some(rule.key.to_string()),
        stock: true,
        model: None,
        domain: None,
    }
}

pub fn with_defaults(mut rules: Vec<WorldRule>, owner: Option<Uuid>, org: Option<Uuid>) -> Vec<WorldRule> {
    let (Some(owner), Some(org)) = (owner, org) else {
        return rules;
    };
    let mut stock: Vec<WorldRule> = DEFAULTS
        .iter()
        .enumerate()
        .filter(|(_, rule)| !rules.iter().any(|row| row.user_id == Some(owner) && row.default_key.as_deref() == Some(rule.key)))
        .map(|(index, rule)| stock_rule(owner, org, rule, index))
        .collect();
    stock.append(&mut rules);
    stock
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_show_until_the_person_changes_one_and_stay_plain() {
        let owner = Uuid::new_v4();
        let org = Uuid::new_v4();
        let all = with_defaults(Vec::new(), Some(owner), Some(org));
        assert_eq!(all.len(), DEFAULTS.len());
        assert!(all.iter().all(|r| r.stock && r.enabled && r.user_id == Some(owner)));
        let mut changed = stock_rule(owner, org, &DEFAULTS[0], 0);
        changed.stock = false;
        changed.enabled = false;
        let merged = with_defaults(vec![changed.clone()], Some(owner), Some(org));
        assert_eq!(merged.len(), DEFAULTS.len(), "a changed default replaces its stock copy");
        assert!(merged.iter().any(|r| r.id == changed.id && !r.enabled));
        assert!(with_defaults(Vec::new(), None, Some(org)).is_empty(), "ownerless agents get no defaults");
        assert_ne!(default_id(owner, org, "plain_words"), default_id(Uuid::new_v4(), org, "plain_words"), "ids are per person");
        assert_ne!(default_id(owner, org, "plain_words"), default_id(owner, Uuid::new_v4(), "plain_words"), "ids are per org");
        assert_eq!(for_id(owner, org, default_id(owner, org, "root_cause")).map(|r| r.key), Some("root_cause"));
        for rule in DEFAULTS {
            assert!(!rule.body.contains('\u{2014}') && rule.body.len() < 160, "{}", rule.key);
            assert!(matches!(rule.scope, "all" | "talk" | "work"));
        }
    }
}
