use crate::db::{self, workspaces};

#[tauri::command]
pub fn get_workspace_roots(project_id: i64) -> Vec<workspaces::WorkspaceRoot> {
    let db = db::get_db();
    if let Some(project) = db::projects::get_by_id(&db, project_id) {
        workspaces::ensure_legacy_root(&db, project_id, &project.working_dir);
    }
    workspaces::list_roots(&db, project_id)
}

#[tauri::command]
pub fn set_workspace_roots(
    project_id: i64,
    roots: Vec<workspaces::WorkspaceRootInput>,
) -> Result<Vec<workspaces::WorkspaceRoot>, String> {
    let db = db::get_db();
    let project = db::projects::get_by_id(&db, project_id).ok_or("Project not found")?;
    workspaces::replace_roots(&db, project_id, &roots, &project.working_dir)
}

#[tauri::command]
pub fn get_task_reference_roots(task_id: i64) -> Vec<i64> {
    workspaces::task_reference_ids(&db::get_db(), task_id)
}

#[tauri::command]
pub fn get_task_target_roots(task_id: i64) -> Vec<i64> {
    workspaces::task_target_ids(&db::get_db(), task_id)
}

#[tauri::command]
pub fn get_project_memory(project_id: i64, limit: Option<i64>) -> Vec<workspaces::MemoryEntry> {
    workspaces::list_memory(&db::get_db(), project_id, limit.unwrap_or(50).clamp(1, 200))
}
