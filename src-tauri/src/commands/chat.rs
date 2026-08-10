use crate::db::{self, orchestrator, projects, tasks};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use tauri::{AppHandle, Emitter};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

static ACTIVE_ORCHESTRATORS: Lazy<Mutex<HashMap<i64, u32>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorResponse {
    thread: orchestrator::OrchestratorThread,
    message: orchestrator::OrchestratorMessage,
}

#[derive(Default)]
struct RunOutput {
    response: String,
    session_id: Option<String>,
    resolved_model: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cost: f64,
}

fn is_codex_model(model: &str) -> bool {
    let id = model.trim().to_ascii_lowercase();
    id.starts_with("gpt-")
        || id.starts_with("o1")
        || id.starts_with("o3")
        || id.starts_with("o4")
        || id.starts_with("codex")
}

fn normalize_effort(provider: &str, effort: &str) -> String {
    let valid = if provider == "codex" {
        ["minimal", "low", "medium", "high", "xhigh"].as_slice()
    } else {
        ["low", "medium", "high", "xhigh", "max"].as_slice()
    };
    if valid.contains(&effort) {
        effort.to_string()
    } else {
        "medium".into()
    }
}

fn project_snapshot(db: &db::DbPool, project_id: i64) -> String {
    let all_tasks = tasks::get_by_project(db, project_id);
    let task_summary = all_tasks
        .iter()
        .take(60)
        .map(|task| {
            format!(
                "- [{}] {} ({}){}",
                task.task_key.as_deref().unwrap_or(""),
                task.title,
                task.status.as_deref().unwrap_or("backlog"),
                if task.is_running { " [RUNNING]" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{}\n\n## Current Board Snapshot\n{}",
        db::workspaces::context_envelope(db, project_id, None),
        task_summary
    )
}

fn orchestrator_prompt(
    db: &db::DbPool,
    thread: &orchestrator::OrchestratorThread,
    user_message: &str,
) -> Result<String, String> {
    let project = projects::get_by_id(db, thread.project_id).ok_or("Project not found")?;
    let first_turn = thread.session_id.as_deref().unwrap_or("").is_empty();
    let transcript = if first_turn {
        let mut messages = thread
            .parent_thread_id
            .map(|parent_id| {
                orchestrator::messages_through(db, parent_id, thread.forked_from_message_id)
            })
            .unwrap_or_default();
        messages.extend(orchestrator::messages(db, thread.id));
        let prior = messages
            .iter()
            .rev()
            .skip(1)
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|message| {
                format!(
                    "**{}:** {}",
                    message.role,
                    message.content.chars().take(1800).collect::<String>()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        if prior.is_empty() {
            String::new()
        } else {
            format!("\n## Persisted Conversation Handoff\n{}\n", prior)
        }
    } else {
        String::new()
    };
    let lead = if first_turn {
        format!(
            r#"You are the Team Lead for the Claude Board project **{}**.

You coordinate the whole project across every configured repository. You may inspect all repositories and use Claude Board MCP tools to manage tasks, documents, priorities, and status. You are not an untracked implementation worker: repository edits, builds, tests, migrations, or other potentially long work must be delegated into a tracked Board task with the correct repository targets. Remain available to the user after delegation.

Operating rules:
- Treat a Board task as one logical job that may span multiple repositories.
- Use project memory, workspace maps, task handoffs, and repository instructions to maintain continuity.
- Create a background task when work is likely to take more than a few minutes, needs code changes, runs tests/builds, or requires sustained multi-step investigation.
- Use list_project_roots before delegation when repository IDs are not already clear. Use delegate_task for long or mutating work, normally with model `{}` and effort `{}` unless another configured model is materially better.
- You may create, update, prioritize, inspect, and start tasks. Never delete tasks, push branches, create PRs, merge, or abandon work without explicit user confirmation.
- Answer ordinary questions directly and concisely.
- When delegating, tell the user which task was created, its repositories, model, and status.
- Never claim to have read a repository you did not inspect.
"#,
            project.name, thread.model, thread.effort,
        )
    } else {
        String::new()
    };
    Ok(format!(
        "{}\n{}\n{}\n\n## User Message\n{}",
        lead,
        transcript,
        project_snapshot(db, thread.project_id),
        user_message
    ))
}

fn root_dirs(db: &db::DbPool, project_id: i64) -> Result<(String, Vec<String>), String> {
    let project = projects::get_by_id(db, project_id).ok_or("Project not found")?;
    let roots = db::workspaces::list_roots(db, project_id);
    if roots.is_empty() {
        return Ok((project.working_dir, vec![]));
    }
    let primary = roots
        .iter()
        .find(|root| root.is_primary)
        .unwrap_or(&roots[0])
        .path
        .clone();
    let additional = roots
        .into_iter()
        .filter(|root| root.path != primary)
        .map(|root| root.path)
        .collect();
    Ok((primary, additional))
}

fn mcp_config(mcp_port: u16) -> Option<String> {
    let path = crate::claude::runner::resolve_mcp_sidecar()?;
    Some(
        serde_json::json!({
            "mcpServers": {
                "claude-board": {
                    "command": "node",
                    "args": [path.to_string_lossy()],
                    "env": { "CLAUDE_BOARD_URL": format!("http://localhost:{}", mcp_port) }
                }
            }
        })
        .to_string(),
    )
}

fn claude_args(
    thread: &orchestrator::OrchestratorThread,
    prompt: &str,
    additional_dirs: &[String],
    mcp_port: u16,
) -> Vec<String> {
    let mut args = vec![
        "-p".into(),
        prompt.into(),
        "--model".into(),
        thread.model.clone(),
        "--output-format".into(),
        "json".into(),
    ];
    if let Some(session) = thread.session_id.as_deref().filter(|id| !id.is_empty()) {
        args.extend(["--resume".into(), session.into()]);
    }
    if let Some(config) = mcp_config(mcp_port) {
        args.extend(["--mcp-config".into(), config]);
    }
    for dir in additional_dirs {
        args.extend(["--add-dir".into(), dir.clone()]);
    }
    for tool in [
        "Read",
        "Glob",
        "Grep",
        "Bash(git status:*)",
        "Bash(git log:*)",
        "Bash(git diff:*)",
        "Bash(git show:*)",
        "Bash(git branch:*)",
        "mcp__claude-board__list_projects",
        "mcp__claude-board__list_project_roots",
        "mcp__claude-board__list_tasks",
        "mcp__claude-board__create_task",
        "mcp__claude-board__delegate_task",
        "mcp__claude-board__update_task",
        "mcp__claude-board__change_task_status",
        "mcp__claude-board__get_task_detail",
        "mcp__claude-board__list_task_summary",
        "mcp__claude-board__list_artifacts",
        "mcp__claude-board__save_artifact",
        "mcp__claude-board__update_artifact",
    ] {
        args.extend(["--allowedTools".into(), tool.into()]);
    }
    for tool in [
        "Write",
        "Edit",
        "NotebookEdit",
        "Bash(rm:*)",
        "Bash(git commit:*)",
        "Bash(git push:*)",
    ] {
        args.extend(["--disallowedTools".into(), tool.into()]);
    }
    let effort = normalize_effort("claude", &thread.effort);
    if effort != "medium" {
        args.extend(["--effort".into(), effort]);
    }
    args
}

fn codex_args(
    thread: &orchestrator::OrchestratorThread,
    prompt: &str,
    additional_dirs: &[String],
    mcp_port: u16,
) -> Vec<String> {
    let effort = normalize_effort("codex", &thread.effort);
    let mut args = vec![
        "exec".into(),
        "--json".into(),
        "--model".into(),
        thread.model.clone(),
        "--skip-git-repo-check".into(),
        "-c".into(),
        "approval_policy=\"never\"".into(),
        "-c".into(),
        "sandbox_mode=\"read-only\"".into(),
        "-c".into(),
        format!("model_reasoning_effort=\"{}\"", effort),
        "-c".into(),
        "service_tier=\"fast\"".into(),
        "-c".into(),
        "features.fast_mode=true".into(),
    ];
    if let Some(path) = crate::claude::runner::resolve_mcp_sidecar() {
        let path = serde_json::to_string(&path.to_string_lossy()).unwrap_or_else(|_| "\"\"".into());
        let url = serde_json::to_string(&format!("http://localhost:{}", mcp_port))
            .unwrap_or_else(|_| "\"\"".into());
        for value in [
            "mcp_servers.claude-board.command=\"node\"".to_string(),
            format!("mcp_servers.claude-board.args=[{}]", path),
            format!("mcp_servers.claude-board.env={{CLAUDE_BOARD_URL={}}}", url),
            "mcp_servers.claude-board.required=true".to_string(),
        ] {
            args.extend(["-c".into(), value]);
        }
    }
    for dir in additional_dirs {
        args.extend(["--add-dir".into(), dir.clone()]);
    }
    if let Some(session) = thread.session_id.as_deref().filter(|id| !id.is_empty()) {
        args.extend(["resume".into(), session.into(), prompt.into()]);
    } else {
        args.push(prompt.into());
    }
    args
}

fn parse_claude_output(stdout: &[u8], requested_model: &str) -> Result<RunOutput, String> {
    let value: Value = serde_json::from_slice(stdout)
        .map_err(|error| format!("Claude returned invalid JSON: {error}"))?;
    let usage = value.get("usage").cloned().unwrap_or_default();
    let resolved_model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            value
                .get("modelUsage")
                .and_then(Value::as_object)
                .and_then(|models| models.keys().next().cloned())
        })
        .or_else(|| Some(requested_model.to_string()));
    Ok(RunOutput {
        response: value
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        session_id: value
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        resolved_model,
        input_tokens: usage
            .get("input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        output_tokens: usage
            .get("output_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        cache_read_tokens: usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        cost: value
            .get("total_cost_usd")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
    })
}

fn parse_codex_output(stdout: &[u8], requested_model: &str) -> Result<RunOutput, String> {
    let text = String::from_utf8_lossy(stdout);
    let mut output = RunOutput {
        resolved_model: Some(requested_model.to_string()),
        ..RunOutput::default()
    };
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str).unwrap_or("") {
            "thread.started" => {
                output.session_id = event
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            "item.completed" => {
                if let Some(item) = event.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("agent_message") {
                        if let Some(message) = item.get("text").and_then(Value::as_str) {
                            output.response = message.trim().to_string();
                        }
                    }
                }
            }
            "turn.completed" => {
                let usage = event.get("usage").cloned().unwrap_or_default();
                output.input_tokens = usage
                    .get("input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                output.output_tokens = usage
                    .get("output_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                output.cache_read_tokens = usage
                    .get("cached_input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
            }
            _ => {}
        }
    }
    if output.response.is_empty() {
        return Err("Codex completed without an assistant response".into());
    }
    Ok(output)
}

fn kill_pid(pid: u32) {
    #[cfg(unix)]
    {
        crate::child_env::command("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok();
    }
    #[cfg(windows)]
    {
        let mut command = crate::child_env::command("taskkill");
        command.args(["/PID", &pid.to_string(), "/T", "/F"]);
        command.creation_flags(CREATE_NO_WINDOW);
        command.status().ok();
    }
}

#[tauri::command]
pub fn get_orchestrator(project_id: i64) -> Result<orchestrator::OrchestratorThread, String> {
    let db = db::get_db();
    let thread = orchestrator::get_or_create_primary(&db, project_id)?;
    if thread.status == "running" && !ACTIVE_ORCHESTRATORS.lock().contains_key(&thread.id) {
        orchestrator::set_status(
            &db,
            thread.id,
            "idle",
            Some("Interrupted by application restart"),
        );
    }
    orchestrator::get(&db, thread.id).ok_or("Team Lead thread not found".into())
}

#[tauri::command]
pub fn list_orchestrator_threads(
    project_id: i64,
    include_archived: Option<bool>,
) -> Vec<orchestrator::OrchestratorThread> {
    let db = db::get_db();
    let _ = orchestrator::get_or_create_primary(&db, project_id);
    orchestrator::list(&db, project_id, include_archived.unwrap_or(false))
}

#[tauri::command]
pub fn get_orchestrator_messages(thread_id: i64) -> Vec<orchestrator::OrchestratorMessage> {
    orchestrator::messages(&db::get_db(), thread_id)
}

#[tauri::command]
pub fn fork_orchestrator_thread(
    parent_thread_id: i64,
    title: Option<String>,
) -> Result<orchestrator::OrchestratorThread, String> {
    orchestrator::create_fork(&db::get_db(), parent_thread_id, title.as_deref())
}

#[tauri::command]
pub fn archive_orchestrator_thread(thread_id: i64) -> Result<(), String> {
    if ACTIVE_ORCHESTRATORS.lock().contains_key(&thread_id) {
        return Err("Stop the conversation before archiving it".into());
    }
    orchestrator::archive(&db::get_db(), thread_id)
}

#[tauri::command]
pub fn merge_orchestrator_thread(
    thread_id: i64,
    summary: Option<String>,
) -> Result<orchestrator::OrchestratorMessage, String> {
    if ACTIVE_ORCHESTRATORS.lock().contains_key(&thread_id) {
        return Err("Wait for the fork to finish before merging it".into());
    }
    let db = db::get_db();
    let fork = orchestrator::get(&db, thread_id).ok_or("Fork not found")?;
    let parent_id = fork
        .parent_thread_id
        .ok_or("The primary Team Lead conversation cannot be merged")?;
    let latest = orchestrator::latest_by_role(&db, thread_id, "assistant")
        .ok_or("The fork has no completed answer to merge")?;
    let summary = summary
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| latest.content.clone());
    let content = format!(
        "## Merged fork: {}\n\n{}\n\n_The complete fork transcript remains archived as conversation #{}._",
        fork.title, summary, fork.id
    );
    let metadata = serde_json::json!({
        "forkThreadId": fork.id,
        "forkedFromMessageId": fork.forked_from_message_id,
        "title": fork.title,
    })
    .to_string();
    let message = orchestrator::add_message(
        &db,
        parent_id,
        "system",
        &content,
        "fork_merge",
        Some(&metadata),
    )?;
    {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO project_memory_entries(project_id,kind,title,summary,details) VALUES(?1,'orchestrator_fork',?2,?3,?4)",
            rusqlite::params![fork.project_id, fork.title, summary, metadata],
        )
        .map_err(|error| error.to_string())?;
    }
    orchestrator::set_merge_summary(&db, thread_id, &summary);
    Ok(message)
}

#[tauri::command]
pub fn update_orchestrator_settings(
    thread_id: i64,
    provider: String,
    model: String,
    effort: String,
) -> Result<orchestrator::OrchestratorThread, String> {
    let expected_provider = if is_codex_model(&model) {
        "codex"
    } else {
        "claude"
    };
    if provider != expected_provider {
        return Err(format!(
            "Model {model} belongs to the {expected_provider} provider"
        ));
    }
    if ACTIVE_ORCHESTRATORS.lock().contains_key(&thread_id) {
        return Err("Stop the Team Lead before changing its model".into());
    }
    orchestrator::update_settings(
        &db::get_db(),
        thread_id,
        &provider,
        &model,
        &normalize_effort(&provider, &effort),
    )?;
    orchestrator::get(&db::get_db(), thread_id).ok_or("Team Lead thread not found".into())
}

#[tauri::command]
pub fn stop_orchestrator(thread_id: i64) -> Result<(), String> {
    let Some(pid) = ACTIVE_ORCHESTRATORS.lock().remove(&thread_id) else {
        return Ok(());
    };
    kill_pid(pid);
    orchestrator::set_status(&db::get_db(), thread_id, "idle", Some("Stopped by user"));
    Ok(())
}

#[tauri::command]
pub async fn orchestrator_send(
    app: AppHandle,
    thread_id: i64,
    message: String,
    mcp_port: u16,
) -> Result<OrchestratorResponse, String> {
    let message = message.trim().to_string();
    if message.is_empty() {
        return Err("Message is empty".into());
    }
    if ACTIVE_ORCHESTRATORS.lock().contains_key(&thread_id) {
        return Err("This Team Lead conversation is already processing a message".into());
    }
    let db = db::get_db();
    let thread = orchestrator::get(&db, thread_id).ok_or("Team Lead thread not found")?;
    if thread.status == "archived" {
        return Err("Archived conversations cannot receive messages".into());
    }
    orchestrator::add_message(&db, thread_id, "user", &message, "message", None)?;
    orchestrator::set_status(&db, thread_id, "running", None);
    app.emit("orchestrator:updated", orchestrator::get(&db, thread_id))
        .ok();

    let prompt = orchestrator_prompt(&db, &thread, &message)?;
    let (working_dir, additional_dirs) = root_dirs(&db, thread.project_id)?;
    let provider = thread.provider.clone();
    let model = thread.model.clone();
    let thread_for_run = thread.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let (mut command, args) = if provider == "codex" {
            (
                crate::child_env::codex_command(),
                codex_args(&thread_for_run, &prompt, &additional_dirs, mcp_port),
            )
        } else {
            (
                crate::child_env::claude_command(),
                claude_args(&thread_for_run, &prompt, &additional_dirs, mcp_port),
            )
        };
        command
            .args(args)
            .current_dir(&working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        #[cfg(target_os = "windows")]
        command.creation_flags(CREATE_NO_WINDOW);
        let child = command
            .spawn()
            .map_err(|error| format!("Failed to start {provider}: {error}"))?;
        ACTIVE_ORCHESTRATORS.lock().insert(thread_id, child.id());
        let output = child
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        ACTIVE_ORCHESTRATORS.lock().remove(&thread_id);
        if !output.status.success() {
            return Err(format!(
                "{} CLI error: {}",
                if provider == "codex" {
                    "Codex"
                } else {
                    "Claude"
                },
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        if provider == "codex" {
            parse_codex_output(&output.stdout, &model)
        } else {
            parse_claude_output(&output.stdout, &model)
        }
    })
    .await
    .map_err(|error| format!("Team Lead join error: {error}"))?;

    match result {
        Ok(run) => {
            let assistant = orchestrator::add_message(
                &db,
                thread_id,
                "assistant",
                &run.response,
                "message",
                None,
            )?;
            orchestrator::record_run(
                &db,
                thread_id,
                run.session_id.as_deref(),
                run.resolved_model.as_deref(),
                run.input_tokens,
                run.output_tokens,
                run.cache_read_tokens,
                run.cost,
            );
            let updated = orchestrator::get(&db, thread_id).ok_or("Team Lead thread not found")?;
            app.emit("orchestrator:updated", &updated).ok();
            Ok(OrchestratorResponse {
                thread: updated,
                message: assistant,
            })
        }
        Err(error) => {
            ACTIVE_ORCHESTRATORS.lock().remove(&thread_id);
            orchestrator::set_status(&db, thread_id, "idle", Some(&error));
            let _ = orchestrator::add_message(&db, thread_id, "system", &error, "error", None);
            app.emit("orchestrator:updated", orchestrator::get(&db, thread_id))
                .ok();
            Err(error)
        }
    }
}

/// Compatibility command for older clients. New clients use the persistent
/// Team Lead thread directly.
#[tauri::command]
pub async fn chat_send(
    app: AppHandle,
    project_id: i64,
    message: String,
    model: Option<String>,
) -> Result<String, String> {
    let db = db::get_db();
    let thread = orchestrator::get_or_create_primary(&db, project_id)?;
    if let Some(model) = model.filter(|model| !model.trim().is_empty()) {
        let provider = if is_codex_model(&model) {
            "codex"
        } else {
            "claude"
        };
        orchestrator::update_settings(&db, thread.id, provider, &model, &thread.effort)?;
    }
    orchestrator_send(app, thread.id, message, 4000)
        .await
        .map(|response| response.message.content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rusqlite::Connection;
    use std::sync::Arc;

    fn test_db() -> db::DbPool {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        db::schema::create_tables(&conn);
        db::schema::run_migrations(&conn);
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn persistent_team_lead_keeps_messages_and_codex_is_always_fast() {
        let db = test_db();
        let project_id = projects::create(&db, "P", "p", "/tmp/p", None, None, None, None);
        let thread = orchestrator::get_or_create_primary(&db, project_id).unwrap();
        orchestrator::add_message(&db, thread.id, "user", "hello", "message", None).unwrap();
        orchestrator::update_settings(&db, thread.id, "codex", "gpt-5.6-sol", "xhigh").unwrap();
        let updated = orchestrator::get(&db, thread.id).unwrap();
        assert_eq!(updated.speed, "fast");
        assert_eq!(orchestrator::messages(&db, thread.id).len(), 1);
        assert_eq!(
            orchestrator::get_or_create_primary(&db, project_id)
                .unwrap()
                .id,
            thread.id
        );
    }

    #[test]
    fn parsers_capture_native_sessions_and_usage() {
        let claude = parse_claude_output(
            br#"{"result":"hello","session_id":"c-1","usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":3},"total_cost_usd":0.1,"modelUsage":{"claude-sonnet-5":{}}}"#,
            "sonnet",
        )
        .unwrap();
        assert_eq!(claude.response, "hello");
        assert_eq!(claude.session_id.as_deref(), Some("c-1"));
        assert_eq!(claude.resolved_model.as_deref(), Some("claude-sonnet-5"));

        let codex = parse_codex_output(
            b"{\"type\":\"thread.started\",\"thread_id\":\"x-1\"}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"done\"}}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":9,\"output_tokens\":4,\"cached_input_tokens\":2}}\n",
            "gpt-5.6-sol",
        )
        .unwrap();
        assert_eq!(codex.response, "done");
        assert_eq!(codex.session_id.as_deref(), Some("x-1"));
        assert_eq!(codex.input_tokens, 9);
    }

    #[test]
    fn a_fork_snapshots_parent_history_and_merges_only_its_outcome() {
        let db = test_db();
        let project_id = projects::create(&db, "P", "forks", "/tmp/p", None, None, None, None);
        let parent = orchestrator::get_or_create_primary(&db, project_id).unwrap();
        let first =
            orchestrator::add_message(&db, parent.id, "user", "question", "message", None).unwrap();
        let fork = orchestrator::create_fork(&db, parent.id, Some("Parallel answer")).unwrap();
        assert_eq!(fork.forked_from_message_id, Some(first.id));
        assert_eq!(
            orchestrator::messages_through(&db, parent.id, fork.forked_from_message_id).len(),
            1
        );
        orchestrator::add_message(&db, fork.id, "assistant", "result", "message", None).unwrap();
        let latest = orchestrator::latest_by_role(&db, fork.id, "assistant").unwrap();
        assert_eq!(latest.content, "result");
        orchestrator::set_merge_summary(&db, fork.id, "result");
        assert_eq!(orchestrator::get(&db, fork.id).unwrap().status, "archived");
    }
}
