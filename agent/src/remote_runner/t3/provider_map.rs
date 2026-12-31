use std::collections::BTreeMap;

use loka_shared::backends::AGENT_CLIS;
use loka_shared::effort::{Effort, EffortCatalog};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedModel {
    pub id: String,
    pub label: String,
    pub aliases: Vec<String>,
    pub efforts: Vec<Effort>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedProvider {
    pub cli: String,
    pub instance_id: String,
    pub driver: String,
    pub ready: bool,
    pub models: Vec<MappedModel>,
}

#[derive(Debug, Clone)]
pub struct MappedCapabilities {
    pub backends: BTreeMap<String, bool>,
    pub models: BTreeMap<String, Vec<MappedModel>>,
    pub efforts: EffortCatalog,
    pub providers: Vec<MappedProvider>,
}

impl MappedCapabilities {
    pub fn to_capabilities_json(&self) -> Value {
        let mut backends = Map::new();
        for cli in AGENT_CLIS {
            let available = self.backends.get(cli).copied().unwrap_or(false);
            backends.insert(cli.to_string(), Value::Bool(available));
        }

        let mut models_obj = Map::new();
        for (cli, list) in &self.models {
            let pairs: Vec<Value> = list
                .iter()
                .map(|m| json!([m.id, m.label]))
                .collect();
            if !pairs.is_empty() {
                models_obj.insert(cli.clone(), Value::Array(pairs));
            }
        }

        let mut instances_obj = Map::new();
        for p in &self.providers {
            if p.ready {
                instances_obj
                    .entry(p.cli.clone())
                    .or_insert_with(|| Value::String(p.instance_id.clone()));
            }
        }

        let mut root = Map::new();
        root.insert("platform".to_string(), Value::String("t3code".to_string()));
        root.insert("backends".to_string(), Value::Object(backends));
        if !models_obj.is_empty() {
            root.insert("models".to_string(), Value::Object(models_obj));
        }
        let efforts_val = self.efforts.to_value();
        if efforts_val.as_object().is_some_and(|o| !o.is_empty()) {
            root.insert("efforts".to_string(), efforts_val);
        }
        if !instances_obj.is_empty() {
            root.insert("t3_instances".to_string(), Value::Object(instances_obj));
        }
        Value::Object(root)
    }
}
pub fn map_driver_to_cli(driver: &str) -> Option<&'static str> {
    loka_shared::backends::map_t3_driver_to_cli(driver)
}

pub fn map_server_config(server_config: &Value) -> MappedCapabilities {
    let mut backends: BTreeMap<String, bool> = AGENT_CLIS
        .iter()
        .map(|cli| ((*cli).to_string(), false))
        .collect();
    let mut models_by_cli: BTreeMap<String, Vec<MappedModel>> = BTreeMap::new();
    let mut efforts = EffortCatalog::default();
    let mut providers = Vec::new();

    let profiles = server_config
        .get("modelCapabilityProfiles")
        .and_then(Value::as_object);
    let raw_providers = server_config
        .get("providers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    for raw in raw_providers {
        let driver = raw
            .get("driver")
            .or_else(|| raw.get("provider"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(cli) = map_driver_to_cli(driver) else {
            continue;
        };

        let instance_id = raw
            .get("instanceId")
            .and_then(Value::as_str)
            .unwrap_or(driver)
            .to_string();
        let enabled = raw.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        let installed = raw
            .get("installed")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let status = raw
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("ready");
        let auth_status = raw
            .get("auth")
            .and_then(|a| a.get("status"))
            .and_then(Value::as_str);
        let ready = enabled
            && installed
            && matches!(status, "ready" | "warning")
            && auth_status != Some("unauthenticated");

        let mut mapped_models = Vec::new();
        if ready {
            backends.insert(cli.to_string(), true);
            if let Some(raw_models) = raw.get("models").and_then(Value::as_array) {
                for m in raw_models {
                    let Some(slug) = m
                        .get("slug")
                        .or_else(|| m.get("id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let label = m
                        .get("name")
                        .or_else(|| m.get("label"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(slug)
                        .to_string();
                    let aliases: Vec<String> = m
                        .get("aliases")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    let is_default = m
                        .get("isDefault")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let model_efforts = extract_model_efforts(m, profiles);
                    if !model_efforts.is_empty() {
                        efforts.insert_missing(cli, slug, &model_efforts);
                        for alias in &aliases {
                            efforts.insert_missing(cli, alias, &model_efforts);
                        }
                    }
                    let model_entry = MappedModel {
                        id: slug.to_string(),
                        label,
                        aliases,
                        efforts: model_efforts,
                        is_default,
                    };
                    let cli_list = models_by_cli.entry(cli.to_string()).or_default();
                    if !cli_list.iter().any(|existing| existing.id == model_entry.id) {
                        cli_list.push(model_entry.clone());
                    }
                    mapped_models.push(model_entry);
                }
            }
        }

        providers.push(MappedProvider {
            cli: cli.to_string(),
            instance_id,
            driver: driver.to_string(),
            ready,
            models: mapped_models,
        });
    }

    for list in models_by_cli.values_mut() {
        list.sort_by_key(|m| !m.is_default);
    }

    MappedCapabilities {
        backends,
        models: models_by_cli,
        efforts,
        providers,
    }
}

fn extract_model_efforts(
    model: &Value,
    profiles: Option<&Map<String, Value>>,
) -> Vec<Effort> {
    let Some(caps) = model.get("capabilities").and_then(Value::as_object) else {
        return Vec::new();
    };
    let descriptors = caps
        .get("optionDescriptors")
        .and_then(Value::as_array)
        .or_else(|| {
            let profile_id = caps.get("optionProfileId").and_then(Value::as_str)?;
            profiles?.get(profile_id)?.as_array()
        });
    let Some(descriptors) = descriptors else {
        return Vec::new();
    };
    for desc in descriptors {
        if desc.get("type").and_then(Value::as_str) != Some("select") {
            continue;
        }
        let is_reasoning_role = desc.get("role").and_then(Value::as_str) == Some("reasoning");
        let id = desc
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_reasoning_id = matches!(
            id.as_str(),
            "reasoningeffort"
                | "reasoning_effort"
                | "effort"
                | "thinkinglevel"
                | "thinking_level"
                | "thought_level"
                | "thoughtlevel"
        );
        if !(is_reasoning_role || is_reasoning_id) {
            continue;
        }
        let Some(options) = desc.get("options").and_then(Value::as_array) else {
            continue;
        };
        let parsed = Effort::parse_all(
            options
                .iter()
                .filter_map(|opt| opt.get("id").and_then(Value::as_str)),
        );
        if !parsed.is_empty() {
            return parsed;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_t3_server_config_providers_models_and_efforts_into_loka_capabilities() {
        let server_config = json!({
            "modelCapabilityProfiles": {
                "codex-default": [
                    {
                        "id": "reasoningEffort",
                        "label": "Reasoning effort",
                        "type": "select",
                        "role": "reasoning",
                        "options": [
                            { "id": "low", "label": "Low" },
                            { "id": "medium", "label": "Medium", "isDefault": true },
                            { "id": "high", "label": "High" },
                            { "id": "xhigh", "label": "Extra High" }
                        ]
                    }
                ]
            },
            "providers": [
                {
                    "instanceId": "claudeAgent:default",
                    "driver": "claudeAgent",
                    "enabled": true,
                    "installed": true,
                    "status": "ready",
                    "auth": { "status": "authenticated" },
                    "models": [
                        {
                            "slug": "claude-opus-4-6",
                            "name": "Claude Opus 4.6",
                            "aliases": ["opus"],
                            "isCustom": false,
                            "isDefault": false,
                            "capabilities": {
                                "optionDescriptors": [
                                    {
                                        "id": "effort",
                                        "label": "Effort",
                                        "type": "select",
                                        "options": [
                                            { "id": "low", "label": "Low" },
                                            { "id": "high", "label": "High" },
                                            { "id": "max", "label": "Max" }
                                        ]
                                    }
                                ]
                            }
                        },
                        {
                            "slug": "claude-sonnet-4-6",
                            "name": "Claude Sonnet 4.6",
                            "aliases": ["sonnet"],
                            "isCustom": false,
                            "isDefault": true,
                            "capabilities": null
                        }
                    ]
                },
                {
                    "instanceId": "codex:default",
                    "driver": "codex",
                    "enabled": true,
                    "installed": true,
                    "status": "ready",
                    "auth": { "status": "authenticated" },
                    "models": [
                        {
                            "slug": "gpt-5.4",
                            "name": "GPT-5.4",
                            "isCustom": false,
                            "isDefault": true,
                            "capabilities": { "optionProfileId": "codex-default" }
                        }
                    ]
                },
                {
                    "instanceId": "cursor:default",
                    "driver": "cursor",
                    "enabled": true,
                    "installed": true,
                    "status": "ready",
                    "auth": { "status": "unauthenticated" },
                    "models": [
                        { "slug": "composer-2.5", "name": "Composer 2.5", "isCustom": false, "capabilities": null }
                    ]
                },
                {
                    "instanceId": "opencode:default",
                    "driver": "opencode",
                    "enabled": false,
                    "installed": true,
                    "status": "disabled",
                    "auth": { "status": "unknown" },
                    "models": []
                },
                {
                    "instanceId": "gemini:default",
                    "driver": "gemini",
                    "enabled": true,
                    "installed": true,
                    "status": "ready",
                    "auth": { "status": "authenticated" },
                    "models": []
                }
            ]
        });

        let mapped = map_server_config(&server_config);
        assert_eq!(mapped.backends.get("claude"), Some(&true));
        assert_eq!(mapped.backends.get("codex"), Some(&true));
        assert_eq!(mapped.backends.get("cursor"), Some(&false));
        assert_eq!(mapped.backends.get("opencode"), Some(&false));
        assert_eq!(mapped.backends.get("omp"), Some(&false));

        let claude_models = &mapped.models["claude"];
        assert_eq!(claude_models[0].id, "claude-sonnet-4-6");
        assert_eq!(claude_models[1].id, "claude-opus-4-6");
        assert_eq!(
            mapped.efforts.get("claude", "claude-opus-4-6"),
            Some(vec![Effort::Low, Effort::High, Effort::Max])
        );
        assert_eq!(
            mapped.efforts.get("claude", "opus"),
            Some(vec![Effort::Low, Effort::High, Effort::Max])
        );
        assert_eq!(
            mapped.efforts.get("codex", "gpt-5.4"),
            Some(vec![Effort::Low, Effort::Medium, Effort::High, Effort::XHigh])
        );

        let caps = mapped.to_capabilities_json();
        assert_eq!(caps["platform"], "t3code");
        assert_eq!(caps["backends"]["claude"], true);
        assert_eq!(caps["backends"]["codex"], true);
        assert_eq!(caps["backends"]["cursor"], false);
        assert_eq!(caps["models"]["claude"][0], json!(["claude-sonnet-4-6", "Claude Sonnet 4.6"]));
        assert_eq!(caps["models"]["codex"][0], json!(["gpt-5.4", "GPT-5.4"]));
        assert_eq!(caps["t3_instances"]["claude"], "claudeAgent:default");
        assert_eq!(caps["t3_instances"]["codex"], "codex:default");

        let roundtrip = EffortCatalog::from_capabilities(&caps);
        assert_eq!(
            roundtrip.get("codex", "gpt-5.4"),
            Some(vec![Effort::Low, Effort::Medium, Effort::High, Effort::XHigh])
        );
    }

    #[test]
    fn maps_driver_aliases() {
        assert_eq!(map_driver_to_cli("claudeAgent"), Some("claude"));
        assert_eq!(map_driver_to_cli("claude-code"), Some("claude"));
        assert_eq!(map_driver_to_cli("codex"), Some("codex"));
        assert_eq!(map_driver_to_cli("cursor"), Some("cursor"));
        assert_eq!(map_driver_to_cli("opencode"), Some("opencode"));
        assert_eq!(map_driver_to_cli("gemini"), None);
    }
}
