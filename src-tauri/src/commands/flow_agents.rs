use crate::db::{
    self,
    flow_agents::{self, FlowAgent, FlowAgentInput},
    roles::Role,
};
use tauri::{AppHandle, Emitter};

fn validate(input: &FlowAgentInput) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("Name cannot be empty".into());
    }
    if !["inherit", "auto-accept", "allow-tools", "default"].contains(&input.permission_mode.trim())
    {
        return Err("Unknown permission mode".into());
    }
    if input
        .skills
        .iter()
        .any(|name| !flow_agents::is_safe_skill_name(name))
    {
        return Err("Skill names must be simple names without path separators".into());
    }
    if input.permission_mode.trim() == "allow-tools"
        && input
            .allowed_tools
            .split(',')
            .all(|tool| tool.trim().is_empty())
        && input.skills.is_empty()
    {
        return Err("Allow-tools mode requires at least one allowed tool or skill".into());
    }
    if !input.mcp_servers.is_object() {
        return Err("MCP servers must be a JSON object".into());
    }
    Ok(())
}

pub(crate) fn normalize_input(mut input: FlowAgentInput) -> Result<FlowAgentInput, String> {
    validate(&input)?;
    input.name = input.name.trim().into();
    input.description = input.description.trim().into();
    input.color = input.color.trim().into();
    input.avatar_seed = input.avatar_seed.trim().into();
    input.prompt = input.prompt.trim().into();
    input.model = input.model.trim().into();
    input.thinking_effort = input.thinking_effort.trim().into();
    input.permission_mode = input.permission_mode.trim().into();
    input.allowed_tools = input.allowed_tools.trim().into();
    input.skills = input
        .skills
        .into_iter()
        .map(|name| name.trim().to_string())
        .collect();
    Ok(input)
}

fn db_error(error: crate::error::AppError, name: &str) -> String {
    let message = error.to_string();
    if message.contains("UNIQUE") {
        format!(
            "A Flow agent named \"{}\" already exists in this scope",
            name
        )
    } else {
        message
    }
}

fn promoted_input(role: &Role, project_id: i64) -> FlowAgentInput {
    FlowAgentInput {
        project_id: Some(project_id),
        name: role.name.clone(),
        description: role.description.clone().unwrap_or_default(),
        color: role.color.clone().unwrap_or_else(|| "#6B7280".into()),
        avatar_seed: role.name.clone(),
        prompt: role.prompt.clone().unwrap_or_default(),
        model: "sonnet".into(),
        thinking_effort: "medium".into(),
        permission_mode: "inherit".into(),
        allowed_tools: String::new(),
        skills: vec![],
        mcp_servers: serde_json::json!({}),
        memory: String::new(),
    }
}

#[tauri::command]
pub fn list_flow_agents(project_id: i64) -> Vec<FlowAgent> {
    flow_agents::list_for_project(&db::get_db(), project_id)
}

#[tauri::command]
pub fn create_flow_agent(app: AppHandle, input: FlowAgentInput) -> Result<FlowAgent, String> {
    let input = normalize_input(input)?;
    let db = db::get_db();
    let id = flow_agents::create(&db, &input).map_err(|error| db_error(error, &input.name))?;
    let agent = flow_agents::get(&db, id).ok_or("Flow agent disappeared after creation")?;
    app.emit("flow_agent:created", &agent).ok();
    Ok(agent)
}

#[tauri::command]
pub fn update_flow_agent(
    app: AppHandle,
    id: i64,
    input: FlowAgentInput,
) -> Result<FlowAgent, String> {
    let input = normalize_input(input)?;
    let db = db::get_db();
    flow_agents::update(&db, id, &input).map_err(|error| db_error(error, &input.name))?;
    let agent = flow_agents::get(&db, id).ok_or("Flow agent not found")?;
    app.emit("flow_agent:updated", &agent).ok();
    Ok(agent)
}

#[tauri::command]
pub fn delete_flow_agent(app: AppHandle, id: i64) -> Result<(), String> {
    flow_agents::delete(&db::get_db(), id).map_err(String::from)?;
    app.emit("flow_agent:deleted", serde_json::json!({ "id": id }))
        .ok();
    Ok(())
}

#[tauri::command]
pub fn promote_role_to_agent(
    app: AppHandle,
    role_id: i64,
    project_id: i64,
) -> Result<FlowAgent, String> {
    let db = db::get_db();
    let role = db::roles::get_by_id(&db, role_id).ok_or("Role not found")?;
    create_flow_agent(app, promoted_input(&role, project_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{flow_agents::FlowAgentInput, roles::Role};

    fn input(name: &str) -> FlowAgentInput {
        FlowAgentInput {
            project_id: Some(7),
            name: name.into(),
            description: String::new(),
            color: "#6B7280".into(),
            avatar_seed: String::new(),
            prompt: String::new(),
            model: "sonnet".into(),
            thinking_effort: "medium".into(),
            permission_mode: "inherit".into(),
            allowed_tools: String::new(),
            skills: vec![],
            mcp_servers: serde_json::json!({}),
            memory: String::new(),
        }
    }

    #[test]
    fn validation_rejects_blank_names() {
        assert_eq!(validate(&input("   ")).unwrap_err(), "Name cannot be empty");
    }

    #[test]
    fn validation_rejects_unknown_permission_modes() {
        let mut value = input("builder");
        value.permission_mode = "root".into();

        assert!(validate(&value).unwrap_err().contains("permission mode"));
    }

    #[test]
    fn validation_rejects_non_object_mcp_configuration() {
        let mut value = input("builder");
        value.mcp_servers = serde_json::json!([]);

        assert!(validate(&value).unwrap_err().contains("JSON object"));
    }

    #[test]
    fn validation_rejects_empty_skill_names() {
        let mut value = input("builder");
        value.skills = vec!["review".into(), "  ".into()];

        assert!(validate(&value).unwrap_err().contains("Skill names"));
    }

    #[test]
    fn validation_rejects_skill_path_segments() {
        let mut value = input("builder");
        value.skills = vec!["../../private-notes".into()];

        assert!(validate(&value).unwrap_err().contains("Skill names"));
    }

    #[test]
    fn validation_rejects_an_empty_allow_list() {
        let mut value = input("builder");
        value.permission_mode = "allow-tools".into();

        assert!(validate(&value).unwrap_err().contains("at least one"));
    }

    #[test]
    fn shared_normalizer_trims_generated_agent_fields() {
        let mut value = input("  builder  ");
        value.description = "  Ships changes  ".into();
        value.prompt = "  Build carefully  ".into();

        let value = normalize_input(value).unwrap();

        assert_eq!(value.name, "builder");
        assert_eq!(value.description, "Ships changes");
        assert_eq!(value.prompt, "Build carefully");
    }

    #[test]
    fn promotion_copies_role_identity_and_uses_flow_agent_defaults() {
        let role = Role {
            id: 3,
            project_id: None,
            name: "Reviewer".into(),
            description: Some("Checks the result".into()),
            prompt: Some("Review carefully".into()),
            color: Some("#123456".into()),
            created_at: None,
            updated_at: None,
        };

        let promoted = promoted_input(&role, 7);

        assert_eq!(promoted.project_id, Some(7));
        assert_eq!(promoted.name, "Reviewer");
        assert_eq!(promoted.description, "Checks the result");
        assert_eq!(promoted.prompt, "Review carefully");
        assert_eq!(promoted.color, "#123456");
        assert_eq!(promoted.model, "sonnet");
        assert_eq!(promoted.thinking_effort, "medium");
        assert_eq!(promoted.permission_mode, "inherit");
    }
}
