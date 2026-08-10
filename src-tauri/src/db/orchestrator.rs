use super::DbPool;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorThread {
    pub id: i64,
    pub project_id: i64,
    pub parent_thread_id: Option<i64>,
    pub forked_from_message_id: Option<i64>,
    pub kind: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub speed: String,
    pub status: String,
    pub session_id: Option<String>,
    pub resolved_model: Option<String>,
    pub context_summary: String,
    pub merge_summary: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub total_cost: f64,
    pub last_error: Option<String>,
    pub is_primary: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorMessage {
    pub id: i64,
    pub thread_id: i64,
    pub role: String,
    pub content: String,
    pub message_kind: String,
    pub metadata: String,
    pub created_at: Option<String>,
}

fn row_to_thread(row: &rusqlite::Row) -> rusqlite::Result<OrchestratorThread> {
    Ok(OrchestratorThread {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        parent_thread_id: row.get("parent_thread_id")?,
        forked_from_message_id: row.get("forked_from_message_id")?,
        kind: row.get("kind")?,
        title: row.get("title")?,
        provider: row.get("provider")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
        speed: row.get("speed")?,
        status: row.get("status")?,
        session_id: row.get("session_id")?,
        resolved_model: row.get("resolved_model")?,
        context_summary: row.get("context_summary")?,
        merge_summary: row.get("merge_summary")?,
        input_tokens: row.get("input_tokens")?,
        output_tokens: row.get("output_tokens")?,
        cache_read_tokens: row.get("cache_read_tokens")?,
        total_cost: row.get("total_cost")?,
        last_error: row.get("last_error")?,
        is_primary: row.get::<_, i64>("is_primary")? != 0,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_message(row: &rusqlite::Row) -> rusqlite::Result<OrchestratorMessage> {
    Ok(OrchestratorMessage {
        id: row.get("id")?,
        thread_id: row.get("thread_id")?,
        role: row.get("role")?,
        content: row.get("content")?,
        message_kind: row.get("message_kind")?,
        metadata: row.get("metadata")?,
        created_at: row.get("created_at")?,
    })
}

pub fn get(db: &DbPool, id: i64) -> Option<OrchestratorThread> {
    let conn = db.lock();
    conn.query_row(
        "SELECT * FROM orchestrator_threads WHERE id=?1",
        params![id],
        row_to_thread,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn get_or_create_primary(db: &DbPool, project_id: i64) -> Result<OrchestratorThread, String> {
    if let Some(thread) = {
        let conn = db.lock();
        conn.query_row(
            "SELECT * FROM orchestrator_threads WHERE project_id=?1 AND is_primary=1",
            params![project_id],
            row_to_thread,
        )
        .optional()
        .map_err(|error| error.to_string())?
    } {
        return Ok(thread);
    }
    let conn = db.lock();
    conn.execute(
        "INSERT INTO orchestrator_threads(project_id,kind,title,provider,model,effort,speed,is_primary) VALUES(?1,'main','Team Lead','claude','sonnet','high','standard',1)",
        params![project_id],
    )
    .map_err(|error| error.to_string())?;
    let id = conn.last_insert_rowid();
    conn.query_row(
        "SELECT * FROM orchestrator_threads WHERE id=?1",
        params![id],
        row_to_thread,
    )
    .map_err(|error| error.to_string())
}

pub fn list(db: &DbPool, project_id: i64, include_archived: bool) -> Vec<OrchestratorThread> {
    let conn = db.lock();
    let sql = if include_archived {
        "SELECT * FROM orchestrator_threads WHERE project_id=?1 ORDER BY is_primary DESC,updated_at DESC,id DESC"
    } else {
        "SELECT * FROM orchestrator_threads WHERE project_id=?1 AND status!='archived' ORDER BY is_primary DESC,updated_at DESC,id DESC"
    };
    let mut stmt = match conn.prepare(sql) {
        Ok(stmt) => stmt,
        Err(_) => return vec![],
    };
    stmt.query_map(params![project_id], row_to_thread)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn messages(db: &DbPool, thread_id: i64) -> Vec<OrchestratorMessage> {
    let conn = db.lock();
    let mut stmt =
        match conn.prepare("SELECT * FROM orchestrator_messages WHERE thread_id=?1 ORDER BY id") {
            Ok(stmt) => stmt,
            Err(_) => return vec![],
        };
    stmt.query_map(params![thread_id], row_to_message)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn messages_through(
    db: &DbPool,
    thread_id: i64,
    message_id: Option<i64>,
) -> Vec<OrchestratorMessage> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT * FROM orchestrator_messages WHERE thread_id=?1 AND (?2 IS NULL OR id<=?2) ORDER BY id",
    ) {
        Ok(stmt) => stmt,
        Err(_) => return vec![],
    };
    stmt.query_map(params![thread_id, message_id], row_to_message)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn create_fork(
    db: &DbPool,
    parent_thread_id: i64,
    title: Option<&str>,
) -> Result<OrchestratorThread, String> {
    let parent = get(db, parent_thread_id).ok_or("Parent Team Lead conversation not found")?;
    if parent.status == "archived" {
        return Err("Cannot fork an archived conversation".into());
    }
    let fork_point = last_message_id(db, parent_thread_id);
    let default_title = format!("Fork {}", list(db, parent.project_id, true).len());
    let title = title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&default_title);
    let conn = db.lock();
    conn.execute(
        "INSERT INTO orchestrator_threads(project_id,parent_thread_id,forked_from_message_id,kind,title,provider,model,effort,speed,status,context_summary,is_primary) VALUES(?1,?2,?3,'fork',?4,?5,?6,?7,?8,'idle',?9,0)",
        params![
            parent.project_id,
            parent.id,
            fork_point,
            title,
            parent.provider,
            parent.model,
            parent.effort,
            parent.speed,
            parent.context_summary,
        ],
    )
    .map_err(|error| error.to_string())?;
    let id = conn.last_insert_rowid();
    conn.query_row(
        "SELECT * FROM orchestrator_threads WHERE id=?1",
        params![id],
        row_to_thread,
    )
    .map_err(|error| error.to_string())
}

pub fn archive(db: &DbPool, id: i64) -> Result<(), String> {
    let thread = get(db, id).ok_or("Team Lead conversation not found")?;
    if thread.is_primary {
        return Err("The primary Team Lead conversation cannot be archived".into());
    }
    if thread.status == "running" {
        return Err("Stop the conversation before archiving it".into());
    }
    let conn = db.lock();
    conn.execute(
        "UPDATE orchestrator_threads SET status='archived',updated_at=datetime('now','localtime') WHERE id=?1",
        params![id],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

pub fn set_merge_summary(db: &DbPool, id: i64, summary: &str) {
    let conn = db.lock();
    conn.execute(
        "UPDATE orchestrator_threads SET merge_summary=?1,status='archived',updated_at=datetime('now','localtime') WHERE id=?2",
        params![summary, id],
    )
    .ok();
}

pub fn latest_by_role(db: &DbPool, thread_id: i64, role: &str) -> Option<OrchestratorMessage> {
    let conn = db.lock();
    conn.query_row(
        "SELECT * FROM orchestrator_messages WHERE thread_id=?1 AND role=?2 ORDER BY id DESC LIMIT 1",
        params![thread_id, role],
        row_to_message,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn add_message(
    db: &DbPool,
    thread_id: i64,
    role: &str,
    content: &str,
    message_kind: &str,
    metadata: Option<&str>,
) -> Result<OrchestratorMessage, String> {
    let conn = db.lock();
    conn.execute(
        "INSERT INTO orchestrator_messages(thread_id,role,content,message_kind,metadata) VALUES(?1,?2,?3,?4,?5)",
        params![thread_id, role, content, message_kind, metadata.unwrap_or("{}")],
    )
    .map_err(|error| error.to_string())?;
    let id = conn.last_insert_rowid();
    conn.execute(
        "UPDATE orchestrator_threads SET updated_at=datetime('now','localtime') WHERE id=?1",
        params![thread_id],
    )
    .ok();
    conn.query_row(
        "SELECT * FROM orchestrator_messages WHERE id=?1",
        params![id],
        row_to_message,
    )
    .map_err(|error| error.to_string())
}

pub fn last_message_id(db: &DbPool, thread_id: i64) -> Option<i64> {
    let conn = db.lock();
    conn.query_row(
        "SELECT MAX(id) FROM orchestrator_messages WHERE thread_id=?1",
        params![thread_id],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
}

pub fn update_settings(
    db: &DbPool,
    id: i64,
    provider: &str,
    model: &str,
    effort: &str,
) -> Result<(), String> {
    let speed = if provider == "codex" {
        "fast"
    } else {
        "standard"
    };
    let conn = db.lock();
    conn.execute(
        "UPDATE orchestrator_threads SET provider=?1,model=?2,effort=?3,speed=?4,session_id=NULL,resolved_model=NULL,updated_at=datetime('now','localtime') WHERE id=?5",
        params![provider, model, effort, speed, id],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

pub fn set_status(db: &DbPool, id: i64, status: &str, error: Option<&str>) {
    let conn = db.lock();
    conn.execute(
        "UPDATE orchestrator_threads SET status=?1,last_error=?2,updated_at=datetime('now','localtime') WHERE id=?3",
        params![status, error, id],
    )
    .ok();
}

#[allow(clippy::too_many_arguments)]
pub fn record_run(
    db: &DbPool,
    id: i64,
    session_id: Option<&str>,
    resolved_model: Option<&str>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cost: f64,
) {
    let conn = db.lock();
    conn.execute(
        "UPDATE orchestrator_threads SET session_id=COALESCE(?1,session_id),resolved_model=COALESCE(?2,resolved_model),input_tokens=input_tokens+?3,output_tokens=output_tokens+?4,cache_read_tokens=cache_read_tokens+?5,total_cost=total_cost+?6,status='idle',last_error=NULL,updated_at=datetime('now','localtime') WHERE id=?7",
        params![session_id, resolved_model, input_tokens, output_tokens, cache_read_tokens, cost, id],
    )
    .ok();
}

pub fn set_context_summary(db: &DbPool, id: i64, summary: &str) {
    let conn = db.lock();
    conn.execute(
        "UPDATE orchestrator_threads SET context_summary=?1,updated_at=datetime('now','localtime') WHERE id=?2",
        params![summary, id],
    )
    .ok();
}
