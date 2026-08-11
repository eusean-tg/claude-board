use super::DbPool;
use crate::error::AppError;
use rusqlite::{params, types::Type, Row};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowNode {
    pub id: String,
    pub kind: String,
    pub agent_id: i64,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_task_type")]
    pub task_type: String,
    #[serde(default)]
    pub acceptance_criteria: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub thinking_effort: String,
    #[serde(default)]
    pub position: serde_json::Value,
}

fn default_task_type() -> String {
    "feature".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowEdge {
    pub from: String,
    pub to: String,
    #[serde(default = "default_condition")]
    pub condition: String,
}

fn default_condition() -> String {
    "on_success".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowGraph {
    #[serde(default)]
    pub nodes: Vec<FlowNode>,
    #[serde(default)]
    pub edges: Vec<FlowEdge>,
    #[serde(default)]
    pub viewport: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub description: String,
    pub graph: FlowGraph,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowInput {
    pub project_id: i64,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub graph: FlowGraph,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowRun {
    pub id: i64,
    pub flow_id: Option<i64>,
    pub project_id: i64,
    pub group_id: i64,
    pub status: String,
    pub graph_snapshot: FlowGraph,
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowRunNode {
    pub run_id: i64,
    pub node_id: String,
    pub task_id: i64,
    pub agent_id: i64,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlowAgentSession {
    pub run_id: i64,
    pub agent_id: i64,
    pub claude_session_id: Option<String>,
    pub worktree_path: Option<String>,
    pub last_task_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewVerdictRecord {
    pub reviewer_task_id: i64,
    pub verdict: String,
    pub target_task_id: Option<i64>,
    pub feedback: String,
    pub blocker_id: Option<i64>,
    pub created_at: Option<String>,
}

fn json_column<T: serde::de::DeserializeOwned>(row: &Row, name: &str) -> rusqlite::Result<T> {
    let raw: String = row.get(name)?;
    serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(raw.len(), Type::Text, Box::new(error))
    })
}

fn row_to_flow(row: &Row) -> rusqlite::Result<Flow> {
    Ok(Flow {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        description: row.get("description")?,
        graph: json_column(row, "graph")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_run(row: &Row) -> rusqlite::Result<FlowRun> {
    Ok(FlowRun {
        id: row.get("id")?,
        flow_id: row.get("flow_id")?,
        project_id: row.get("project_id")?,
        group_id: row.get("group_id")?,
        status: row.get("status")?,
        graph_snapshot: json_column(row, "graph_snapshot")?,
        created_at: row.get("created_at")?,
        started_at: row.get("started_at")?,
        completed_at: row.get("completed_at")?,
    })
}

fn row_to_run_node(row: &Row) -> rusqlite::Result<FlowRunNode> {
    Ok(FlowRunNode {
        run_id: row.get("run_id")?,
        node_id: row.get("node_id")?,
        task_id: row.get("task_id")?,
        agent_id: row.get("agent_id")?,
        kind: row.get("kind")?,
    })
}

fn row_to_session(row: &Row) -> rusqlite::Result<FlowAgentSession> {
    Ok(FlowAgentSession {
        run_id: row.get("run_id")?,
        agent_id: row.get("agent_id")?,
        claude_session_id: row.get("claude_session_id")?,
        worktree_path: row.get("worktree_path")?,
        last_task_id: row.get("last_task_id")?,
    })
}

fn row_to_review(row: &Row) -> rusqlite::Result<ReviewVerdictRecord> {
    Ok(ReviewVerdictRecord {
        reviewer_task_id: row.get("reviewer_task_id")?,
        verdict: row.get("verdict")?,
        target_task_id: row.get("target_task_id")?,
        feedback: row.get("feedback")?,
        blocker_id: row.get("blocker_id")?,
        created_at: row.get("created_at")?,
    })
}

pub fn list_for_project(db: &DbPool, project_id: i64) -> Vec<Flow> {
    let conn = db.lock();
    let mut stmt = match conn
        .prepare("SELECT * FROM flows WHERE project_id=?1 ORDER BY updated_at DESC, id DESC")
    {
        Ok(stmt) => stmt,
        Err(error) => {
            log::error!("flows::list_for_project prepare: {error}");
            return vec![];
        }
    };
    let result = match stmt.query_map(params![project_id], row_to_flow) {
        Ok(rows) => rows.flatten().collect(),
        Err(error) => {
            log::error!("flows::list_for_project query: {error}");
            vec![]
        }
    };
    result
}

pub fn try_get(db: &DbPool, id: i64) -> Result<Option<Flow>, AppError> {
    let conn = db.lock();
    match conn.query_row("SELECT * FROM flows WHERE id=?1", params![id], row_to_flow) {
        Ok(flow) => Ok(Some(flow)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn get(db: &DbPool, id: i64) -> Option<Flow> {
    try_get(db, id).ok().flatten()
}

pub fn save(db: &DbPool, id: Option<i64>, input: &FlowInput) -> Result<i64, AppError> {
    let graph = serde_json::to_string(&input.graph)
        .map_err(|error| AppError::Validation(error.to_string()))?;
    let conn = db.lock();
    if let Some(id) = id {
        let changed = conn.execute(
            "UPDATE flows SET project_id=?2,name=?3,description=?4,graph=?5,
             updated_at=datetime('now','localtime') WHERE id=?1",
            params![id, input.project_id, input.name, input.description, graph],
        )?;
        if changed == 0 {
            return Err(AppError::NotFound("Flow not found".into()));
        }
        Ok(id)
    } else {
        conn.execute(
            "INSERT INTO flows (project_id,name,description,graph) VALUES (?1,?2,?3,?4)",
            params![input.project_id, input.name, input.description, graph],
        )?;
        Ok(conn.last_insert_rowid())
    }
}

pub fn delete(db: &DbPool, id: i64) -> Result<(), AppError> {
    let changed = db
        .lock()
        .execute("DELETE FROM flows WHERE id=?1", params![id])?;
    if changed == 0 {
        return Err(AppError::NotFound("Flow not found".into()));
    }
    Ok(())
}

pub fn create_run(
    db: &DbPool,
    flow_id: Option<i64>,
    project_id: i64,
    group_id: i64,
    snapshot: &FlowGraph,
) -> Result<i64, AppError> {
    let snapshot =
        serde_json::to_string(snapshot).map_err(|error| AppError::Validation(error.to_string()))?;
    let conn = db.lock();
    conn.execute(
        "INSERT INTO flow_runs (flow_id,project_id,group_id,graph_snapshot)
         VALUES (?1,?2,?3,?4)",
        params![flow_id, project_id, group_id, snapshot],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn get_run(db: &DbPool, id: i64) -> Option<FlowRun> {
    db.lock()
        .query_row(
            "SELECT * FROM flow_runs WHERE id=?1",
            params![id],
            row_to_run,
        )
        .ok()
}

pub fn run_for_group(db: &DbPool, group_id: i64) -> Option<FlowRun> {
    db.lock()
        .query_row(
            "SELECT * FROM flow_runs WHERE group_id=?1",
            params![group_id],
            row_to_run,
        )
        .ok()
}

pub fn list_runs(db: &DbPool, project_id: i64) -> Vec<FlowRun> {
    let conn = db.lock();
    let mut stmt =
        match conn.prepare("SELECT * FROM flow_runs WHERE project_id=?1 ORDER BY id DESC") {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
    let result = match stmt.query_map(params![project_id], row_to_run) {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => vec![],
    };
    result
}

pub fn set_run_status(db: &DbPool, id: i64, status: &str) -> Result<(), AppError> {
    let changed = db.lock().execute(
        "UPDATE flow_runs SET status=?2,
         completed_at=CASE WHEN ?2='active' THEN NULL ELSE datetime('now','localtime') END
         WHERE id=?1",
        params![id, status],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound("Flow run not found".into()));
    }
    Ok(())
}

pub fn add_run_node(
    db: &DbPool,
    run_id: i64,
    node_id: &str,
    task_id: i64,
    agent_id: i64,
    kind: &str,
) -> Result<(), AppError> {
    db.lock().execute(
        "INSERT INTO flow_run_nodes (run_id,node_id,task_id,agent_id,kind)
         VALUES (?1,?2,?3,?4,?5)",
        params![run_id, node_id, task_id, agent_id, kind],
    )?;
    Ok(())
}

pub fn run_nodes(db: &DbPool, run_id: i64) -> Vec<FlowRunNode> {
    let conn = db.lock();
    let mut stmt = match conn.prepare("SELECT * FROM flow_run_nodes WHERE run_id=?1 ORDER BY rowid")
    {
        Ok(stmt) => stmt,
        Err(_) => return vec![],
    };
    let result = match stmt.query_map(params![run_id], row_to_run_node) {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => vec![],
    };
    result
}

pub fn create_agent_session(
    db: &DbPool,
    run_id: i64,
    agent_id: i64,
    worktree_path: Option<&str>,
) -> Result<(), AppError> {
    db.lock().execute(
        "INSERT INTO flow_agent_sessions (run_id,agent_id,worktree_path) VALUES (?1,?2,?3)",
        params![run_id, agent_id, worktree_path],
    )?;
    Ok(())
}

pub fn get_agent_session(db: &DbPool, run_id: i64, agent_id: i64) -> Option<FlowAgentSession> {
    db.lock()
        .query_row(
            "SELECT * FROM flow_agent_sessions WHERE run_id=?1 AND agent_id=?2",
            params![run_id, agent_id],
            row_to_session,
        )
        .ok()
}

pub fn agent_sessions_for_run(db: &DbPool, run_id: i64) -> Vec<FlowAgentSession> {
    let conn = db.lock();
    let mut stmt =
        match conn.prepare("SELECT * FROM flow_agent_sessions WHERE run_id=?1 ORDER BY agent_id") {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
    let result = match stmt.query_map(params![run_id], row_to_session) {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => vec![],
    };
    result
}

pub fn update_agent_session(
    db: &DbPool,
    run_id: i64,
    agent_id: i64,
    session_id: Option<&str>,
    last_task_id: Option<i64>,
) -> Result<(), AppError> {
    let changed = db.lock().execute(
        "UPDATE flow_agent_sessions SET claude_session_id=?3,last_task_id=?4
         WHERE run_id=?1 AND agent_id=?2",
        params![run_id, agent_id, session_id, last_task_id],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound("Flow agent session not found".into()));
    }
    Ok(())
}

pub fn clear_agent_session(db: &DbPool, run_id: i64, agent_id: i64) -> Result<(), AppError> {
    update_agent_session(db, run_id, agent_id, None, None)
}

pub fn run_context_for_task(
    db: &DbPool,
    task_id: i64,
) -> Option<(FlowRun, FlowRunNode, FlowAgentSession)> {
    let node = db
        .lock()
        .query_row(
            "SELECT * FROM flow_run_nodes WHERE task_id=?1",
            params![task_id],
            row_to_run_node,
        )
        .ok()?;
    let run = get_run(db, node.run_id)?;
    let session = get_agent_session(db, node.run_id, node.agent_id)?;
    Some((run, node, session))
}

pub fn review_verdict(db: &DbPool, reviewer_task_id: i64) -> Option<ReviewVerdictRecord> {
    db.lock()
        .query_row(
            "SELECT * FROM flow_review_verdicts WHERE reviewer_task_id=?1",
            params![reviewer_task_id],
            row_to_review,
        )
        .ok()
}

pub fn record_review_verdict(
    db: &DbPool,
    reviewer_task_id: i64,
    verdict: &str,
    target_task_id: Option<i64>,
    feedback: &str,
    blocker_id: Option<i64>,
) -> Result<(), AppError> {
    db.lock().execute(
        "INSERT INTO flow_review_verdicts
         (reviewer_task_id,verdict,target_task_id,feedback,blocker_id)
         VALUES (?1,?2,?3,?4,?5)",
        params![
            reviewer_task_id,
            verdict,
            target_task_id,
            feedback,
            blocker_id
        ],
    )?;
    Ok(())
}

pub fn clear_review_verdict(db: &DbPool, reviewer_task_id: i64) -> Result<(), AppError> {
    db.lock().execute(
        "DELETE FROM flow_review_verdicts WHERE reviewer_task_id=?1",
        params![reviewer_task_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{schema, DbPool};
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

    fn seed(db: &DbPool) {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id,name,slug,working_dir) VALUES (1,'one','one','/tmp')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flow_agents (id,project_id,name) VALUES (7,1,'agent')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (id,project_id,title) VALUES (10,1,'work')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_groups (id,project_id,trunk_branch,base_branch,target_task_id)
             VALUES (20,1,'flow/trunk','main',10)",
            [],
        )
        .unwrap();
    }

    fn graph() -> FlowGraph {
        FlowGraph {
            nodes: vec![FlowNode {
                id: "investigate".into(),
                kind: "work".into(),
                agent_id: 7,
                title: "Investigate".into(),
                description: "Find the cause".into(),
                task_type: "bugfix".into(),
                acceptance_criteria: "Root cause recorded".into(),
                model: String::new(),
                thinking_effort: String::new(),
                position: serde_json::json!({"x": 10, "y": 20}),
            }],
            edges: vec![],
            viewport: serde_json::json!({"x": 1, "y": 2, "zoom": 0.8}),
        }
    }

    #[test]
    fn flow_crud_round_trips_graph_json() {
        let db = pool();
        seed(&db);
        let input = FlowInput {
            project_id: 1,
            name: "Release".into(),
            description: "Ship safely".into(),
            graph: graph(),
        };
        let id = save(&db, None, &input).unwrap();
        assert_eq!(get(&db, id).unwrap().graph, input.graph);
        assert_eq!(list_for_project(&db, 1).len(), 1);
        delete(&db, id).unwrap();
        assert!(get(&db, id).is_none());
    }

    #[test]
    fn run_snapshot_and_node_mapping_are_immutable() {
        let db = pool();
        seed(&db);
        let flow_id = save(
            &db,
            None,
            &FlowInput {
                project_id: 1,
                name: "Release".into(),
                description: String::new(),
                graph: graph(),
            },
        )
        .unwrap();
        let run_id = create_run(&db, Some(flow_id), 1, 20, &graph()).unwrap();
        add_run_node(&db, run_id, "investigate", 10, 7, "work").unwrap();
        create_agent_session(&db, run_id, 7, Some("/tmp/worktree")).unwrap();

        let mut changed = get(&db, flow_id).unwrap();
        changed.graph.nodes[0].title = "Changed later".into();
        save(
            &db,
            Some(flow_id),
            &FlowInput {
                project_id: 1,
                name: changed.name,
                description: changed.description,
                graph: changed.graph,
            },
        )
        .unwrap();

        assert_eq!(
            get_run(&db, run_id).unwrap().graph_snapshot.nodes[0].title,
            "Investigate"
        );
        assert_eq!(run_nodes(&db, run_id)[0].task_id, 10);
        assert_eq!(run_context_for_task(&db, 10).unwrap().0.id, run_id);
    }

    #[test]
    fn agent_sessions_are_unique_and_update_or_clear() {
        let db = pool();
        seed(&db);
        let run_id = create_run(&db, None, 1, 20, &graph()).unwrap();
        create_agent_session(&db, run_id, 7, Some("/tmp/worktree")).unwrap();
        assert!(create_agent_session(&db, run_id, 7, None).is_err());

        update_agent_session(&db, run_id, 7, Some("session-1"), Some(10)).unwrap();
        let session = get_agent_session(&db, run_id, 7).unwrap();
        assert_eq!(session.claude_session_id.as_deref(), Some("session-1"));
        assert_eq!(session.last_task_id, Some(10));

        clear_agent_session(&db, run_id, 7).unwrap();
        assert!(get_agent_session(&db, run_id, 7)
            .unwrap()
            .claude_session_id
            .is_none());
    }

    #[test]
    fn malformed_graph_json_is_not_silently_accepted() {
        let db = pool();
        seed(&db);
        db.lock()
            .execute(
                "INSERT INTO flows (project_id,name,graph) VALUES (1,'broken','not-json')",
                params![],
            )
            .unwrap();
        assert!(try_get(&db, 1).is_err());
    }
}
