use super::DbPool;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct GitResource {
    pub id: i64,
    pub project_id: i64,
    pub root_id: Option<i64>,
    pub task_id: Option<i64>,
    pub group_id: Option<i64>,
    pub kind: String,
    pub branch_name: String,
    pub base_branch: String,
    pub worktree_path: Option<String>,
    pub status: String,
    pub pr_url: Option<String>,
    pub last_error: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub removed_at: Option<String>,
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<GitResource> {
    Ok(GitResource {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        root_id: row.get("root_id")?,
        task_id: row.get("task_id")?,
        group_id: row.get("group_id")?,
        kind: row.get("kind")?,
        branch_name: row.get("branch_name")?,
        base_branch: row.get("base_branch")?,
        worktree_path: row.get("worktree_path")?,
        status: row.get("status")?,
        pr_url: row.get("pr_url")?,
        last_error: row.get("last_error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        removed_at: row.get("removed_at")?,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn upsert(
    db: &DbPool,
    project_id: i64,
    root_id: Option<i64>,
    task_id: Option<i64>,
    group_id: Option<i64>,
    kind: &str,
    branch: &str,
    base: &str,
    worktree: Option<&str>,
    status: &str,
    error: Option<&str>,
) -> Result<i64, String> {
    let conn = db.lock();
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM git_resources WHERE project_id=?1 AND root_id IS ?2 AND branch_name=?3",
            params![project_id, root_id, branch],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(id) = existing {
        conn.execute(
            "UPDATE git_resources SET task_id=COALESCE(?1,task_id),group_id=COALESCE(?2,group_id),
             kind=?3,base_branch=?4,worktree_path=COALESCE(?5,worktree_path),status=?6,
             last_error=?7,updated_at=datetime('now','localtime') WHERE id=?8",
            params![task_id, group_id, kind, base, worktree, status, error, id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO git_resources(project_id,root_id,task_id,group_id,kind,branch_name,base_branch,worktree_path,status,last_error)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![project_id, root_id, task_id, group_id, kind, branch, base, worktree, status, error],
    ).map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub fn list(db: &DbPool, project_id: i64) -> Vec<GitResource> {
    let conn = db.lock();
    let mut stmt = match conn
        .prepare("SELECT * FROM git_resources WHERE project_id=?1 ORDER BY updated_at DESC,id DESC")
    {
        Ok(stmt) => stmt,
        Err(e) => {
            log::error!("list git resources: {}", e);
            return vec![];
        }
    };
    stmt.query_map(params![project_id], read)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn for_task(db: &DbPool, task_id: i64) -> Option<GitResource> {
    let conn = db.lock();
    conn.query_row(
        "SELECT * FROM git_resources WHERE task_id=?1 ORDER BY updated_at DESC,id DESC LIMIT 1",
        params![task_id],
        read,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn for_task_all(db: &DbPool, task_id: i64) -> Vec<GitResource> {
    let conn = db.lock();
    let mut stmt =
        match conn.prepare("SELECT * FROM git_resources WHERE task_id=?1 ORDER BY root_id,id") {
            Ok(stmt) => stmt,
            Err(error) => {
                log::error!("list task git resources: {}", error);
                return vec![];
            }
        };
    stmt.query_map(params![task_id], read)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn get(db: &DbPool, id: i64) -> Option<GitResource> {
    let conn = db.lock();
    conn.query_row("SELECT * FROM git_resources WHERE id=?1", params![id], read)
        .optional()
        .ok()
        .flatten()
}

pub fn for_group(db: &DbPool, group_id: i64) -> Option<GitResource> {
    let conn = db.lock();
    conn.query_row(
        "SELECT * FROM git_resources WHERE group_id=?1 ORDER BY updated_at DESC,id DESC LIMIT 1",
        params![group_id],
        read,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn set_status(db: &DbPool, id: i64, status: &str, error: Option<&str>) {
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE git_resources SET status=?1,last_error=?2,updated_at=datetime('now','localtime'),
         removed_at=CASE WHEN ?1='removed' THEN datetime('now','localtime') ELSE removed_at END WHERE id=?3",
        params![status, error, id],
    ) { log::error!("update git resource {}: {}", id, e); }
}

pub fn set_pr(db: &DbPool, id: i64, url: &str) {
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE git_resources SET pr_url=?1,status='pr_open',last_error=NULL,updated_at=datetime('now','localtime') WHERE id=?2",
        params![url, id],
    ) { log::error!("update git resource PR {}: {}", id, e); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rusqlite::Connection;
    use std::sync::Arc;

    fn database() -> DbPool {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn);
        crate::db::schema::run_migrations(&conn);
        conn.execute(
            "INSERT INTO projects(id,name,slug,working_dir) VALUES(1,'p','p','/tmp/p')",
            [],
        )
        .unwrap();
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn legacy_null_roots_still_upsert_one_durable_resource() {
        let db = database();
        let first = upsert(
            &db,
            1,
            None,
            None,
            None,
            "integration",
            "trunk/x",
            "main",
            None,
            "active",
            None,
        )
        .unwrap();
        let second = upsert(
            &db,
            1,
            None,
            None,
            None,
            "integration",
            "trunk/x",
            "main",
            None,
            "ready",
            None,
        )
        .unwrap();
        assert_eq!(first, second);
        assert_eq!(list(&db, 1).len(), 1);
        assert_eq!(get(&db, first).unwrap().status, "ready");
    }

    #[test]
    fn lifecycle_history_survives_worktree_removal() {
        let db = database();
        let id = upsert(
            &db,
            1,
            None,
            None,
            None,
            "task",
            "feature/x",
            "main",
            Some("/tmp/wt"),
            "active",
            None,
        )
        .unwrap();
        set_status(&db, id, "removed", None);
        let resource = get(&db, id).unwrap();
        assert_eq!(resource.status, "removed");
        assert!(resource.removed_at.is_some());
        assert_eq!(resource.worktree_path.as_deref(), Some("/tmp/wt"));
    }
}
