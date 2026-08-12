use crate::db::{self, activity, attachments, projects, settings, stats, tasks, workspaces};
/// Lightweight HTTP API for MCP server communication.
/// The MCP server (Node.js sidecar) talks to this API to manage tasks.
use axum::{
    extract::{Path, Query},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, patch, post},
    Json, Router,
};
use serde::Deserialize;
use tower_http::cors::CorsLayer;

/// Helper: serialize to JSON Value, fallback to empty object on error.
fn to_json<T: serde::Serialize>(val: &T) -> serde_json::Value {
    serde_json::to_value(val).unwrap_or_default()
}

pub async fn start_server(port: u16) {
    let listener = match tokio::net::TcpListener::bind(format!("127.0.0.1:{}", port)).await {
        Ok(l) => l,
        Err(e) => {
            log::error!("Failed to bind MCP HTTP API on port {}: {}", port, e);
            return;
        }
    };
    log::info!("MCP HTTP API listening on port {}", port);
    axum::serve(listener, router()).await.ok();
}

/// The routing table, separate from binding it, so a test can serve it on an
/// ephemeral port and exercise a real request rather than calling handlers directly.
pub(crate) fn router() -> Router {
    Router::new()
        // Projects
        .route("/api/projects", get(list_projects))
        .route("/api/projects/summary", get(projects_summary))
        .route("/api/projects/{id}", get(get_project))
        .route(
            "/api/projects/{id}/roots",
            get(workspace_roots).put(update_workspace_roots),
        )
        .route("/api/projects/{id}/memory", get(project_memory))
        .route("/api/projects/{id}/git-resources", get(git_resources))
        .route("/api/tasks/{id}/pull-request", post(create_task_pr))
        .route("/api/tasks/{id}/rebase-main", post(rebase_task_main))
        .route(
            "/api/git-resources/{id}/pull-request",
            post(create_resource_pr),
        )
        .route(
            "/api/git-resources/{id}/rebase-main",
            post(rebase_resource_main),
        )
        // Tasks
        .route(
            "/api/projects/{project_id}/tasks",
            get(list_tasks).post(create_task),
        )
        .route(
            "/api/tasks/{id}",
            get(get_task).put(update_task).delete(delete_task_handler),
        )
        .route("/api/tasks/{id}/status", patch(change_status))
        .route("/api/tasks/{id}/detail", get(task_detail))
        .route("/api/tasks/{id}/logs", get(task_logs))
        .route("/api/tasks/{id}/revisions", get(task_revisions))
        .route("/api/tasks/{id}/roots", get(task_reference_roots))
        .route("/api/tasks/{id}/target-roots", get(task_target_roots))
        .route("/api/tasks/{id}/review", post(submit_review))
        // Blockers
        .route("/api/tasks/{id}/blockers", post(raise_blocker))
        .route("/api/tasks/{id}/blockers/open", get(open_blocker))
        // Stats
        .route(
            "/api/projects/{pid}/artifacts",
            get(list_artifacts).post(save_artifact),
        )
        .route("/api/artifacts/{id}", patch(update_artifact))
        .route("/api/projects/{pid}/stats", get(project_stats))
        .route("/api/stats/claude-usage", get(claude_usage))
        .route("/api/projects/{pid}/activity", get(project_activity))
        // Auth
        .route("/api/auth/status", get(auth_status))
        // Settings
        .route("/api/settings", get(get_settings).put(update_settings))
        // Agent inbox: how anything outside this app reaches the user.
        .route("/api/agents/ask", post(agent_ask))
        .route("/api/agents/pending", get(agent_pending))
        .route("/api/agents/requests/{id}", get(agent_request_state))
        .route("/api/agents/requests/{id}/say", post(agent_say))
        .route("/api/agents/requests/{id}/close", post(agent_close))
        .layer(CorsLayer::permissive())
}

// ─── Handlers ───

async fn list_projects() -> Json<serde_json::Value> {
    Json(to_json(&projects::get_all(&db::get_db())))
}

async fn projects_summary() -> Json<serde_json::Value> {
    Json(to_json(&projects::get_summary(&db::get_db())))
}

async fn get_project(Path(id): Path<i64>) -> impl IntoResponse {
    match projects::get_by_id(&db::get_db(), id) {
        Some(p) => Json(to_json(&p)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn workspace_roots(Path(id): Path<i64>) -> Json<serde_json::Value> {
    let db = db::get_db();
    if let Some(project) = projects::get_by_id(&db, id) {
        workspaces::ensure_legacy_root(&db, id, &project.working_dir);
    }
    Json(to_json(&workspaces::list_roots(&db, id)))
}

async fn git_resources(Path(id): Path<i64>) -> Json<serde_json::Value> {
    Json(to_json(&db::git_resources::list(&db::get_db(), id)))
}

fn command_response(result: Result<serde_json::Value, String>) -> impl IntoResponse {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": error})),
        )
            .into_response(),
    }
}

async fn create_task_pr(Path(id): Path<i64>) -> impl IntoResponse {
    command_response(crate::commands::git_resources::create_task_pr(id))
}

async fn rebase_task_main(Path(id): Path<i64>) -> impl IntoResponse {
    command_response(crate::commands::git_resources::rebase_task_into_main(id))
}

async fn create_resource_pr(Path(id): Path<i64>) -> impl IntoResponse {
    command_response(crate::commands::git_resources::create_git_resource_pr(id))
}

async fn rebase_resource_main(Path(id): Path<i64>) -> impl IntoResponse {
    command_response(crate::commands::git_resources::rebase_git_resource_into_main(id))
}

#[derive(Deserialize)]
struct UpdateRootsBody {
    roots: Vec<workspaces::WorkspaceRootInput>,
}

async fn update_workspace_roots(
    Path(id): Path<i64>,
    Json(body): Json<UpdateRootsBody>,
) -> impl IntoResponse {
    let db = db::get_db();
    let Some(project) = projects::get_by_id(&db, id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match workspaces::replace_roots(&db, id, &body.roots, &project.working_dir) {
        Ok(roots) => Json(to_json(&roots)).into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

async fn project_memory(
    Path(id): Path<i64>,
    Query(query): Query<LimitQuery>,
) -> Json<serde_json::Value> {
    Json(to_json(&workspaces::list_memory(
        &db::get_db(),
        id,
        query.limit.unwrap_or(50).clamp(1, 200),
    )))
}

async fn list_tasks(Path(project_id): Path<i64>) -> Json<serde_json::Value> {
    Json(to_json(&tasks::get_by_project(&db::get_db(), project_id)))
}

#[derive(Deserialize)]
struct CreateTaskBody {
    title: String,
    description: Option<String>,
    priority: Option<i64>,
    task_type: Option<String>,
    acceptance_criteria: Option<String>,
    model: Option<String>,
    thinking_effort: Option<String>,
    tags: Option<String>,
    parent_task_id: Option<i64>,
    target_root_ids: Option<Vec<i64>>,
    primary_root_id: Option<i64>,
    reference_root_ids: Option<Vec<i64>>,
}

async fn create_task(
    Path(project_id): Path<i64>,
    Json(body): Json<CreateTaskBody>,
) -> impl IntoResponse {
    let db = db::get_db();
    let id = tasks::create(
        &db,
        project_id,
        &body.title,
        body.description.as_deref().unwrap_or(""),
        body.priority.unwrap_or(0),
        body.task_type.as_deref().unwrap_or("feature"),
        body.acceptance_criteria.as_deref().unwrap_or(""),
        body.model.as_deref().unwrap_or("sonnet"),
        body.thinking_effort.as_deref().unwrap_or("medium"),
        None,
        body.tags.as_deref(),
    );
    let targets = body
        .target_root_ids
        .unwrap_or_else(|| body.primary_root_id.into_iter().collect());
    if let Err(e) = workspaces::set_task_workspace(
        &db,
        id,
        &targets,
        body.reference_root_ids.as_deref().unwrap_or(&[]),
    ) {
        log::error!("set task roots via HTTP: {}", e);
    }
    // Link as sub-task if parent_task_id provided
    if let Some(parent_id) = body.parent_task_id {
        if tasks::get_by_id(&db, parent_id).is_some() {
            tasks::set_parent_task_id(&db, id, parent_id);
            tasks::set_awaiting_subtasks(&db, parent_id, true);
        }
    }
    match tasks::get_by_id(&db, id) {
        Some(task) => (StatusCode::CREATED, Json(to_json(&task))).into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn get_task(Path(id): Path<i64>) -> impl IntoResponse {
    match tasks::get_by_id(&db::get_db(), id) {
        Some(t) => Json(to_json(&t)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn task_reference_roots(Path(id): Path<i64>) -> Json<serde_json::Value> {
    Json(to_json(&workspaces::task_reference_ids(&db::get_db(), id)))
}

async fn task_target_roots(Path(id): Path<i64>) -> Json<serde_json::Value> {
    Json(to_json(&workspaces::task_target_ids(&db::get_db(), id)))
}

#[derive(Deserialize)]
struct UpdateTaskBody {
    title: Option<String>,
    description: Option<String>,
    priority: Option<i64>,
    task_type: Option<String>,
    acceptance_criteria: Option<String>,
    model: Option<String>,
    thinking_effort: Option<String>,
    tags: Option<String>,
    target_root_ids: Option<Vec<i64>>,
    primary_root_id: Option<i64>,
    reference_root_ids: Option<Vec<i64>>,
}

async fn update_task(Path(id): Path<i64>, Json(body): Json<UpdateTaskBody>) -> impl IntoResponse {
    let db = db::get_db();
    let task = match tasks::get_by_id(&db, id) {
        Some(t) => t,
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    tasks::update(
        &db,
        id,
        body.title.as_deref().unwrap_or(&task.title),
        body.description
            .as_deref()
            .unwrap_or(task.description.as_deref().unwrap_or("")),
        body.priority.unwrap_or(task.priority.unwrap_or(0)),
        body.task_type
            .as_deref()
            .unwrap_or(task.task_type.as_deref().unwrap_or("feature")),
        body.acceptance_criteria
            .as_deref()
            .unwrap_or(task.acceptance_criteria.as_deref().unwrap_or("")),
        body.model
            .as_deref()
            .unwrap_or(task.model.as_deref().unwrap_or("sonnet")),
        body.thinking_effort
            .as_deref()
            .unwrap_or(task.thinking_effort.as_deref().unwrap_or("medium")),
        task.role_id,
        body.tags.as_deref().or(task.tags.as_deref()),
    );
    if body.target_root_ids.is_some()
        || body.primary_root_id.is_some()
        || body.reference_root_ids.is_some()
    {
        let references = body
            .reference_root_ids
            .unwrap_or_else(|| workspaces::task_reference_ids(&db, id));
        let targets = body.target_root_ids.unwrap_or_else(|| {
            let existing = workspaces::task_target_ids(&db, id);
            match body.primary_root_id {
                Some(primary) => std::iter::once(primary)
                    .chain(existing.into_iter().filter(|root_id| *root_id != primary))
                    .collect(),
                None => existing,
            }
        });
        let _ = workspaces::set_task_workspace(&db, id, &targets, &references);
    }
    match tasks::get_by_id(&db, id) {
        Some(updated) => Json(to_json(&updated)).into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn delete_task_handler(Path(id): Path<i64>) -> impl IntoResponse {
    tasks::delete(&db::get_db(), id);
    Json(serde_json::json!({"ok": true}))
}

#[derive(Deserialize)]
struct StatusBody {
    status: String,
}

/// The same status change the UI performs, through the same function.
///
/// This route used to be three lines — write the status, sync the roadmap, return the
/// task — which skipped the state machine, the dependency gate, the timers, the blocker
/// it should have closed, and the runner. An agent moving a task to In Progress got a
/// success it could not act on: no agent started, and the queue never picked the task
/// up again because it only ever looks at Backlog.
///
/// Also the frontend's own path outside Tauri: `api.updateStatus` falls back to HTTP
/// whenever `window.__TAURI_INTERNALS__` is absent, which is every browser dev session.
async fn change_status(Path(id): Path<i64>, Json(body): Json<StatusBody>) -> impl IntoResponse {
    let app = crate::app_handle();
    let mcp_port = app
        .as_ref()
        .map(|a| crate::config::load_from_handle(a).port)
        .unwrap_or_default();
    // StartOverride::None: an agent cannot be shown what a stopped run's trunk is
    // missing, so it never gets to decide to start anyway.
    match crate::commands::tasks::change_status_inner(
        app.as_ref(),
        id,
        &body.status,
        mcp_port,
        crate::commands::tasks::StartOverride::None,
    ) {
        Ok(task) => Json(to_json(&task)).into_response(),
        // The gates speak to the caller: an agent reads this text and acts on it, so a
        // refusal travels as a body rather than a bare status code.
        Err(e) => {
            let code = match e.as_str() {
                crate::commands::tasks::ERR_NO_TASK => StatusCode::NOT_FOUND,
                // The request was fine and will work later, which is not what 400 says.
                crate::commands::tasks::ERR_NO_APP => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_REQUEST,
            };
            (code, Json(serde_json::json!({"error": e}))).into_response()
        }
    }
}

async fn submit_review(
    Path(id): Path<i64>,
    Json(body): Json<crate::services::flows::ReviewSubmission>,
) -> impl IntoResponse {
    let Some(app) = crate::app_handle() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": "App is still starting"})),
        )
            .into_response();
    };
    let port = crate::config::load_from_handle(&app).port;
    match crate::services::flows::submit_review(&db::get_db(), &app, id, &body, port) {
        Ok(outcome) => Json(to_json(&outcome)).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": error})),
        )
            .into_response(),
    }
}

async fn task_detail(Path(id): Path<i64>) -> impl IntoResponse {
    let db = db::get_db();
    let task = match tasks::get_by_id(&db, id) {
        Some(t) => t,
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let revisions = tasks::get_revisions(&db, id);
    let atts = attachments::get_by_task(&db, id);
    let commits: serde_json::Value = task
        .commits
        .as_deref()
        .and_then(|c| serde_json::from_str(c).ok())
        .unwrap_or(serde_json::json!([]));

    let mut val = to_json(&task);
    if let Some(obj) = val.as_object_mut() {
        obj.insert("commits".into(), commits);
        obj.insert("revisions".into(), to_json(&revisions));
        obj.insert("attachments".into(), to_json(&atts));
        // The Tauri command adds this too, and the two have to agree. Missing here,
        // the MCP tool's "currently running" line could never appear: whether a task
        // is running is process state, and the row it serialises does not know.
        obj.insert(
            "is_running".into(),
            serde_json::Value::Bool(crate::claude::runner::is_running(id)),
        );
    }
    Json(val).into_response()
}

#[derive(Deserialize)]
struct LogsQuery {
    limit: Option<i64>,
}

async fn task_logs(Path(id): Path<i64>, Query(q): Query<LogsQuery>) -> Json<serde_json::Value> {
    let mut logs = tasks::get_recent_logs(&db::get_db(), id, q.limit.unwrap_or(500));
    logs.reverse();
    Json(to_json(&logs))
}

async fn task_revisions(Path(id): Path<i64>) -> Json<serde_json::Value> {
    Json(to_json(&tasks::get_revisions(&db::get_db(), id)))
}

async fn project_stats(Path(pid): Path<i64>) -> Json<serde_json::Value> {
    Json(to_json(&stats::get_project_stats(&db::get_db(), pid)))
}

async fn claude_usage() -> Json<serde_json::Value> {
    Json(crate::commands::stats::ai_usage_snapshot())
}

#[derive(Deserialize)]
struct ActivityQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn project_activity(
    Path(pid): Path<i64>,
    Query(q): Query<ActivityQuery>,
) -> Json<serde_json::Value> {
    Json(to_json(&activity::get_by_project(
        &db::get_db(),
        pid,
        q.limit.unwrap_or(50),
        q.offset.unwrap_or(0),
    )))
}

async fn auth_status() -> Json<serde_json::Value> {
    Json(serde_json::json!({"enabled": crate::db::auth::is_auth_enabled(&db::get_db())}))
}

async fn get_settings() -> Json<serde_json::Value> {
    Json(to_json(&settings::get(&db::get_db())))
}

async fn update_settings(Json(body): Json<serde_json::Value>) -> Json<serde_json::Value> {
    let db = db::get_db();
    let mut current = settings::get(&db);
    if let Some(v) = body.get("launch_at_startup").and_then(|v| v.as_bool()) {
        current.launch_at_startup = v;
    }
    if let Some(v) = body.get("minimize_to_tray").and_then(|v| v.as_bool()) {
        current.minimize_to_tray = v;
    }
    if let Some(v) = body.get("confirm_before_delete").and_then(|v| v.as_bool()) {
        current.confirm_before_delete = v;
    }
    if let Some(v) = body.get("default_model").and_then(|v| v.as_str()) {
        current.default_model = v.to_string();
    }
    if let Some(v) = body.get("default_effort").and_then(|v| v.as_str()) {
        current.default_effort = v.to_string();
    }
    if let Some(v) = body.get("language").and_then(|v| v.as_str()) {
        current.language = v.to_string();
    }
    if let Some(v) = body.get("auto_open_terminal").and_then(|v| v.as_bool()) {
        current.auto_open_terminal = v;
    }
    if let Some(v) = body.get("sound_enabled").and_then(|v| v.as_bool()) {
        current.sound_enabled = v;
    }
    if let Some(v) = body.get("notify_task_completed").and_then(|v| v.as_bool()) {
        current.notify_task_completed = v;
    }
    if let Some(v) = body.get("notify_task_failed").and_then(|v| v.as_bool()) {
        current.notify_task_failed = v;
    }
    if let Some(v) = body.get("notify_task_started").and_then(|v| v.as_bool()) {
        current.notify_task_started = v;
    }
    if let Some(v) = body
        .get("notify_revision_requested")
        .and_then(|v| v.as_bool())
    {
        current.notify_revision_requested = v;
    }
    if let Some(v) = body.get("notify_queue_started").and_then(|v| v.as_bool()) {
        current.notify_queue_started = v;
    }
    if let Some(v) = body.get("notify_blocker_raised").and_then(|v| v.as_bool()) {
        current.notify_blocker_raised = v;
    }
    if let Some(v) = body.get("model_favorites") {
        if let Ok(value) = serde_json::from_value(v.clone()) {
            current.model_favorites = value;
        }
    }
    if let Some(v) = body.get("model_order") {
        if let Ok(value) = serde_json::from_value(v.clone()) {
            current.model_order = value;
        }
    }
    if let Some(v) = body.get("quick_presets") {
        if let Ok(value) = serde_json::from_value(v.clone()) {
            current.quick_presets = value;
        }
    }
    settings::update(&db, &current);
    Json(to_json(&current))
}

// ─── Artifacts ──────────────────────────────────────────────────────────────

fn artifact_data_dir() -> String {
    db::get_data_dir().to_string_lossy().to_string()
}

/// Every stored document for a project, each with the absolute path of its live copy.
///
/// The path is what makes the listing usable: an agent reads a document with its own
/// file tools, so a record without one names something it then has to go and find.
/// Saving and updating both answer with a path, and the prompt's Referenced Documents
/// section lists paths, so this is the one artifact surface that did not — and the
/// agent it serves went hunting through the home directory for the store.
///
/// Derived rather than stored: `stored_name` plus the store root is the path, and a
/// second copy in the row could disagree with where the file actually is.
async fn list_artifacts(Path(project_id): Path<i64>) -> impl IntoResponse {
    let data_dir = artifact_data_dir();
    let mut out = Vec::new();
    for artifact in db::artifacts::list_for_project(&db::get_db(), project_id) {
        let path = super::artifact_store::resolve(&data_dir, &artifact.stored_name)
            .map(|p| p.to_string_lossy().to_string());
        let mut val = to_json(&artifact);
        if let (Some(obj), Ok(path)) = (val.as_object_mut(), path) {
            obj.insert("path".into(), serde_json::Value::String(path));
        }
        out.push(val);
    }
    Json(serde_json::Value::Array(out))
}

#[derive(serde::Deserialize)]
struct SaveArtifactBody {
    title: String,
    kind: Option<String>,
    content: String,
    tags: Option<Vec<String>>,
    task_id: Option<i64>,
}

async fn save_artifact(
    Path(project_id): Path<i64>,
    Json(body): Json<SaveArtifactBody>,
) -> impl IntoResponse {
    let tags = body.tags.unwrap_or_default();
    match super::artifact_store::save(
        &db::get_db(),
        &artifact_data_dir(),
        project_id,
        &body.title,
        body.kind.as_deref().unwrap_or("other"),
        &body.content,
        &tags,
        body.task_id,
    ) {
        Ok(saved) => (
            StatusCode::CREATED,
            Json(serde_json::json!({
                "id": saved.id,
                "storedName": saved.stored_name,
                "path": saved.path,
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct UpdateArtifactBody {
    title: Option<String>,
    kind: Option<String>,
    content: Option<String>,
    tags: Option<Vec<String>>,
    task_id: Option<i64>,
}

async fn update_artifact(
    Path(id): Path<i64>,
    Json(body): Json<UpdateArtifactBody>,
) -> impl IntoResponse {
    match super::artifact_store::revise(
        &db::get_db(),
        &artifact_data_dir(),
        id,
        body.title.as_deref(),
        body.kind.as_deref(),
        body.content.as_deref(),
        body.tags.as_deref(),
        body.task_id,
    ) {
        Ok(saved) => Json(serde_json::json!({
            "id": saved.id,
            "storedName": saved.stored_name,
            "path": saved.path,
        }))
        .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
    }
}

// ─── Blockers ───────────────────────────────────────────────────────────────

use crate::claude::state_machine::{is_valid_transition, TaskStatus};
use crate::db::blockers::{self, BlockerKind, NewBlocker};
use crate::db::DbPool;
use std::time::Duration;

/// How long a raise waits for an answer when the agent does not say.
///
/// Long enough that someone at their desk answers in the same session, short
/// enough that an agent asking into an empty room stops and frees its slot
/// instead of holding a run open all afternoon.
const DEFAULT_WAIT_SECONDS: u64 = 300;

/// Ceiling on the requested wait, whatever the agent asks for.
const MAX_WAIT_SECONDS: u64 = 1800;

#[derive(serde::Deserialize)]
struct BlockerOptionBody {
    label: String,
    description: Option<String>,
}

#[derive(serde::Deserialize)]
struct RaiseBlockerBody {
    kind: String,
    question: String,
    header: Option<String>,
    context: Option<String>,
    #[serde(rename = "artifactId")]
    artifact_id: Option<i64>,
    options: Option<Vec<BlockerOptionBody>>,
    #[serde(rename = "waitSeconds")]
    wait_seconds: Option<u64>,
}

/// Validate the request, record the question, and park the task on it.
///
/// Split from the handler so it can be tested against a database of its own: the
/// handler reads the process-global pool, which a test cannot replace.
///
/// Everything an agent sends is checked here. The CHECK constraints and the
/// state machine are the last line of defence, not the first — an agent can send
/// any string it likes.
fn raise_blocker_in(db: &DbPool, task_id: i64, body: &RaiseBlockerBody) -> Result<i64, String> {
    let kind = BlockerKind::from_str(body.kind.trim())
        .ok_or_else(|| format!("unknown blocker kind: {}", body.kind))?;

    let task = crate::db::tasks::get_by_id(db, task_id).ok_or("task not found")?;
    let from = TaskStatus::from_str(task.status.as_deref().unwrap_or("backlog"))
        .unwrap_or(TaskStatus::Backlog);
    // The user may have stopped, failed or re-queued the task while the agent was
    // working. Raising a question against it would park a task nobody is running.
    if !is_valid_transition(from, TaskStatus::Blocked) {
        return Err(format!(
            "a task that is {} cannot be blocked; stop and leave the work in place",
            from
        ));
    }

    let options: Vec<(String, String)> = body
        .options
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|o| (o.label.clone(), o.description.clone().unwrap_or_default()))
        .collect();

    // The question first. If it is refused — the task already has one open — the
    // task must not be moved to blocked on the strength of a raise that failed.
    let blocker_id = blockers::create(
        db,
        &NewBlocker {
            task_id,
            kind,
            header: body.header.as_deref().unwrap_or(""),
            question: &body.question,
            context: body.context.as_deref().unwrap_or(""),
            artifact_id: body.artifact_id,
            options: &options,
        },
    )
    .map_err(|e| e.to_string())?;

    crate::db::tasks::update_status(db, task_id, TaskStatus::Blocked.as_str());
    // Waiting on a person is not work. Left running it inflates work_duration_ms
    // and can trip task_timeout_minutes into killing a task that is only waiting.
    crate::db::tasks::pause_timer(db, task_id);

    Ok(blocker_id)
}

/// How long to wait, clamped. A zero is honoured: it means "record it and tell me
/// to stop", which is what the deadline path does anyway.
fn wait_duration(requested: Option<u64>) -> Duration {
    Duration::from_secs(
        requested
            .unwrap_or(DEFAULT_WAIT_SECONDS)
            .min(MAX_WAIT_SECONDS),
    )
}

/// The body returned to the agent, answered or not.
fn raise_result_json(
    blocker_id: i64,
    answer: Option<&super::blockers::AnswerPayload>,
) -> serde_json::Value {
    match answer {
        Some(payload) => serde_json::json!({
            "blockerId": blocker_id,
            "answered": true,
            "summary": payload.summary,
            "responses": payload.responses.iter().map(|r| serde_json::json!({
                "optionId": r.option_id,
                "note": r.note,
                "freeText": r.free_text,
            })).collect::<Vec<_>>(),
        }),
        // 200 rather than an error status: a deadline is a normal outcome the
        // agent should read and act on, not a transport failure to retry.
        None => serde_json::json!({ "blockerId": blocker_id, "answered": false }),
    }
}

async fn raise_blocker(
    Path(task_id): Path<i64>,
    Json(body): Json<RaiseBlockerBody>,
) -> impl IntoResponse {
    let db = db::get_db();
    let blocker_id = match raise_blocker_in(&db, task_id, &body) {
        Ok(id) => id,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": e})),
            )
                .into_response()
        }
    };

    // Tell the board, and tell the user. The board is event-driven and does not
    // poll, so without the emit a blocked task sits there unnoticed.
    if let Some(app) = crate::app_handle() {
        use tauri::Emitter;
        if let Some(task) = crate::db::tasks::get_by_id(&db, task_id) {
            app.emit("task:updated", &task).ok();
            super::notification::notify_blocker_raised(
                &app,
                &super::notification::TaskNotification::new(&task.title, task.task_key.as_deref()),
                &body.question,
            );
        }
        app.emit(
            "blocker:raised",
            &serde_json::json!({
                "taskId": task_id,
                "blockerId": blocker_id,
            }),
        )
        .ok();
    }

    let answer =
        super::blockers::wait_for_answer(&db, blocker_id, wait_duration(body.wait_seconds)).await;
    Json(raise_result_json(blocker_id, answer.as_ref())).into_response()
}

/// The task's open question, for a client that wants to poll rather than wait.
async fn open_blocker(Path(task_id): Path<i64>) -> impl IntoResponse {
    match blockers::open_for_task(&db::get_db(), task_id) {
        Some(b) => Json(to_json(&b)).into_response(),
        None => Json(serde_json::Value::Null).into_response(),
    }
}

// ─── Agent inbox ────────────────────────────────────────────────────────────
//
// The reach-the-user path for anything that is not a task this app is running: a
// launchd job, a headless `claude -p`, a script watching a deployment. One POST
// asks a question and blocks until it is answered, so a caller needs no client
// library and no polling loop:
//
//   curl -sS -X POST localhost:4000/api/agents/ask \
//     -H 'content-type: application/json' \
//     -d '{"agent":"canary","question":"Retry or roll back?"}'
//
// Loopback and unauthenticated, like every other route here — see the module
// header. The server binds 127.0.0.1, so reaching it already means running as
// this user on this machine.

use crate::db::agent_requests;

#[derive(serde::Deserialize)]
struct AgentAskBody {
    /// Display name for the inbox. Free text: an unregistered caller still gets
    /// to say who it is.
    agent: Option<String>,
    /// Links the question to a registered agent when the caller knows its id.
    #[serde(rename = "agentId")]
    agent_id: Option<i64>,
    title: Option<String>,
    question: String,
    /// Seconds to hold the request open. Clamped by the service.
    #[serde(rename = "waitSeconds")]
    wait_seconds: Option<u64>,
}

#[derive(serde::Deserialize)]
struct AgentSayBody {
    message: String,
    /// Highest message id the caller has already seen, so a reply is not handed
    /// back twice. Omitted means "everything so far is new to me".
    #[serde(rename = "afterMessageId")]
    after_message_id: Option<i64>,
    #[serde(rename = "waitSeconds")]
    wait_seconds: Option<u64>,
    /// False to post and return immediately instead of waiting for a reply.
    wait: Option<bool>,
}

/// What a caller gets back: the reply if one came, and always the request id so
/// it can follow up on the same thread.
fn reply_json(
    request_id: i64,
    replies: Option<&Vec<agent_requests::RequestMessage>>,
) -> serde_json::Value {
    match replies {
        Some(msgs) => serde_json::json!({
            "requestId": request_id,
            "answered": true,
            "reply": msgs.iter().map(|m| m.body.as_str()).collect::<Vec<_>>().join("\n\n"),
            "messages": msgs.iter().map(|m| serde_json::json!({
                "id": m.id,
                "role": m.role,
                "body": m.body,
                "createdAt": m.created_at,
            })).collect::<Vec<_>>(),
        }),
        // 200, not an error: a deadline is a normal outcome the caller should read
        // and act on, not a transport failure to retry. The question stays in the
        // inbox either way.
        None => serde_json::json!({ "requestId": request_id, "answered": false }),
    }
}

fn notify_inbox_changed(request_id: i64, agent_name: &str, question: &str) {
    if let Some(app) = crate::app_handle() {
        use tauri::Emitter;
        app.emit(
            "inbox:changed",
            &serde_json::json!({ "requestId": request_id }),
        )
        .ok();
        super::notification::notify_agent_needs_help(&app, agent_name, question);
    }
}

/// Asks the user something and waits for the answer.
async fn agent_ask(Json(body): Json<AgentAskBody>) -> impl IntoResponse {
    let db = db::get_db();
    let agent_name = body
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("agent")
        .to_string();
    let title = body.title.clone().unwrap_or_default();

    let request_id =
        match agent_requests::open(&db, body.agent_id, &agent_name, &title, &body.question) {
            Ok(id) => id,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response()
            }
        };

    notify_inbox_changed(request_id, &agent_name, &body.question);

    let replies = super::agent_inbox::wait_for_reply(
        &db,
        request_id,
        0,
        super::agent_inbox::wait_duration(body.wait_seconds),
    )
    .await;
    Json(reply_json(request_id, replies.as_ref())).into_response()
}

/// Adds a turn to an existing conversation, optionally waiting for the response.
async fn agent_say(Path(id): Path<i64>, Json(body): Json<AgentSayBody>) -> impl IntoResponse {
    let db = db::get_db();
    if let Err(e) = agent_requests::add_message(&db, id, agent_requests::ROLE_AGENT, &body.message)
    {
        let code = match e {
            crate::error::AppError::NotFound(_) => StatusCode::NOT_FOUND,
            _ => StatusCode::BAD_REQUEST,
        };
        return (code, Json(serde_json::json!({ "error": e.to_string() }))).into_response();
    }

    let agent_name = agent_requests::get(&db, id)
        .map(|r| r.agent_name)
        .unwrap_or_else(|| "agent".into());
    notify_inbox_changed(id, &agent_name, &body.message);

    if body.wait == Some(false) {
        return Json(serde_json::json!({ "requestId": id, "answered": false })).into_response();
    }

    // The cursor defaults to "everything so far is new": a caller that omits it is
    // asking for whatever the user says next, and its own turn is not a user turn
    // so it cannot be returned by mistake.
    let after = body.after_message_id.unwrap_or(0);
    let replies = super::agent_inbox::wait_for_reply(
        &db,
        id,
        after,
        super::agent_inbox::wait_duration(body.wait_seconds),
    )
    .await;
    Json(reply_json(id, replies.as_ref())).into_response()
}

/// What the user has asked this agent and is waiting on it for.
///
/// The inbound half of the conversation. An agent calls this at the start of a
/// cycle, acts on anything it finds, and answers with `/say`. Cheap and empty
/// almost always, so it costs a polling agent nothing to check:
///
///   curl -sS 'localhost:4000/api/agents/pending?agent=canary-remediator'
///
/// Keyed by name, so an agent needs to know only what it is called — not its row
/// id, and not whether it has been registered in the board at all.
async fn agent_pending(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(agent) = params
        .get("agent")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "agent query parameter is required" })),
        )
            .into_response();
    };
    let pending = agent_requests::pending_for_agent(&db::get_db(), agent);
    Json(serde_json::json!({
        "agent": agent,
        "count": pending.len(),
        "requests": pending.iter().map(|r| serde_json::json!({
            "requestId": r.id,
            "title": r.title,
            // The full thread: a follow-up needs what was already said to make sense.
            "messages": r.messages.iter().map(|m| serde_json::json!({
                "id": m.id,
                "role": m.role,
                "body": m.body,
                "createdAt": m.created_at,
            })).collect::<Vec<_>>(),
            // What to act on now, lifted out so a caller does not have to walk the
            // thread to find the newest thing said to it.
            "ask": r.messages.last().map(|m| m.body.clone()).unwrap_or_default(),
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// The whole conversation, for a caller that would rather poll than hold a
/// request open — a cron job that checks back on its next run, say.
async fn agent_request_state(Path(id): Path<i64>) -> impl IntoResponse {
    match agent_requests::get(&db::get_db(), id) {
        Some(req) => Json(serde_json::json!({
            "id": req.id,
            "agentId": req.agent_id,
            "agent": req.agent_name,
            "title": req.title,
            "status": req.status,
            "createdAt": req.created_at,
            "lastActivityAt": req.last_activity_at,
            "messages": req.messages.iter().map(|m| serde_json::json!({
                "id": m.id,
                "role": m.role,
                "body": m.body,
                "createdAt": m.created_at,
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "No such request" })),
        )
            .into_response(),
    }
}

/// Ends the exchange from the agent's side, so an answered question stops showing
/// as something the user still has to deal with.
async fn agent_close(Path(id): Path<i64>) -> impl IntoResponse {
    let db = db::get_db();
    if let Err(e) = agent_requests::close(&db, id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    // Release anything parked on it. Usually nobody is — the caller closing a
    // request is normally the one that opened it — but a second process sharing
    // the thread would otherwise wait out the safety-net re-check for an answer
    // that is never coming.
    super::agent_inbox::notify_replied(id);
    if let Some(app) = crate::app_handle() {
        use tauri::Emitter;
        app.emit("inbox:changed", &serde_json::json!({ "requestId": id }))
            .ok();
    }
    Json(serde_json::json!({ "requestId": id, "closed": true })).into_response()
}

#[cfg(test)]
mod blocker_tests {
    use super::*;
    use parking_lot::Mutex;
    use rusqlite::{params, Connection};
    use std::sync::Arc;

    /// Mirrors the real startup path in `db::init_db`.
    ///
    /// `run_migrations` is not optional here: `tasks.deleted_at` is added by a
    /// migration rather than by `create_tables`, and `tasks::get_by_id` filters on
    /// it — so without migrations every lookup fails on a missing column and reads
    /// as "task not found".
    fn test_db() -> DbPool {
        let conn = Connection::open_in_memory().expect("in-memory db");
        crate::db::schema::create_tables(&conn);
        crate::db::schema::run_migrations(&conn);
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        Arc::new(Mutex::new(conn))
    }

    /// A task that is running, with its work timer ticking.
    fn seed_running_task(db: &DbPool, id: i64) -> i64 {
        let conn = db.lock();
        conn.execute(
            "INSERT OR IGNORE INTO projects (id,name,slug,working_dir)
             VALUES (1,'B','b','/repo')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (id,project_id,title,status,started_at,last_resumed_at)
             VALUES (?1,1,'t','in_progress',datetime('now','localtime'),
                     datetime('now','localtime'))",
            params![id],
        )
        .unwrap();
        id
    }

    fn body(kind: &str, question: &str) -> RaiseBlockerBody {
        RaiseBlockerBody {
            kind: kind.into(),
            question: question.into(),
            header: None,
            context: None,
            artifact_id: None,
            options: None,
            wait_seconds: None,
        }
    }

    fn with_options(mut b: RaiseBlockerBody, labels: &[&str]) -> RaiseBlockerBody {
        b.options = Some(
            labels
                .iter()
                .map(|l| BlockerOptionBody {
                    label: (*l).into(),
                    description: None,
                })
                .collect(),
        );
        b
    }

    fn status_of(db: &DbPool, id: i64) -> String {
        db.lock()
            .query_row("SELECT status FROM tasks WHERE id=?1", params![id], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn timer_paused(db: &DbPool, id: i64) -> bool {
        db.lock()
            .query_row(
                "SELECT last_resumed_at IS NULL FROM tasks WHERE id=?1",
                params![id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    }

    #[test]
    fn raising_a_blocker_moves_the_task_to_blocked_and_pauses_its_timer() {
        let db = test_db();
        let t = seed_running_task(&db, 601);

        let id = raise_blocker_in(
            &db,
            t,
            &with_options(
                body("single_choice", "Which auth flow?"),
                &["PKCE", "Implicit"],
            ),
        )
        .expect("should be accepted");

        assert_eq!(status_of(&db, t), "blocked");
        // Waiting on a human is not work; counting it can trip task_timeout_minutes.
        assert!(timer_paused(&db, t));
        assert_eq!(blockers::options(&db, id).len(), 2);
    }

    #[test]
    fn a_blocker_with_an_unknown_kind_is_rejected() {
        let db = test_db();
        let t = seed_running_task(&db, 602);

        // The agent can send anything; the CHECK constraint must not be the first
        // line of defence.
        assert!(raise_blocker_in(&db, t, &body("whatever", "?")).is_err());
        assert_eq!(status_of(&db, t), "in_progress");
    }

    #[test]
    fn a_choice_blocker_with_no_options_is_rejected() {
        let db = test_db();
        let t = seed_running_task(&db, 603);

        // A select with nothing to select is unanswerable.
        assert!(raise_blocker_in(&db, t, &body("single_choice", "Which?")).is_err());
        // And the task must not be left blocked on a question that was refused.
        assert_eq!(status_of(&db, t), "in_progress");
        assert!(!timer_paused(&db, t));
    }

    #[test]
    fn a_blocker_against_a_task_nobody_is_running_is_rejected() {
        let db = test_db();
        let t = seed_running_task(&db, 604);
        crate::db::tasks::update_status(&db, t, "failed");

        // The user stopped the task while the agent was working. Parking it on a
        // question would strand a task no one is running.
        let err = raise_blocker_in(&db, t, &body("free_text", "still there?")).unwrap_err();

        assert!(err.contains("cannot be blocked"), "got: {err}");
        assert_eq!(status_of(&db, t), "failed");
    }

    #[test]
    fn a_blocker_for_a_missing_task_is_rejected() {
        let db = test_db();

        assert!(raise_blocker_in(&db, 9_999, &body("free_text", "?")).is_err());
    }

    #[test]
    fn a_second_blocker_on_one_task_is_refused_without_disturbing_the_first() {
        let db = test_db();
        let t = seed_running_task(&db, 605);
        let first = raise_blocker_in(&db, t, &body("free_text", "first?")).unwrap();

        // Already blocked, so the transition is refused before storage even sees it.
        assert!(raise_blocker_in(&db, t, &body("free_text", "second?")).is_err());

        assert_eq!(blockers::open_for_task(&db, t).map(|b| b.id), Some(first));
    }

    #[test]
    fn an_empty_question_is_rejected() {
        let db = test_db();
        let t = seed_running_task(&db, 606);

        assert!(raise_blocker_in(&db, t, &body("free_text", "   ")).is_err());
        assert_eq!(status_of(&db, t), "in_progress");
    }

    #[test]
    fn the_wait_is_clamped_to_something_sane() {
        // An agent asking to wait for a week would hold a run open for a week.
        assert_eq!(
            wait_duration(Some(u64::MAX)),
            Duration::from_secs(MAX_WAIT_SECONDS)
        );
        assert_eq!(
            wait_duration(None),
            Duration::from_secs(DEFAULT_WAIT_SECONDS)
        );
        // Zero is honoured: record the question and tell me to stop.
        assert_eq!(wait_duration(Some(0)), Duration::ZERO);
    }

    #[tokio::test]
    async fn a_raise_that_nobody_answers_reports_the_deadline_rather_than_an_error() {
        let db = test_db();
        let t = seed_running_task(&db, 607);
        let id = raise_blocker_in(&db, t, &body("free_text", "anyone?")).unwrap();

        let answer = super::super::blockers::wait_for_answer(&db, id, Duration::ZERO).await;
        let out = raise_result_json(id, answer.as_ref());

        assert_eq!(out["answered"], serde_json::json!(false));
        assert_eq!(out["blockerId"], serde_json::json!(id));
        // The task stays blocked, to be resumed with the answer later.
        assert_eq!(status_of(&db, t), "blocked");
    }

    #[tokio::test]
    async fn an_answered_raise_returns_the_summary_and_the_responses() {
        let db = test_db();
        let t = seed_running_task(&db, 608);
        let id = raise_blocker_in(
            &db,
            t,
            &with_options(body("single_choice", "Which?"), &["PKCE"]),
        )
        .unwrap();
        let option_id = blockers::options(&db, id)[0].id;
        blockers::answer(
            &db,
            id,
            &[crate::db::blockers::BlockerResponse::option(
                option_id,
                Some("web only"),
            )],
        )
        .unwrap();

        let answer = super::super::blockers::wait_for_answer(&db, id, Duration::from_secs(5)).await;
        let out = raise_result_json(id, answer.as_ref());

        assert_eq!(out["answered"], serde_json::json!(true));
        assert_eq!(out["summary"], serde_json::json!("PKCE (web only)"));
        assert_eq!(
            out["responses"][0]["optionId"],
            serde_json::json!(option_id)
        );
        assert_eq!(out["responses"][0]["note"], serde_json::json!("web only"));
    }

    #[test]
    fn the_body_accepts_the_field_names_the_mcp_tool_sends() {
        // camelCase over the wire, snake_case in Rust. A rename that drifts makes
        // the field silently arrive as None.
        let parsed: RaiseBlockerBody = serde_json::from_value(serde_json::json!({
            "kind": "multi_choice",
            "question": "Which paths?",
            "header": "Scope",
            "context": "already read the router",
            "artifactId": 7,
            "options": [{"label": "Read", "description": "cached"}, {"label": "Write"}],
            "waitSeconds": 42
        }))
        .expect("the MCP tool's body must deserialise");

        assert_eq!(parsed.artifact_id, Some(7));
        assert_eq!(parsed.wait_seconds, Some(42));
        assert_eq!(parsed.options.as_ref().unwrap().len(), 2);
        assert_eq!(parsed.options.as_ref().unwrap()[1].description, None);
    }
}

/// The tests that go over real HTTP, through the real router.
///
/// Kept apart from `blocker_tests` because they initialise the process-global database
/// pool the handlers read, and `OnceCell` takes the first setter only. So every test
/// here shares one database: [`shared_db`] hands back a pool onto the same file, and
/// tests keep to their own task ids rather than their own schema. Nothing removes the
/// directory — a second test would pull the file out from under a first still running.
#[cfg(test)]
mod http_route_tests {
    use super::*;
    use crate::db::blockers::{self, BlockerResponse};
    use std::time::Duration;

    /// The process-global pool, initialised exactly once.
    ///
    /// `get_or_init` blocks every other caller until the first finishes, which is the
    /// point: two `init_db` calls racing on `PRAGMA journal_mode = WAL` fail with
    /// "database is locked", and these tests run in parallel.
    fn shared_db() -> DbPool {
        static POOL: std::sync::OnceLock<DbPool> = std::sync::OnceLock::new();
        POOL.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("cb-http-routes-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            match crate::db::init_db(&dir.to_string_lossy()) {
                Ok(pool) => pool,
                Err(e) => panic!("init_db: {e}"),
            }
        })
        .clone()
    }

    /// Serve the real router on an ephemeral port and return its base URL.
    async fn serve() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, router()).await.ok();
        });
        base
    }

    fn status_of(db: &DbPool, id: i64) -> String {
        db.lock()
            .query_row(
                "SELECT status FROM tasks WHERE id=?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// The bridge an agent moves a task through, and the gates it must not get past.
    ///
    /// This route used to write the status and return 200 whatever the request said.
    /// Every assertion here failed then: an unmet prerequisite was ignored, an illegal
    /// transition was applied, and a task landed In Progress with no agent behind it and
    /// no way back — the queue only ever reconsiders Backlog.
    #[tokio::test]
    async fn the_status_route_refuses_what_the_board_would_refuse() {
        let db = shared_db();
        let (parent, child, lone) = (801, 802, 803);
        {
            let conn = db.lock();
            conn.execute(
                "INSERT OR IGNORE INTO projects (id,name,slug,working_dir)
                 VALUES (1,'B','b','/repo')",
                [],
            )
            .unwrap();
            for (id, title) in [(parent, "discovery service"), (child, "wire the tab")] {
                conn.execute(
                    "INSERT OR REPLACE INTO tasks (id,project_id,title,status)
                     VALUES (?1,1,?2,'backlog')",
                    rusqlite::params![id, title],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT OR REPLACE INTO tasks (id,project_id,title,status)
                 VALUES (?1,1,'on its own','backlog')",
                rusqlite::params![lone],
            )
            .unwrap();
            conn.execute(
                "INSERT OR IGNORE INTO task_dependencies (task_id,depends_on_id,condition_type)
                 VALUES (?1,?2,'always')",
                rusqlite::params![child, parent],
            )
            .unwrap();
        }

        let base = serve().await;
        let client = reqwest::Client::new();
        let patch = |id: i64, status: &str| {
            let (client, url, status) = (
                client.clone(),
                format!("{}/api/tasks/{}/status", base, id),
                status.to_string(),
            );
            async move {
                client
                    .patch(&url)
                    .json(&serde_json::json!({"status": status}))
                    .send()
                    .await
                    .unwrap()
            }
        };

        // ── An unmet prerequisite is refused, and named ──
        let res = patch(child, "in_progress").await;
        assert_eq!(res.status(), reqwest::StatusCode::BAD_REQUEST);
        let body: serde_json::Value = res.json().await.unwrap();
        let err = body["error"].as_str().unwrap_or_default().to_string();
        assert!(
            err.contains("discovery service"),
            "the refusal must name what has to run first, got {err:?}"
        );
        assert_eq!(status_of(&db, child), "backlog", "a refusal must not write");

        // ── An illegal transition is refused ──
        let res = patch(child, "testing").await;
        assert_eq!(res.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_eq!(status_of(&db, child), "backlog");

        // ── An unknown status is refused rather than stored verbatim ──
        // tasks.status carries no CHECK, so this route was free to write anything.
        let res = patch(child, "nonsense").await;
        assert_eq!(res.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_eq!(status_of(&db, child), "backlog");

        // ── A task nobody has is a 404, not a refused start ──
        assert_eq!(
            patch(999_999, "in_progress").await.status(),
            reqwest::StatusCode::NOT_FOUND
        );

        // ── A start that passes every gate still needs the app to run the agent ──
        // There is no AppHandle in a test, which is the case this asserts: the status is
        // left alone rather than written for an agent that was never going to start.
        let res = patch(lone, "in_progress").await;
        assert_eq!(res.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            status_of(&db, lone),
            "backlog",
            "the status must not move without the side effects that give it meaning"
        );
    }

    /// The detail route's shape, which the MCP bridge reads.
    ///
    /// `commits` is a list on the wire, not the JSON string the column holds, and it is
    /// a list even when the task has none. The bridge parsed it a second time, which on
    /// an empty list asks `JSON.parse` to read `''` — so `get_task_detail` failed with
    /// "Unexpected end of JSON input" for every task that had not committed anything,
    /// which is most of them.
    #[tokio::test]
    async fn the_detail_route_serves_commits_as_a_list_even_when_there_are_none() {
        let db = shared_db();
        let (bare, committed) = (811, 812);
        {
            let conn = db.lock();
            conn.execute(
                "INSERT OR IGNORE INTO projects (id,name,slug,working_dir)
                 VALUES (1,'B','b','/repo')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO tasks (id,project_id,title,status)
                 VALUES (?1,1,'nothing committed','backlog')",
                rusqlite::params![bare],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO tasks (id,project_id,title,status,commits)
                 VALUES (?1,1,'has commits','done','[\"abc1234\",\"def5678\"]')",
                rusqlite::params![committed],
            )
            .unwrap();
        }

        let base = serve().await;
        let client = reqwest::Client::new();
        let detail = |id: i64| {
            let (client, url) = (client.clone(), format!("{}/api/tasks/{}/detail", base, id));
            async move {
                client
                    .get(&url)
                    .send()
                    .await
                    .unwrap()
                    .json::<serde_json::Value>()
                    .await
                    .unwrap()
            }
        };

        let d = detail(bare).await;
        assert_eq!(
            d["commits"],
            serde_json::json!([]),
            "an empty list, not null and not a string"
        );
        // False for a task that is not running. This route used to serialise the
        // struct's default and never ask the runner, so the answer was `false`
        // whatever was happening — a claim only a live process can disprove, so the
        // truthful case is checked by hand rather than here.
        assert_eq!(d["is_running"], serde_json::json!(false));
        assert_eq!(d["revisions"], serde_json::json!([]));
        assert_eq!(d["attachments"], serde_json::json!([]));

        let d = detail(committed).await;
        assert_eq!(d["commits"], serde_json::json!(["abc1234", "def5678"]));
    }

    /// A listed document names where it lives.
    ///
    /// Without the path the bridge can only give an id and a title, and the agent has
    /// no way to read the document except to search the filesystem for it — which is
    /// what one did, four `find` commands and nineteen seconds deep, for a store at a
    /// fixed location the app knew all along.
    #[tokio::test]
    async fn a_listed_document_says_where_to_read_it() {
        let db = shared_db();
        db.lock()
            .execute(
                "INSERT OR IGNORE INTO projects (id,name,slug,working_dir)
                 VALUES (1,'B','b','/repo')",
                [],
            )
            .unwrap();
        let base = serve().await;

        let created: serde_json::Value = reqwest::Client::new()
            .post(format!("{}/api/projects/1/artifacts", base))
            .json(&serde_json::json!({
                "title": "Where things live",
                "kind": "doc",
                "content": "# Where things live\n\nA note.\n",
                "tags": ["reference"],
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let saved_path = created["path"]
            .as_str()
            .unwrap_or_else(|| panic!("save must answer with a path, got {created}"))
            .to_string();

        let listed: serde_json::Value = reqwest::get(format!("{}/api/projects/1/artifacts", base))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let mine = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == created["id"])
            .expect("the document just saved is in the listing");

        // The same path saving reported. Two surfaces disagreeing about where a
        // document is would be worse than one of them staying quiet.
        assert_eq!(mine["path"].as_str(), Some(saved_path.as_str()));
        assert!(
            std::path::Path::new(&saved_path).is_file(),
            "and it names a file that exists: {saved_path}"
        );
    }

    #[tokio::test]
    async fn an_agent_raises_a_question_over_http_and_gets_the_answer_back() {
        let db = shared_db();

        let task_id = 701;
        {
            let conn = db.lock();
            conn.execute(
                "INSERT OR IGNORE INTO projects (id,name,slug,working_dir)
                 VALUES (1,'B','b','/repo')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO tasks (id,project_id,title,status,last_resumed_at)
                 VALUES (?1,1,'t','in_progress',datetime('now','localtime'))",
                rusqlite::params![task_id],
            )
            .unwrap();
        }

        let base = serve().await;
        let client = reqwest::Client::new();
        let url = format!("{}/api/tasks/{}/blockers", base, task_id);

        // ── The raise, with a wait long enough to be answered in flight ──
        let raising = {
            let client = client.clone();
            let url = url.clone();
            tokio::spawn(async move {
                client
                    .post(&url)
                    .json(&serde_json::json!({
                        "kind": "single_choice",
                        "header": "Auth flow",
                        "question": "Which auth flow?",
                        "options": [{"label": "PKCE", "description": "recommended"},
                                    {"label": "Implicit"}],
                        "waitSeconds": 30
                    }))
                    .send()
                    .await
                    .unwrap()
                    .json::<serde_json::Value>()
                    .await
                    .unwrap()
            })
        };

        // Wait for the request to have landed and parked.
        let mut open = None;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            open = blockers::open_for_task(&db, task_id);
            if open.is_some() {
                break;
            }
        }
        let open = open.expect("the raise should have recorded a question");
        assert_eq!(open.header, "Auth flow");
        assert_eq!(open.options.len(), 2);
        // The board sees it as blocked, with its timer stopped, while the agent waits.
        let (status, resumed): (String, Option<String>) = {
            let conn = db.lock();
            conn.query_row(
                "SELECT status, last_resumed_at FROM tasks WHERE id=?1",
                rusqlite::params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(status, "blocked");
        assert_eq!(resumed, None, "the work timer must be paused while waiting");

        // ── The user answers ──
        let option_id = open.options[0].id;
        blockers::answer(
            &db,
            open.id,
            &[BlockerResponse::option(option_id, Some("web only"))],
        )
        .unwrap();
        super::super::blockers::notify_settled(open.id);

        // ── The still-open request returns with the answer ──
        let body = tokio::time::timeout(Duration::from_secs(10), raising)
            .await
            .expect("the raise should return once answered")
            .unwrap();
        assert_eq!(body["answered"], serde_json::json!(true));
        assert_eq!(body["summary"], serde_json::json!("PKCE (web only)"));
        assert_eq!(body["responses"][0]["note"], serde_json::json!("web only"));

        // ── Answering frees the question, but not yet the task ──
        // Storage will accept another question now, and the transition check is
        // what refuses it: the task is still `blocked` until something moves it
        // back to `in_progress`. That is Task 5's answer_blocker command; here the
        // test stands in for it.
        let while_still_blocked = client
            .post(&url)
            .json(&serde_json::json!({"kind": "free_text", "question": "again?"}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            while_still_blocked.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "a blocked task must not be able to raise a second question"
        );
        crate::db::tasks::update_status(&db, task_id, "in_progress");

        // ── A deadline is a 200 with answered:false, not a transport error ──
        let second: serde_json::Value = client
            .post(&url)
            .json(&serde_json::json!({
                "kind": "free_text", "question": "anyone there?", "waitSeconds": 0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(second["answered"], serde_json::json!(false));
        assert!(second["blockerId"].as_i64().unwrap() > 0);

        // ── A bad kind is rejected before anything is written ──
        let bad = client
            .post(&url)
            .json(&serde_json::json!({"kind": "whatever", "question": "?"}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
    }
}
