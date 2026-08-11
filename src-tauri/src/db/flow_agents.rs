use super::DbPool;
use crate::error::AppError;
use rusqlite::{params, types::Type, Row};
use serde::{Deserialize, Serialize};

fn default_color() -> String {
    "#6B7280".into()
}

fn default_model() -> String {
    "sonnet".into()
}

fn default_effort() -> String {
    "medium".into()
}

fn default_permission() -> String {
    "inherit".into()
}

fn empty_object() -> serde_json::Value {
    serde_json::json!({})
}

pub fn is_safe_skill_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowAgent {
    pub id: i64,
    pub project_id: Option<i64>,
    pub name: String,
    pub description: String,
    pub color: String,
    pub avatar_seed: String,
    pub prompt: String,
    pub model: String,
    pub thinking_effort: String,
    pub permission_mode: String,
    pub allowed_tools: String,
    pub skills: Vec<String>,
    pub mcp_servers: serde_json::Value,
    pub memory: String,
    pub memory_updated_at: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowAgentInput {
    pub project_id: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default)]
    pub avatar_seed: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_effort")]
    pub thinking_effort: String,
    #[serde(default = "default_permission")]
    pub permission_mode: String,
    #[serde(default)]
    pub allowed_tools: String,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default = "empty_object")]
    pub mcp_servers: serde_json::Value,
    #[serde(default)]
    pub memory: String,
}

impl From<FlowAgent> for FlowAgentInput {
    fn from(agent: FlowAgent) -> Self {
        Self {
            project_id: agent.project_id,
            name: agent.name,
            description: agent.description,
            color: agent.color,
            avatar_seed: agent.avatar_seed,
            prompt: agent.prompt,
            model: agent.model,
            thinking_effort: agent.thinking_effort,
            permission_mode: agent.permission_mode,
            allowed_tools: agent.allowed_tools,
            skills: agent.skills,
            mcp_servers: agent.mcp_servers,
            memory: agent.memory,
        }
    }
}

fn json_column<T: serde::de::DeserializeOwned>(row: &Row, name: &str) -> rusqlite::Result<T> {
    let raw: String = row.get(name)?;
    serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(raw.len(), Type::Text, Box::new(error))
    })
}

fn row_to(row: &Row) -> rusqlite::Result<FlowAgent> {
    Ok(FlowAgent {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        description: row.get("description")?,
        color: row.get("color")?,
        avatar_seed: row.get("avatar_seed")?,
        prompt: row.get("prompt")?,
        model: row.get("model")?,
        thinking_effort: row.get("thinking_effort")?,
        permission_mode: row.get("permission_mode")?,
        allowed_tools: row.get("allowed_tools")?,
        skills: json_column(row, "skills")?,
        mcp_servers: json_column(row, "mcp_servers")?,
        memory: row.get("memory")?,
        memory_updated_at: row.get("memory_updated_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

pub fn list_for_project(db: &DbPool, project_id: i64) -> Vec<FlowAgent> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT * FROM flow_agents
         WHERE project_id=?1 OR project_id IS NULL
         ORDER BY project_id IS NULL, name COLLATE NOCASE",
    ) {
        Ok(stmt) => stmt,
        Err(error) => {
            log::error!("flow_agents::list_for_project prepare: {error}");
            return vec![];
        }
    };
    let result = match stmt.query_map(params![project_id], row_to) {
        Ok(rows) => rows.flatten().collect(),
        Err(error) => {
            log::error!("flow_agents::list_for_project query: {error}");
            vec![]
        }
    };
    result
}

pub fn get(db: &DbPool, id: i64) -> Option<FlowAgent> {
    db.lock()
        .query_row("SELECT * FROM flow_agents WHERE id=?1", params![id], row_to)
        .ok()
}

pub fn create(db: &DbPool, input: &FlowAgentInput) -> Result<i64, AppError> {
    let skills = serde_json::to_string(&input.skills)
        .map_err(|error| AppError::Validation(error.to_string()))?;
    let mcp_servers = serde_json::to_string(&input.mcp_servers)
        .map_err(|error| AppError::Validation(error.to_string()))?;
    let conn = db.lock();
    conn.execute(
        "INSERT INTO flow_agents
         (project_id,name,description,color,avatar_seed,prompt,model,thinking_effort,
          permission_mode,allowed_tools,skills,mcp_servers,memory,memory_updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,
                 CASE WHEN ?13='' THEN NULL ELSE datetime('now','localtime') END)",
        params![
            input.project_id,
            input.name,
            input.description,
            input.color,
            input.avatar_seed,
            input.prompt,
            input.model,
            input.thinking_effort,
            input.permission_mode,
            input.allowed_tools,
            skills,
            mcp_servers,
            input.memory,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn update(db: &DbPool, id: i64, input: &FlowAgentInput) -> Result<(), AppError> {
    let skills = serde_json::to_string(&input.skills)
        .map_err(|error| AppError::Validation(error.to_string()))?;
    let mcp_servers = serde_json::to_string(&input.mcp_servers)
        .map_err(|error| AppError::Validation(error.to_string()))?;
    let changed = db.lock().execute(
        "UPDATE flow_agents SET
         project_id=?2,name=?3,description=?4,color=?5,avatar_seed=?6,prompt=?7,
         model=?8,thinking_effort=?9,permission_mode=?10,allowed_tools=?11,
         skills=?12,mcp_servers=?13,memory=?14,
         memory_updated_at=CASE WHEN memory<>?14 THEN datetime('now','localtime') ELSE memory_updated_at END,
         updated_at=datetime('now','localtime')
         WHERE id=?1",
        params![
            id,
            input.project_id,
            input.name,
            input.description,
            input.color,
            input.avatar_seed,
            input.prompt,
            input.model,
            input.thinking_effort,
            input.permission_mode,
            input.allowed_tools,
            skills,
            mcp_servers,
            input.memory,
        ],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound("Flow agent not found".into()));
    }
    Ok(())
}

pub fn delete(db: &DbPool, id: i64) -> Result<(), AppError> {
    let saved_reference = {
        let conn = db.lock();
        let mut statement = conn.prepare("SELECT name,graph FROM flows")?;
        let rows: Vec<(String, String)> = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .flatten()
            .collect();
        rows.into_iter().find_map(|(name, raw)| {
            serde_json::from_str::<super::flows::FlowGraph>(&raw)
                .ok()
                .filter(|graph| graph.nodes.iter().any(|node| node.agent_id == id))
                .map(|_| name)
        })
    };
    if let Some(flow_name) = saved_reference {
        return Err(AppError::Validation(format!(
            "Flow agent is still used by saved flow ‘{flow_name}’"
        )));
    }
    let active_reference: i64 = db.lock().query_row(
        "SELECT COUNT(*) FROM flow_run_nodes n
         JOIN flow_runs r ON r.id=n.run_id
         WHERE n.agent_id=?1 AND r.status='active'",
        params![id],
        |row| row.get(0),
    )?;
    if active_reference > 0 {
        return Err(AppError::Validation(
            "Flow agent is still used by an active flow run".into(),
        ));
    }
    let changed = db
        .lock()
        .execute("DELETE FROM flow_agents WHERE id=?1", params![id])?;
    if changed == 0 {
        return Err(AppError::NotFound("Flow agent not found".into()));
    }
    Ok(())
}

pub fn set_memory(db: &DbPool, id: i64, memory: &str) -> Result<(), AppError> {
    let changed = db.lock().execute(
        "UPDATE flow_agents SET memory=?2,memory_updated_at=datetime('now','localtime'),
         updated_at=datetime('now','localtime') WHERE id=?1",
        params![id, memory],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound("Flow agent not found".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{schema, tasks, DbPool};
    use parking_lot::Mutex;
    use rusqlite::params;
    use std::sync::Arc;

    fn pool() -> DbPool {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        schema::create_tables(&conn);
        schema::run_migrations(&conn);
        Arc::new(Mutex::new(conn))
    }

    fn project(db: &DbPool, id: i64, name: &str) {
        db.lock()
            .execute(
                "INSERT INTO projects (id,name,slug,working_dir) VALUES (?1,?2,?3,'/tmp')",
                params![id, name, format!("project-{id}")],
            )
            .unwrap();
    }

    fn input(project_id: Option<i64>, name: &str) -> FlowAgentInput {
        FlowAgentInput {
            project_id,
            name: name.into(),
            description: "Investigates carefully".into(),
            color: "#123456".into(),
            avatar_seed: "seed".into(),
            prompt: "Follow the evidence".into(),
            model: "sonnet".into(),
            thinking_effort: "high".into(),
            permission_mode: "allow-tools".into(),
            allowed_tools: "Read,Glob".into(),
            skills: vec![],
            mcp_servers: serde_json::json!({}),
            memory: String::new(),
        }
    }

    fn seed_task(db: &DbPool, project_id: i64) -> i64 {
        db.lock()
            .execute(
                "INSERT INTO tasks (project_id,title) VALUES (?1,'Agent task')",
                params![project_id],
            )
            .unwrap();
        db.lock().last_insert_rowid()
    }

    #[test]
    fn project_lists_its_agents_and_globals_but_not_another_projects_agents() {
        let db = pool();
        project(&db, 1, "one");
        project(&db, 2, "two");
        create(&db, &input(None, "global")).unwrap();
        create(&db, &input(Some(1), "local")).unwrap();
        create(&db, &input(Some(2), "foreign")).unwrap();

        let names = list_for_project(&db, 1)
            .into_iter()
            .map(|agent| agent.name)
            .collect::<Vec<_>>();

        assert_eq!(names, vec!["local", "global"]);
    }

    #[test]
    fn create_update_and_read_round_trip_json_fields() {
        let db = pool();
        project(&db, 1, "one");
        let mut value = input(Some(1), "reviewer");
        value.skills = vec!["security-review".into()];
        value.mcp_servers = serde_json::json!({"gitlab": {"command": "gitlab-mcp"}});
        let id = create(&db, &value).unwrap();
        let saved = get(&db, id).unwrap();
        assert_eq!(saved.skills, value.skills);
        assert_eq!(saved.mcp_servers, value.mcp_servers);

        let mut updated = FlowAgentInput::from(saved);
        updated.memory = "remember this".into();
        update(&db, id, &updated).unwrap();

        assert_eq!(get(&db, id).unwrap().memory, "remember this");
    }

    #[test]
    fn names_are_case_insensitively_unique_inside_each_scope() {
        let db = pool();
        project(&db, 1, "one");
        create(&db, &input(Some(1), "Builder")).unwrap();

        assert!(create(&db, &input(Some(1), "builder")).is_err());
        assert!(create(&db, &input(None, "Builder")).is_ok());
    }

    #[test]
    fn deleting_an_agent_removes_it() {
        let db = pool();
        project(&db, 1, "one");
        let id = create(&db, &input(Some(1), "temporary")).unwrap();

        delete(&db, id).unwrap();

        assert!(get(&db, id).is_none());
    }

    #[test]
    fn saved_flows_and_active_runs_protect_an_agent() {
        let db = pool();
        project(&db, 1, "one");
        let id = create(&db, &input(Some(1), "protected")).unwrap();
        let graph = super::super::flows::FlowGraph {
            nodes: vec![super::super::flows::FlowNode {
                id: "one".into(),
                kind: "work".into(),
                agent_id: id,
                title: "One".into(),
                description: String::new(),
                task_type: "feature".into(),
                acceptance_criteria: String::new(),
                model: String::new(),
                thinking_effort: String::new(),
                position: serde_json::json!({}),
            }],
            edges: vec![],
            viewport: serde_json::Value::Null,
        };
        let flow_id = super::super::flows::save(
            &db,
            None,
            &super::super::flows::FlowInput {
                project_id: 1,
                name: "uses agent".into(),
                description: String::new(),
                graph: graph.clone(),
            },
        )
        .unwrap();
        assert!(delete(&db, id)
            .unwrap_err()
            .to_string()
            .contains("saved flow"));

        super::super::flows::delete(&db, flow_id).unwrap();
        let task_id = seed_task(&db, 1);
        db.lock().execute(
            "INSERT INTO task_groups(id,project_id,trunk_branch,base_branch,target_task_id,status) VALUES(9,1,'trunk','main',?1,'active')",
            params![task_id],
        ).unwrap();
        let run_id = super::super::flows::create_run(&db, None, 1, 9, &graph).unwrap();
        super::super::flows::add_run_node(&db, run_id, "one", task_id, id, "work").unwrap();
        assert!(delete(&db, id)
            .unwrap_err()
            .to_string()
            .contains("active flow run"));
    }

    #[test]
    fn completed_run_history_survives_agent_deletion() {
        let db = pool();
        project(&db, 1, "one");
        let id = create(&db, &input(Some(1), "historical")).unwrap();
        let task_id = seed_task(&db, 1);
        db.lock().execute(
            "INSERT INTO task_groups(id,project_id,trunk_branch,base_branch,target_task_id,status) VALUES(8,1,'trunk','main',?1,'completed')",
            params![task_id],
        ).unwrap();
        let graph = super::super::flows::FlowGraph::default();
        let run_id = super::super::flows::create_run(&db, None, 1, 8, &graph).unwrap();
        super::super::flows::add_run_node(&db, run_id, "one", task_id, id, "work").unwrap();
        super::super::flows::set_run_status(&db, run_id, "completed").unwrap();

        delete(&db, id).unwrap();

        assert!(get(&db, id).is_none());
        assert_eq!(super::super::flows::run_nodes(&db, run_id)[0].agent_id, id);
    }

    #[test]
    fn a_task_round_trips_its_flow_agent_id() {
        let db = pool();
        project(&db, 1, "one");
        let task_id = seed_task(&db, 1);

        tasks::set_flow_agent(&db, task_id, Some(42));

        assert_eq!(tasks::get_by_id(&db, task_id).unwrap().agent_id, Some(42));
    }
}
