use crate::claude::runner;
use crate::db::{self, git_resources};
use crate::services::pr_providers::{self, PrCreateContext, PrCreateOutcome};

#[tauri::command]
pub fn get_git_resources(project_id: i64) -> Vec<git_resources::GitResource> {
    git_resources::list(&db::get_db(), project_id)
}

#[tauri::command]
pub fn create_task_pr(task_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let task = db::tasks::get_by_id(&db, task_id).ok_or("Task not found")?;
    let project = db::projects::get_by_id(&db, task.project_id).ok_or("Project not found")?;
    let branch = task
        .branch_name
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or("Task has no branch")?;
    let base = project.pr_base_branch.as_deref().unwrap_or("main");
    if branch == base {
        return Err("Cannot open a pull request from the base branch".into());
    }
    if let Some(url) = task.pr_url.as_deref() {
        return Ok(serde_json::json!({"url": url, "existing": true}));
    }
    let working_dir = db::workspaces::task_working_dir(&db, &task, &project);
    let push = crate::child_env::command("git")
        .args(["push", "-u", "origin", branch])
        .current_dir(&working_dir)
        .output()
        .map_err(|e| e.to_string())?;
    if !push.status.success() {
        return Err(format!(
            "push failed: {}",
            String::from_utf8_lossy(&push.stderr).trim()
        ));
    }
    let provider =
        pr_providers::detect_remote_provider(&working_dir, project.pr_provider.as_deref());
    let title = format!(
        "{}: {}",
        task.task_type.as_deref().unwrap_or("feat"),
        task.title
    );
    let body = format!(
        "## {}\n\n{}\n\n**Task Key:** {}",
        task.title,
        task.description.as_deref().unwrap_or(""),
        task.task_key.as_deref().unwrap_or("")
    );
    let outcome = pr_providers::create_pr(
        provider,
        &PrCreateContext {
            working_dir: &working_dir,
            branch,
            base,
            title: &title,
            body: &body,
        },
    );
    match outcome {
        PrCreateOutcome::Created { url, provider } => {
            db::tasks::update_git_info(
                &db,
                task.id,
                task.commits.as_deref().unwrap_or("[]"),
                Some(&url),
                task.diff_stat.as_deref(),
            );
            let resource_id = git_resources::for_task(&db, task.id)
                .map(|resource| resource.id)
                .unwrap_or(git_resources::upsert(
                    &db,
                    task.project_id,
                    task.primary_root_id,
                    Some(task.id),
                    None,
                    "task",
                    branch,
                    base,
                    None,
                    "active",
                    None,
                )?);
            git_resources::set_pr(&db, resource_id, &url);
            Ok(serde_json::json!({"url": url, "provider": provider.display_name()}))
        }
        PrCreateOutcome::CliMissing {
            provider,
            install_url,
        } => Err(format!(
            "{} CLI is not installed. Install: {}",
            provider.display_name(),
            install_url
        )),
        PrCreateOutcome::NotAuthenticated {
            provider,
            login_hint,
        } => Err(format!(
            "Not authenticated to {}. Run: {}",
            provider.display_name(),
            login_hint
        )),
        PrCreateOutcome::Failed { provider, error } => {
            Err(format!("{} PR failed: {}", provider.display_name(), error))
        }
        PrCreateOutcome::Skipped { reason } => Err(reason),
    }
}

fn resource_working_dir(
    db: &db::DbPool,
    resource: &git_resources::GitResource,
    project: &db::projects::Project,
) -> String {
    resource
        .root_id
        .and_then(|id| {
            db::workspaces::list_roots(db, project.id)
                .into_iter()
                .find(|root| root.id == id)
        })
        .map(|root| root.path)
        .unwrap_or_else(|| project.working_dir.clone())
}

#[tauri::command]
pub fn create_git_resource_pr(resource_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let resource = git_resources::get(&db, resource_id).ok_or("Tracked branch not found")?;
    if let Some(task_id) = resource.task_id {
        return create_task_pr(task_id);
    }
    if let Some(url) = resource.pr_url.as_deref() {
        return Ok(serde_json::json!({"url": url, "existing": true}));
    }
    let project = db::projects::get_by_id(&db, resource.project_id).ok_or("Project not found")?;
    let working_dir = resource_working_dir(&db, &resource, &project);
    let push = crate::child_env::command("git")
        .args(["push", "-u", "origin", &resource.branch_name])
        .current_dir(&working_dir)
        .output()
        .map_err(|e| e.to_string())?;
    if !push.status.success() {
        return Err(format!(
            "push failed: {}",
            String::from_utf8_lossy(&push.stderr).trim()
        ));
    }
    let provider =
        pr_providers::detect_remote_provider(&working_dir, project.pr_provider.as_deref());
    let title = format!("Integration: {}", resource.branch_name);
    let body = format!(
        "Repository integration branch tracked by Claude Board.\n\nBranch: `{}`",
        resource.branch_name
    );
    match pr_providers::create_pr(
        provider,
        &PrCreateContext {
            working_dir: &working_dir,
            branch: &resource.branch_name,
            base: &resource.base_branch,
            title: &title,
            body: &body,
        },
    ) {
        PrCreateOutcome::Created { url, provider } => {
            git_resources::set_pr(&db, resource.id, &url);
            Ok(serde_json::json!({"url": url, "provider": provider.display_name()}))
        }
        PrCreateOutcome::CliMissing {
            provider,
            install_url,
        } => Err(format!(
            "{} CLI is not installed. Install: {}",
            provider.display_name(),
            install_url
        )),
        PrCreateOutcome::NotAuthenticated {
            provider,
            login_hint,
        } => Err(format!(
            "Not authenticated to {}. Run: {}",
            provider.display_name(),
            login_hint
        )),
        PrCreateOutcome::Failed { provider, error } => {
            Err(format!("{} PR failed: {}", provider.display_name(), error))
        }
        PrCreateOutcome::Skipped { reason } => Err(reason),
    }
}

#[tauri::command]
pub fn rebase_task_into_main(task_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let task = db::tasks::get_by_id(&db, task_id).ok_or("Task not found")?;
    if runner::is_running(task.id) || runner::is_starting(task.id) {
        return Err("Stop the task before integrating its branch".into());
    }
    let project = db::projects::get_by_id(&db, task.project_id).ok_or("Project not found")?;
    let branch = task
        .branch_name
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or("Task has no branch")?;
    let base = project.pr_base_branch.as_deref().unwrap_or("main");
    if branch == base {
        return Err("Task branch is already the base branch".into());
    }
    let working_dir = db::workspaces::task_working_dir(&db, &task, &project);
    let resource = git_resources::for_task(&db, task.id);
    let worktree = resource
        .as_ref()
        .and_then(|item| item.worktree_path.as_deref());
    match runner::rebase_branch_into_base(task.id, branch, base, &working_dir, worktree) {
        Ok(()) => {
            if let Some(item) = resource {
                git_resources::set_status(&db, item.id, "rebased", None);
            }
            db::activity::add(
                &db,
                task.project_id,
                Some(task.id),
                "branch_rebased",
                &format!("Rebased {} and fast-forwarded {}", branch, base),
                None,
            );
            Ok(serde_json::json!({"branch": branch, "base": base, "status": "rebased"}))
        }
        Err(error) => {
            if let Some(item) = resource {
                git_resources::set_status(&db, item.id, "failed", Some(&error));
            }
            Err(error)
        }
    }
}

#[tauri::command]
pub fn rebase_git_resource_into_main(resource_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let resource = git_resources::get(&db, resource_id).ok_or("Tracked branch not found")?;
    if let Some(task_id) = resource.task_id {
        return rebase_task_into_main(task_id);
    }
    let project = db::projects::get_by_id(&db, resource.project_id).ok_or("Project not found")?;
    let working_dir = resource_working_dir(&db, &resource, &project);
    match runner::rebase_branch_into_base(
        -resource.id,
        &resource.branch_name,
        &resource.base_branch,
        &working_dir,
        resource.worktree_path.as_deref(),
    ) {
        Ok(()) => {
            git_resources::set_status(&db, resource.id, "rebased", None);
            Ok(
                serde_json::json!({"branch": resource.branch_name, "base": resource.base_branch, "status": "rebased"}),
            )
        }
        Err(error) => {
            git_resources::set_status(&db, resource.id, "failed", Some(&error));
            Err(error)
        }
    }
}
