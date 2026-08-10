use crate::claude::runner;
use crate::db::{self, git_resources};
use crate::services::pr_providers::{self, PrCreateContext, PrCreateOutcome};

#[tauri::command]
pub fn get_git_resources(project_id: i64) -> Vec<git_resources::GitResource> {
    git_resources::list(&db::get_db(), project_id)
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

fn resource_label(db: &db::DbPool, resource: &git_resources::GitResource) -> String {
    resource
        .root_id
        .and_then(|id| {
            db::workspaces::list_roots(db, resource.project_id)
                .into_iter()
                .find(|root| root.id == id)
        })
        .map(|root| {
            if root.label.is_empty() {
                root.path
            } else {
                root.label
            }
        })
        .unwrap_or_else(|| "Repository".into())
}

fn create_pr_for_resource(
    db: &db::DbPool,
    resource: &git_resources::GitResource,
    project: &db::projects::Project,
    title: &str,
    body: &str,
) -> Result<serde_json::Value, String> {
    if let Some(url) = resource.pr_url.as_deref() {
        return Ok(serde_json::json!({
            "resourceId": resource.id, "rootId": resource.root_id,
            "repository": resource_label(db, resource), "url": url, "existing": true,
        }));
    }
    if resource.branch_name == resource.base_branch {
        return Err("branch is already the base branch".into());
    }
    let working_dir = resource_working_dir(db, resource, project);
    let push = crate::child_env::command("git")
        .args(["push", "-u", "origin", &resource.branch_name])
        .current_dir(&working_dir)
        .output()
        .map_err(|error| error.to_string())?;
    if !push.status.success() {
        return Err(format!(
            "push failed: {}",
            String::from_utf8_lossy(&push.stderr).trim()
        ));
    }
    let provider =
        pr_providers::detect_remote_provider(&working_dir, project.pr_provider.as_deref());
    match pr_providers::create_pr(
        provider,
        &PrCreateContext {
            working_dir: &working_dir,
            branch: &resource.branch_name,
            base: &resource.base_branch,
            title,
            body,
        },
    ) {
        PrCreateOutcome::Created { url, provider } => {
            git_resources::set_pr(db, resource.id, &url);
            Ok(serde_json::json!({
                "resourceId": resource.id, "rootId": resource.root_id,
                "repository": resource_label(db, resource), "url": url,
                "provider": provider.display_name(),
            }))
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
pub fn create_task_pr(task_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let task = db::tasks::get_by_id(&db, task_id).ok_or("Task not found")?;
    if runner::is_running(task.id) || runner::is_starting(task.id) {
        return Err("Stop the task before publishing its repository branches".into());
    }
    let project = db::projects::get_by_id(&db, task.project_id).ok_or("Project not found")?;
    let resources = git_resources::for_task_all(&db, task.id);
    if resources.is_empty() {
        return Err("Task has no tracked repository branches".into());
    }
    let title = format!(
        "{}: {}",
        task.task_type.as_deref().unwrap_or("feat"),
        task.title
    );
    let body = format!(
        "## {}\n\n{}\n\n**Task:** {}\n**Repositories:** {}",
        task.title,
        task.description.as_deref().unwrap_or(""),
        task.task_key.as_deref().unwrap_or(""),
        resources.len(),
    );
    let mut results = Vec::new();
    let mut first_url = None;
    for resource in &resources {
        match create_pr_for_resource(&db, resource, &project, &title, &body) {
            Ok(value) => {
                if first_url.is_none() {
                    first_url = value
                        .get("url")
                        .and_then(|url| url.as_str())
                        .map(str::to_string);
                }
                results.push(serde_json::json!({"success": true, "result": value}));
            }
            Err(error) => results.push(serde_json::json!({
                "success": false, "resourceId": resource.id,
                "repository": resource_label(&db, resource), "error": error,
            })),
        }
    }
    if let Some(url) = first_url.as_deref() {
        db::tasks::update_git_info(
            &db,
            task.id,
            task.commits.as_deref().unwrap_or("[]"),
            Some(url),
            task.diff_stat.as_deref(),
        );
    }
    let all_succeeded = results.iter().all(|result| result["success"] == true);
    Ok(serde_json::json!({
        "taskId": task.id, "allSucceeded": all_succeeded,
        "pullRequests": results, "url": first_url,
    }))
}

#[tauri::command]
pub fn create_git_resource_pr(resource_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let resource = git_resources::get(&db, resource_id).ok_or("Tracked branch not found")?;
    let project = db::projects::get_by_id(&db, resource.project_id).ok_or("Project not found")?;
    let title = resource
        .task_id
        .and_then(|id| db::tasks::get_by_id(&db, id))
        .map(|task| {
            format!(
                "{}: {}",
                task.task_type.as_deref().unwrap_or("feat"),
                task.title
            )
        })
        .unwrap_or_else(|| format!("Integration: {}", resource.branch_name));
    let body = format!(
        "Repository branch tracked by Claude Board.\n\nBranch: `{}`",
        resource.branch_name
    );
    create_pr_for_resource(&db, &resource, &project, &title, &body)
}

fn rebase_resource(
    db: &db::DbPool,
    resource: &git_resources::GitResource,
    project: &db::projects::Project,
) -> Result<serde_json::Value, String> {
    let working_dir = resource_working_dir(db, resource, project);
    match runner::rebase_branch_into_base(
        resource.task_id.unwrap_or(-resource.id),
        &resource.branch_name,
        &resource.base_branch,
        &working_dir,
        resource.worktree_path.as_deref(),
    ) {
        Ok(()) => {
            git_resources::set_status(db, resource.id, "rebased", None);
            Ok(serde_json::json!({
                "resourceId": resource.id, "rootId": resource.root_id,
                "repository": resource_label(db, resource),
                "branch": resource.branch_name, "base": resource.base_branch,
            }))
        }
        Err(error) => {
            git_resources::set_status(db, resource.id, "failed", Some(&error));
            Err(error)
        }
    }
}

#[tauri::command]
pub fn rebase_task_into_main(task_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let task = db::tasks::get_by_id(&db, task_id).ok_or("Task not found")?;
    if runner::is_running(task.id) || runner::is_starting(task.id) {
        return Err("Stop the task before integrating its repository branches".into());
    }
    let project = db::projects::get_by_id(&db, task.project_id).ok_or("Project not found")?;
    let resources = git_resources::for_task_all(&db, task.id);
    if resources.is_empty() {
        return Err("Task has no tracked repository branches".into());
    }

    let mut refusals = Vec::new();
    for resource in &resources {
        let working_dir = resource_working_dir(&db, resource, &project);
        if let Err(error) = runner::preflight_rebase_branch(
            &resource.branch_name,
            &resource.base_branch,
            &working_dir,
            resource.worktree_path.as_deref(),
        ) {
            refusals.push(format!("{}: {}", resource_label(&db, resource), error));
        }
    }
    if !refusals.is_empty() {
        return Err(format!(
            "No repositories were changed. {}",
            refusals.join("; ")
        ));
    }

    let mut results = Vec::new();
    for resource in &resources {
        match rebase_resource(&db, resource, &project) {
            Ok(value) => results.push(serde_json::json!({"success": true, "result": value})),
            Err(error) => results.push(serde_json::json!({
                "success": false, "resourceId": resource.id,
                "repository": resource_label(&db, resource), "error": error,
            })),
        }
    }
    let all_succeeded = results.iter().all(|result| result["success"] == true);
    db::activity::add(
        &db,
        task.project_id,
        Some(task.id),
        "change_set_rebased",
        &format!(
            "Integrated {}/{} repository branches for {}",
            results.iter().filter(|r| r["success"] == true).count(),
            resources.len(),
            task.title
        ),
        None,
    );
    Ok(serde_json::json!({
        "taskId": task.id, "allSucceeded": all_succeeded,
        "repositories": results,
    }))
}

#[tauri::command]
pub fn rebase_git_resource_into_main(resource_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let resource = git_resources::get(&db, resource_id).ok_or("Tracked branch not found")?;
    if let Some(task_id) = resource.task_id {
        if runner::is_running(task_id) || runner::is_starting(task_id) {
            return Err("Stop the task before integrating this branch".into());
        }
    }
    let project = db::projects::get_by_id(&db, resource.project_id).ok_or("Project not found")?;
    rebase_resource(&db, &resource, &project)
}
