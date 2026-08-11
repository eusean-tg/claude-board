//! Commands behind the Agents view.
//!
//! Every mutation does the same three things in the same order: write the row,
//! reconcile the watch, then tell the UI. The watch call is not optional — an
//! edited source that keeps tailing the old one is the bug this feature exists to
//! avoid — so it lives here rather than being left to the caller.

use crate::db::{
    self, ext_agents, ext_agents::AgentInput, ext_agents::ExtAgent, ext_agents::ExtAgentLog,
};
use crate::services::agent_watch;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// An agent row plus the one thing the database cannot answer: whether a tail is
/// attached to it right now.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    #[serde(flatten)]
    pub agent: ExtAgent,
    pub watching: bool,
}

fn view(agent: ExtAgent) -> AgentView {
    let watching = agent_watch::is_watching(agent.id);
    AgentView { agent, watching }
}

fn validate(input: &AgentInput) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("Name cannot be empty".into());
    }
    agent_watch::validate_source(&input.source_kind, &input.source)?;
    agent_watch::validate_pattern("Working pattern", &input.working_pattern)?;
    agent_watch::validate_pattern("Error pattern", &input.error_pattern)?;
    agent_watch::validate_pattern("Needs-help pattern", &input.help_pattern)?;
    agent_watch::validate_pattern("Done pattern", &input.done_pattern)?;
    agent_watch::validate_pattern("Action pattern", &input.action_pattern)?;
    Ok(())
}

/// Announces an agent to the UI. Sent for every mutation so open views converge
/// without polling.
fn emit_updated(app: &AppHandle, agent: &ExtAgent) {
    app.emit("agent:updated", view(agent.clone())).ok();
}

#[tauri::command]
pub fn list_ext_agents() -> Vec<AgentView> {
    ext_agents::list(&db::get_db())
        .into_iter()
        .map(view)
        .collect()
}

#[tauri::command]
pub fn get_ext_agent(id: i64) -> Option<AgentView> {
    ext_agents::get(&db::get_db(), id).map(view)
}

#[tauri::command]
pub fn create_ext_agent(app: AppHandle, input: AgentInput) -> Result<AgentView, String> {
    validate(&input)?;
    let db = db::get_db();
    let id = ext_agents::create(&db, &input).map_err(|e| {
        // The name is uniquely indexed, and a collision is the one failure here a
        // user can act on, so it is named rather than reported as a database error.
        if e.to_string().contains("UNIQUE") {
            format!("An agent named \"{}\" already exists", input.name.trim())
        } else {
            e.to_string()
        }
    })?;
    agent_watch::start(id);
    let agent = ext_agents::get(&db, id).ok_or("Agent disappeared after creation")?;
    emit_updated(&app, &agent);
    Ok(view(agent))
}

#[tauri::command]
pub fn update_ext_agent(app: AppHandle, id: i64, input: AgentInput) -> Result<AgentView, String> {
    validate(&input)?;
    let db = db::get_db();
    ext_agents::update(&db, id, &input).map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            format!("An agent named \"{}\" already exists", input.name.trim())
        } else {
            e.to_string()
        }
    })?;
    let agent = ext_agents::get(&db, id).ok_or("Agent not found")?;
    // Restart even when the source did not change: the patterns and the idle
    // window are compiled into the running watch, so an edit that only touched
    // those would otherwise take effect on the next app launch.
    if agent.enabled {
        agent_watch::restart(id);
    } else {
        agent_watch::stop(id);
    }
    emit_updated(&app, &agent);
    Ok(view(agent))
}

#[tauri::command]
pub fn pause_ext_agent(app: AppHandle, id: i64) -> Result<AgentView, String> {
    let db = db::get_db();
    agent_watch::stop(id);
    ext_agents::set_enabled(&db, id, false).map_err(|e| e.to_string())?;
    ext_agents::set_status(&db, id, agent_watch::PAUSED, "paused by you");
    let agent = ext_agents::get(&db, id).ok_or("Agent not found")?;
    emit_updated(&app, &agent);
    Ok(view(agent))
}

#[tauri::command]
pub fn resume_ext_agent(app: AppHandle, id: i64) -> Result<AgentView, String> {
    let db = db::get_db();
    ext_agents::set_enabled(&db, id, true).map_err(|e| e.to_string())?;
    ext_agents::set_status(&db, id, agent_watch::OFFLINE, "resumed");
    agent_watch::start(id);
    let agent = ext_agents::get(&db, id).ok_or("Agent not found")?;
    emit_updated(&app, &agent);
    Ok(view(agent))
}

#[tauri::command]
pub fn delete_ext_agent(app: AppHandle, id: i64) -> Result<(), String> {
    // Stop first: deleting the row while a watch is attached would leave the tail
    // running with nowhere to write, and its next flush would log an error per
    // batch forever.
    agent_watch::stop(id);
    ext_agents::delete(&db::get_db(), id).map_err(|e| e.to_string())?;
    app.emit("agent:deleted", serde_json::json!({ "id": id }))
        .ok();
    Ok(())
}

#[tauri::command]
pub fn get_ext_agent_logs(id: i64, limit: Option<i64>, before_id: Option<i64>) -> Vec<ExtAgentLog> {
    ext_agents::logs(
        &db::get_db(),
        id,
        limit.unwrap_or(500).clamp(1, 5000),
        before_id,
    )
}

/// Clears an agent's console without forgetting the agent.
#[tauri::command]
pub fn clear_ext_agent_logs(id: i64) -> Result<(), String> {
    // Retention with a bound of zero is exactly "delete every line", so this
    // reuses prune rather than adding a second delete path.
    ext_agents::prune(&db::get_db(), id, 0);
    Ok(())
}
