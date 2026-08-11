use crate::{
    db::{self, flows as flow_db},
    services::flows as flow_service,
};
use tauri::{AppHandle, Emitter};

fn normalized(mut input: flow_db::FlowInput) -> Result<flow_db::FlowInput, String> {
    input.name = input.name.trim().to_string();
    input.description = input.description.trim().to_string();
    if input.name.is_empty() {
        return Err("Flow name is required".into());
    }
    Ok(input)
}

#[tauri::command]
pub fn list_flows(project_id: i64) -> Vec<flow_db::Flow> {
    flow_db::list_for_project(&db::get_db(), project_id)
}

#[tauri::command]
pub fn get_flow(id: i64) -> Result<flow_db::Flow, String> {
    flow_db::try_get(&db::get_db(), id)
        .map_err(String::from)?
        .ok_or_else(|| "Flow not found".into())
}

#[tauri::command]
pub fn save_flow(
    app: AppHandle,
    id: Option<i64>,
    input: flow_db::FlowInput,
) -> Result<flow_db::Flow, String> {
    let input = normalized(input)?;
    let db = db::get_db();
    let validation = flow_service::validate_graph(&db, input.project_id, &input.graph);
    if !validation.is_valid() {
        return Err(validation.errors.join("\n"));
    }
    let id = flow_db::save(&db, id, &input).map_err(String::from)?;
    let flow = flow_db::get(&db, id).ok_or("Flow disappeared after saving")?;
    app.emit("flow:updated", &flow).ok();
    Ok(flow)
}

#[tauri::command]
pub fn delete_flow(app: AppHandle, id: i64) -> Result<(), String> {
    flow_db::delete(&db::get_db(), id).map_err(String::from)?;
    app.emit("flow:deleted", serde_json::json!({"id": id})).ok();
    Ok(())
}

#[tauri::command]
pub fn validate_flow(project_id: i64, graph: flow_db::FlowGraph) -> flow_service::FlowValidation {
    flow_service::validate_graph(&db::get_db(), project_id, &graph)
}

#[tauri::command]
pub fn start_flow_run(app: AppHandle, flow_id: i64) -> Result<flow_db::FlowRun, String> {
    let db = db::get_db();
    let flow = flow_db::get(&db, flow_id).ok_or("Flow not found")?;
    let project = db::projects::get_by_id(&db, flow.project_id).ok_or("Project not found")?;
    let validation = flow_service::validate_graph(&db, flow.project_id, &flow.graph);
    if !validation.is_valid() {
        return Err(validation.errors.join("\n"));
    }
    let base = project.pr_base_branch.as_deref().unwrap_or("main");
    let stamp = chrono::Utc::now().timestamp_millis();
    let slug = crate::claude::runner::generate_branch_slug(&flow.name);
    let trunk = crate::claude::runner::sanitize_branch_name(&format!(
        "trunk/flow/{}-{}",
        if slug.is_empty() {
            "run"
        } else {
            slug.as_str()
        },
        stamp
    ));
    flow_service::start_flow_run(&db, &app, &flow, &trunk, base)
}

#[tauri::command]
pub fn list_flow_runs(project_id: i64) -> Vec<flow_db::FlowRun> {
    flow_db::list_runs(&db::get_db(), project_id)
}

#[tauri::command]
pub fn get_flow_run(id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let run = flow_db::get_run(&db, id).ok_or("Flow run not found")?;
    let nodes: Vec<_> = flow_db::run_nodes(&db, id)
        .into_iter()
        .map(|node| {
            let task = db::tasks::get_for_ui(&db, node.task_id);
            serde_json::json!({
                "runId": node.run_id,
                "nodeId": node.node_id,
                "taskId": node.task_id,
                "agentId": node.agent_id,
                "kind": node.kind,
                "status": task.as_ref().and_then(|task| task.status.as_deref()).unwrap_or("backlog"),
                "isRunning": crate::claude::runner::is_running(node.task_id)
                    || crate::claude::runner::is_starting(node.task_id),
            })
        })
        .collect();
    Ok(serde_json::json!({
        "run": run,
        "nodes": nodes,
    }))
}

#[tauri::command]
pub fn stop_flow_run(app: AppHandle, id: i64) -> Result<flow_db::FlowRun, String> {
    flow_service::stop_flow_run(&db::get_db(), &app, id)
}

#[tauri::command]
pub fn submit_review(
    app: AppHandle,
    task_id: i64,
    submission: flow_service::ReviewSubmission,
    mcp_port: u16,
) -> Result<flow_service::ReviewOutcome, String> {
    flow_service::submit_review(&db::get_db(), &app, task_id, &submission, mcp_port)
}
