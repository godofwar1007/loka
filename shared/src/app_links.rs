use uuid::Uuid;

pub fn app_url() -> String {
    std::env::var("WORLD_APP_URL")
        .ok()
        .map(|u| u.trim().trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "https://loka.ygpt.dev".into())
}

pub fn docs_url() -> String {
    std::env::var("WORLD_DOCS_URL")
        .ok()
        .map(|u| u.trim().trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "https://loka.ygpt.dev".into())
}

pub fn agent_url(slug: &str) -> String {
    format!("{}/app?agent={}", app_url(), urlencoding::encode(slug))
}

pub fn message_url(reference: &str) -> String {
    format!("{}/app?msg={}", app_url(), urlencoding::encode(reference))
}

pub fn quest_url(id: Uuid) -> String {
    format!("{}/app?quest={id}", app_url())
}

pub fn workshop_diff_url(session: Uuid) -> String {
    format!("{}/app?workbench={session}&diff={session}", app_url())
}

pub fn report_url(id: Uuid) -> String {
    format!("{}/app?report={id}", app_url())
}

pub fn workspace_url(id: Uuid) -> String {
    format!("{}/app?report={id}&workspace=1", app_url())
}

pub fn canvas_item_url(id: Uuid, item: &str) -> String {
    format!("{}/app?report={id}&item={}", app_url(), urlencoding::encode(item))
}

pub fn todo_url(id: Uuid) -> String {
    format!("{}/app?todo={id}", app_url())
}

pub fn list_url(id: Uuid) -> String {
    format!("{}/app?list={id}", app_url())
}

pub fn team_url(id: Uuid) -> String {
    format!("{}/app?team={id}", app_url())
}

pub fn region_url(id: Uuid) -> String {
    format!("{}/app?region={id}", app_url())
}

pub fn place_url(id: Uuid) -> String {
    format!("{}/app?place={id}", app_url())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_links_on_the_app_url() {
        let id = Uuid::nil();
        assert!(report_url(id).ends_with(&format!("/app?report={id}")));
        assert!(workspace_url(id).ends_with(&format!("/app?report={id}&workspace=1")));
        assert!(agent_url("ada lovelace").ends_with("/app?agent=ada%20lovelace"));
        assert!(message_url("ch12").ends_with("/app?msg=ch12"));
        assert!(workshop_diff_url(id).ends_with(&format!("/app?workbench={id}&diff={id}")));
        assert!(canvas_item_url(id, "i1a2").ends_with(&format!("/app?report={id}&item=i1a2")));
        assert!(list_url(id).ends_with(&format!("/app?list={id}")));
        assert!(team_url(id).ends_with(&format!("/app?team={id}")));
        assert!(region_url(id).ends_with(&format!("/app?region={id}")));
        assert!(place_url(id).ends_with(&format!("/app?place={id}")));
    }
}
