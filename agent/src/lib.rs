extern crate self as loka_agent;

#[cfg(test)]
mod test_env;
#[cfg(test)]
fn passed_on_to_clis(_: &str) -> bool {
    false
}

#[path = "world/prompts.rs"]
pub mod prompts;

#[path = "world/feeds_tools.rs"]
mod feeds_tools;

#[path = "world/items_tools.rs"]
mod items_tools;

#[path = "world/loka_tools.rs"]
mod loka_tools;

#[path = "world/music_tools.rs"]
mod music_tools;
#[path = "world/browser_tools.rs"]
mod browser_tools;
#[path = "world/tabs_tools.rs"]
mod tabs_tools;
#[path = "world/connections_tools.rs"]
mod connections_tools;

#[path = "world/reports_tools.rs"]
mod reports_tools;

#[path = "world/canvas_tools.rs"]
mod canvas_tools;

#[path = "world/practice_tools.rs"]
mod practice_tools;

#[path = "world/teams_tools.rs"]
mod teams_tools;

#[path = "world/tool_catalog.rs"]
pub mod tool_catalog;

#[path = "world/mcp/mod.rs"]
pub mod mcp;

#[path = "world/hooks.rs"]
pub mod hooks;

#[path = "world/quests.rs"]
pub mod quests;

#[path = "world/runner_server.rs"]
pub mod runner_server;

#[path = "remote_runner/t3/mod.rs"]
pub mod t3;
