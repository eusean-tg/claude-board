use super::{projects, tasks, DbPool};
use crate::paths::expand_tilde;
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRootInput {
    pub id: Option<i64>,
    pub path: String,
    pub label: Option<String>,
    pub is_primary: Option<bool>,
    pub access_mode: Option<String>,
    pub sort_order: Option<i64>,
    pub max_concurrent: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRoot {
    pub id: i64,
    pub project_id: i64,
    pub path: String,
    pub label: String,
    pub is_primary: bool,
    pub access_mode: String,
    pub sort_order: i64,
    pub max_concurrent: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: i64,
    pub project_id: i64,
    pub root_id: Option<i64>,
    pub task_id: Option<i64>,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub details: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

fn normalized_path(path: &str) -> String {
    let expanded = expand_tilde(path.trim());
    std::fs::canonicalize(&expanded)
        .unwrap_or_else(|_| std::path::PathBuf::from(&expanded))
        .to_string_lossy()
        .to_string()
}

pub fn list_roots(db: &DbPool, project_id: i64) -> Vec<WorkspaceRoot> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT id,project_id,path,label,is_primary,access_mode,sort_order,max_concurrent FROM project_roots WHERE project_id=?1 ORDER BY is_primary DESC,sort_order,id",
    ) {
        Ok(s) => s,
        Err(e) => { log::error!("list workspace roots: {}", e); return vec![]; }
    };
    stmt.query_map(params![project_id], |row| {
        Ok(WorkspaceRoot {
            id: row.get(0)?,
            project_id: row.get(1)?,
            path: row.get(2)?,
            label: row.get(3)?,
            is_primary: row.get::<_, i64>(4)? == 1,
            access_mode: row.get(5)?,
            sort_order: row.get(6)?,
            max_concurrent: row.get(7)?,
        })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// Replace a project's root memberships atomically. The legacy working_dir stays
/// synchronized with the primary root so repo-centric code remains compatible.
pub fn replace_roots(
    db: &DbPool,
    project_id: i64,
    roots: &[WorkspaceRootInput],
    fallback_primary: &str,
) -> Result<Vec<WorkspaceRoot>, String> {
    let mut cleaned: Vec<WorkspaceRootInput> = roots
        .iter()
        .filter(|r| !r.path.trim().is_empty())
        .cloned()
        .collect();
    if cleaned.is_empty() {
        cleaned.push(WorkspaceRootInput {
            id: None,
            path: fallback_primary.into(),
            label: Some("Primary".into()),
            is_primary: Some(true),
            access_mode: Some("write".into()),
            sort_order: Some(0),
            max_concurrent: Some(0),
        });
    }
    let primary_index = cleaned
        .iter()
        .position(|r| r.is_primary.unwrap_or(false))
        .unwrap_or(0);
    for (index, root) in cleaned.iter_mut().enumerate() {
        root.path = normalized_path(&root.path);
        root.is_primary = Some(index == primary_index);
        root.access_mode = Some(if index == primary_index {
            "write".into()
        } else if root.access_mode.as_deref() == Some("read") {
            "read".into()
        } else {
            "write".into()
        });
        root.sort_order = Some(index as i64);
        root.max_concurrent = Some(root.max_concurrent.unwrap_or(0).max(0));
    }
    let primary_path = cleaned[primary_index].path.clone();
    let existing = list_roots(db, project_id);

    super::with_transaction(db, |conn| {
        let mut kept_ids = Vec::new();
        let mut primary_id = None;
        for root in &cleaned {
            let reusable_id = root
                .id
                .filter(|id| existing.iter().any(|old| old.id == *id))
                .or_else(|| {
                    existing
                        .iter()
                        .find(|old| old.path == root.path)
                        .map(|old| old.id)
                });
            let root_id = if let Some(id) = reusable_id {
                conn.execute(
                    "UPDATE project_roots SET path=?1,label=?2,is_primary=?3,access_mode=?4,sort_order=?5,max_concurrent=?6,updated_at=datetime('now','localtime') WHERE id=?7 AND project_id=?8",
                    params![root.path, root.label.as_deref().unwrap_or(""), root.is_primary.unwrap_or(false) as i64, root.access_mode.as_deref().unwrap_or("write"), root.sort_order.unwrap_or(0), root.max_concurrent.unwrap_or(0), id, project_id],
                ).map_err(|e| e.to_string())?;
                id
            } else {
                conn.execute(
                    "INSERT INTO project_roots(project_id,path,label,is_primary,access_mode,sort_order,max_concurrent) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![project_id, root.path, root.label.as_deref().unwrap_or(""), root.is_primary.unwrap_or(false) as i64, root.access_mode.as_deref().unwrap_or("write"), root.sort_order.unwrap_or(0), root.max_concurrent.unwrap_or(0)],
                ).map_err(|e| e.to_string())?;
                conn.last_insert_rowid()
            };
            if root.is_primary.unwrap_or(false) {
                primary_id = Some(root_id);
            }
            kept_ids.push(root_id);
        }
        for old in &existing {
            if !kept_ids.contains(&old.id) {
                conn.execute(
                    "DELETE FROM project_roots WHERE id=?1 AND project_id=?2",
                    params![old.id, project_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        if let Some(primary_id) = primary_id {
            conn.execute(
                "UPDATE tasks SET primary_root_id=?1 WHERE project_id=?2 AND (primary_root_id IS NULL OR NOT EXISTS (SELECT 1 FROM project_roots r WHERE r.id=tasks.primary_root_id AND r.project_id=?2))",
                params![primary_id, project_id],
            ).map_err(|e| e.to_string())?;
        }
        conn.execute(
            "UPDATE projects SET working_dir=?1,updated_at=datetime('now','localtime') WHERE id=?2",
            params![primary_path, project_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(list_roots(db, project_id))
}

pub fn ensure_legacy_root(db: &DbPool, project_id: i64, working_dir: &str) {
    if list_roots(db, project_id).is_empty() {
        let _ = replace_roots(db, project_id, &[], working_dir);
    }
}

pub fn set_task_roots(
    db: &DbPool,
    task_id: i64,
    primary_root_id: Option<i64>,
    references: &[i64],
) -> Result<(), String> {
    set_task_workspace(
        db,
        task_id,
        &primary_root_id.into_iter().collect::<Vec<_>>(),
        references,
    )
}

/// Assign the writable repositories owned by one logical task/change set. The
/// first target is the coordinating agent's working directory and remains mirrored
/// to `tasks.primary_root_id` for compatibility with older callers.
pub fn set_task_workspace(
    db: &DbPool,
    task_id: i64,
    target_root_ids: &[i64],
    references: &[i64],
) -> Result<(), String> {
    let task = tasks::get_by_id(db, task_id).ok_or("Task not found")?;
    let project = projects::get_by_id(db, task.project_id).ok_or("Project not found")?;
    ensure_legacy_root(db, project.id, &project.working_dir);
    let roots = list_roots(db, project.id);
    let mut targets: Vec<i64> = target_root_ids
        .iter()
        .copied()
        .filter(|id| {
            roots
                .iter()
                .any(|root| root.id == *id && root.access_mode == "write")
        })
        .collect();
    targets.dedup();
    if targets.is_empty() {
        targets.push(
            roots
                .iter()
                .find(|root| root.is_primary && root.access_mode == "write")
                .or_else(|| roots.iter().find(|root| root.access_mode == "write"))
                .map(|root| root.id)
                .ok_or("Workspace has no writable root")?,
        );
    }
    let primary = targets[0];
    let valid_refs: Vec<i64> = references
        .iter()
        .copied()
        .filter(|id| !targets.contains(id) && roots.iter().any(|r| r.id == *id))
        .collect();
    super::with_transaction(db, |conn| {
        conn.execute(
            "UPDATE tasks SET primary_root_id=?1 WHERE id=?2",
            params![primary, task_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM task_roots WHERE task_id=?1", params![task_id])
            .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO task_roots(task_id,root_id,role) VALUES(?1,?2,'primary')",
            params![task_id, primary],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM task_repo_targets WHERE task_id=?1",
            params![task_id],
        )
        .map_err(|e| e.to_string())?;
        for (index, root_id) in targets.iter().enumerate() {
            conn.execute(
                "INSERT INTO task_repo_targets(task_id,root_id,sort_order) VALUES(?1,?2,?3)",
                params![task_id, root_id, index as i64],
            )
            .map_err(|e| e.to_string())?;
        }
        for root_id in &valid_refs {
            conn.execute(
                "INSERT INTO task_roots(task_id,root_id,role) VALUES(?1,?2,'reference')",
                params![task_id, root_id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

pub fn task_target_ids(db: &DbPool, task_id: i64) -> Vec<i64> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT root_id FROM task_repo_targets WHERE task_id=?1 ORDER BY sort_order,root_id",
    ) {
        Ok(stmt) => stmt,
        Err(_) => return vec![],
    };
    let ids: Vec<i64> = stmt
        .query_map(params![task_id], |row| row.get(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
    drop(stmt);
    drop(conn);
    if !ids.is_empty() {
        return ids;
    }
    tasks::get_by_id(db, task_id)
        .and_then(|task| task.primary_root_id)
        .into_iter()
        .collect()
}

pub fn task_target_roots(db: &DbPool, task_id: i64) -> Vec<WorkspaceRoot> {
    let Some(task) = tasks::get_by_id(db, task_id) else {
        return vec![];
    };
    let ids = task_target_ids(db, task_id);
    let roots = list_roots(db, task.project_id);
    ids.into_iter()
        .filter_map(|id| roots.iter().find(|root| root.id == id).cloned())
        .collect()
}

pub fn task_reference_ids(db: &DbPool, task_id: i64) -> Vec<i64> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT root_id FROM task_roots WHERE task_id=?1 AND role='reference' ORDER BY root_id",
    ) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map(params![task_id], |r| r.get(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn task_working_dir(db: &DbPool, task: &tasks::Task, project: &projects::Project) -> String {
    let Some(root_id) = task.primary_root_id else {
        return project.working_dir.clone();
    };
    list_roots(db, project.id)
        .into_iter()
        .find(|r| r.id == root_id)
        .map(|r| r.path)
        .unwrap_or_else(|| project.working_dir.clone())
}

pub fn list_memory(db: &DbPool, project_id: i64, limit: i64) -> Vec<MemoryEntry> {
    let conn = db.lock();
    let mut stmt = match conn.prepare("SELECT id,project_id,root_id,task_id,kind,title,summary,details,created_at,updated_at FROM project_memory_entries WHERE project_id=?1 ORDER BY updated_at DESC,id DESC LIMIT ?2") { Ok(s) => s, Err(_) => return vec![] };
    stmt.query_map(params![project_id, limit], |r| {
        Ok(MemoryEntry {
            id: r.get(0)?,
            project_id: r.get(1)?,
            root_id: r.get(2)?,
            task_id: r.get(3)?,
            kind: r.get(4)?,
            title: r.get(5)?,
            summary: r.get(6)?,
            details: r.get(7)?,
            created_at: r.get(8)?,
            updated_at: r.get(9)?,
        })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

pub fn record_task_handoff(db: &DbPool, task_id: i64) {
    let Some(task) = tasks::get_by_id(db, task_id) else {
        return;
    };
    let summary = task
        .context_summary
        .clone()
        .or(task.lifecycle_summary.clone())
        .unwrap_or_else(|| format!("Completed task: {}", task.title));
    let target_roots = task_target_roots(db, task_id);
    let git_resources = crate::db::git_resources::for_task_all(db, task_id);
    let details = serde_json::json!({
        "branch": task.branch_name,
        "repositories": target_roots,
        "gitResources": git_resources,
        "commits": task.commits,
        "diffStat": task.diff_stat,
        "testReport": task.test_report,
        "model": task.model_used.as_ref().or(task.model.as_ref())
    })
    .to_string();
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "INSERT INTO project_memory_entries(project_id,root_id,task_id,kind,title,summary,details) VALUES(?1,?2,?3,'completion',?4,?5,?6) ON CONFLICT(task_id,kind) WHERE task_id IS NOT NULL AND kind='completion' DO UPDATE SET root_id=excluded.root_id,title=excluded.title,summary=excluded.summary,details=excluded.details,updated_at=datetime('now','localtime')",
        params![task.project_id, task.primary_root_id, task.id, task.title, summary, details],
    ) { log::error!("record task handoff: {}", e); }
}

/// Small deterministic context envelope shared by task, planning, and chat prompts.
pub fn context_envelope(db: &DbPool, project_id: i64, task_id: Option<i64>) -> String {
    let roots = list_roots(db, project_id);
    let task = task_id.and_then(|id| tasks::get_by_id(db, id));
    let references = task_id
        .map(|id| task_reference_ids(db, id))
        .unwrap_or_default();
    let targets = task_id
        .map(|id| task_target_ids(db, id))
        .unwrap_or_default();
    let mut out = vec!["## Workspace Context".to_string(), "This Claude Board project is a multi-root workspace. Keep project memory separate from repository-local CLAUDE.md/AGENTS.md instructions.".into()];
    if task.is_some() {
        out.push("This task is one coordinated change set. You may modify every repository marked task target, and must keep reference repositories read-only. Keep the repositories contract-compatible and report the result as one job.".into());
    }
    for root in &roots {
        let role = if targets.contains(&root.id) {
            "task target"
        } else if references.contains(&root.id) {
            "task reference"
        } else if root.is_primary {
            "workspace primary"
        } else {
            "workspace root"
        };
        out.push(format!(
            "- **{}** (root_id: {}) [{}; {}]: `{}`",
            if root.label.is_empty() {
                format!("Repository {}", root.id)
            } else {
                root.label.clone()
            },
            root.id,
            role,
            root.access_mode,
            root.path
        ));
    }
    let memories = list_memory(db, project_id, 8);
    if !memories.is_empty() {
        out.push("\n### Recent Project Handoffs".into());
        for entry in memories {
            out.push(format!(
                "- **{}:** {}",
                entry.title,
                entry.summary.chars().take(900).collect::<String>()
            ));
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rusqlite::Connection;
    use std::sync::Arc;

    fn db() -> DbPool {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        crate::db::schema::create_tables(&conn);
        crate::db::schema::run_migrations(&conn);
        Arc::new(Mutex::new(conn))
    }

    fn root(path: &str, label: &str, primary: bool, access: &str) -> WorkspaceRootInput {
        WorkspaceRootInput {
            id: None,
            path: path.into(),
            label: Some(label.into()),
            is_primary: Some(primary),
            access_mode: Some(access.into()),
            sort_order: None,
            max_concurrent: Some(0),
        }
    }

    #[test]
    fn overlapping_roots_and_task_assignments_survive_project_edits() {
        let db = db();
        let project_id = projects::create(
            &db,
            "Workspace",
            "workspace",
            "/tmp/repo-a",
            None,
            None,
            None,
            None,
        );
        let roots = replace_roots(
            &db,
            project_id,
            &[
                root("/tmp/repo-a", "A", true, "write"),
                root("/tmp/repo-b", "B", false, "read"),
            ],
            "/tmp/repo-a",
        )
        .unwrap();
        let a = roots.iter().find(|r| r.label == "A").unwrap().id;
        let b = roots.iter().find(|r| r.label == "B").unwrap().id;
        let task_id = tasks::create(
            &db,
            project_id,
            "Cross repo",
            "",
            0,
            "feature",
            "",
            "sonnet",
            "medium",
            None,
            None,
        );
        set_task_roots(&db, task_id, Some(a), &[b]).unwrap();

        let edited: Vec<_> = roots
            .iter()
            .map(|r| WorkspaceRootInput {
                id: Some(r.id),
                path: r.path.clone(),
                label: Some(format!("{} repo", r.label)),
                is_primary: Some(r.is_primary),
                access_mode: Some(r.access_mode.clone()),
                sort_order: Some(r.sort_order),
                max_concurrent: Some(r.max_concurrent),
            })
            .collect();
        let after = replace_roots(&db, project_id, &edited, "/tmp/repo-a").unwrap();

        assert_eq!(
            after.iter().find(|r| r.path == "/tmp/repo-a").unwrap().id,
            a
        );
        assert_eq!(
            after.iter().find(|r| r.path == "/tmp/repo-b").unwrap().id,
            b
        );
        assert_eq!(
            tasks::get_by_id(&db, task_id).unwrap().primary_root_id,
            Some(a)
        );
        assert_eq!(task_reference_ids(&db, task_id), vec![b]);
    }

    #[test]
    fn completion_handoff_is_upserted_and_injected() {
        let db = db();
        let project_id = projects::create(
            &db,
            "Workspace",
            "memory",
            "/tmp/repo-a",
            None,
            None,
            None,
            None,
        );
        replace_roots(&db, project_id, &[], "/tmp/repo-a").unwrap();
        let task_id = tasks::create(
            &db,
            project_id,
            "Implement API",
            "",
            0,
            "feature",
            "",
            "sonnet",
            "medium",
            None,
            None,
        );
        set_task_roots(&db, task_id, None, &[]).unwrap();
        tasks::set_context_summary(&db, task_id, "Added the API and tests passed.");
        record_task_handoff(&db, task_id);
        record_task_handoff(&db, task_id);

        let memory = list_memory(&db, project_id, 10);
        assert_eq!(memory.len(), 1);
        assert!(context_envelope(&db, project_id, Some(task_id)).contains("Added the API"));
    }

    #[test]
    fn one_logical_task_owns_multiple_writable_repository_targets() {
        let db = db();
        let project_id = projects::create(
            &db,
            "Workspace",
            "change-set",
            "/tmp/repo-a",
            None,
            None,
            None,
            None,
        );
        let roots = replace_roots(
            &db,
            project_id,
            &[
                root("/tmp/repo-a", "Frontend", true, "write"),
                root("/tmp/repo-b", "Backend", false, "write"),
                root("/tmp/repo-c", "Reference", false, "read"),
            ],
            "/tmp/repo-a",
        )
        .unwrap();
        let frontend = roots
            .iter()
            .find(|root| root.label == "Frontend")
            .unwrap()
            .id;
        let backend = roots
            .iter()
            .find(|root| root.label == "Backend")
            .unwrap()
            .id;
        let reference = roots
            .iter()
            .find(|root| root.label == "Reference")
            .unwrap()
            .id;
        let task_id = tasks::create(
            &db,
            project_id,
            "Add reactions",
            "",
            0,
            "feature",
            "",
            "sonnet",
            "medium",
            None,
            None,
        );

        set_task_workspace(&db, task_id, &[backend, frontend], &[reference, backend]).unwrap();

        assert_eq!(task_target_ids(&db, task_id), vec![backend, frontend]);
        assert_eq!(
            tasks::get_by_id(&db, task_id).unwrap().primary_root_id,
            Some(backend)
        );
        assert_eq!(task_reference_ids(&db, task_id), vec![reference]);
        assert_eq!(
            task_target_roots(&db, task_id)
                .into_iter()
                .map(|root| root.label)
                .collect::<Vec<_>>(),
            vec!["Backend", "Frontend"]
        );
    }
}
