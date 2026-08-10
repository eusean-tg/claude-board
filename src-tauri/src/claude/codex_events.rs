//! Adapter from `codex exec --json` JSONL events to Claude Board's existing
//! task log, usage, and session fields.

use super::events::EventContext;
use crate::db::{tasks, DbPool};
use serde_json::Value;
use tauri::{AppHandle, Emitter};

fn add_log(
    task_id: i64,
    message: &str,
    log_type: &str,
    db: &DbPool,
    app: &AppHandle,
    meta: Option<Value>,
) {
    let meta_json = meta.as_ref().map(Value::to_string);
    tasks::add_log(db, task_id, message, log_type, meta_json.as_deref());
    app.emit(
        "task:log",
        &serde_json::json!({
            "taskId": task_id,
            "message": message,
            "logType": log_type,
            "created_at": chrono::Local::now().to_rfc3339(),
            "meta": meta,
        }),
    )
    .ok();
}

fn store_event(task_id: i64, event_type: &str, data: &Value, db: &DbPool) {
    let conn = db.lock();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO task_events (task_id, event_type, event_data, timestamp_ms) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![task_id, event_type, data.to_string(), now],
    )
    .ok();
}

/// Text emitted by a completed Codex agent-message item. Auto-test uses the
/// same helper to collect its structured final report.
pub fn agent_message_text(event: &Value) -> Option<&str> {
    if event.get("type").and_then(Value::as_str) != Some("item.completed") {
        return None;
    }
    let item = event.get("item")?;
    (item.get("type").and_then(Value::as_str) == Some("agent_message"))
        .then(|| item.get("text").and_then(Value::as_str))
        .flatten()
}

fn handle_item(task_id: i64, item: &Value, db: &DbPool, app: &AppHandle) {
    match item.get("type").and_then(Value::as_str).unwrap_or("") {
        "agent_message" => {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    add_log(task_id, text, "claude", db, app, None);
                }
            }
        }
        "reasoning" => {
            let text = item
                .get("text")
                .or_else(|| item.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !text.trim().is_empty() {
                add_log(
                    task_id,
                    text,
                    "claude",
                    db,
                    app,
                    Some(serde_json::json!({"isThinking": true, "provider": "codex"})),
                );
            }
        }
        "command_execution" => {
            let command = item
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("command");
            let output = item
                .get("aggregated_output")
                .or_else(|| item.get("output"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let exit_code = item.get("exit_code").and_then(Value::as_i64);
            let failed = exit_code.is_some_and(|code| code != 0)
                || item.get("status").and_then(Value::as_str) == Some("failed");
            let display = format!("{} Command → {}", if failed { "✗" } else { "✓" }, command);
            let meta = serde_json::json!({
                "toolName": "Command",
                "toolId": item.get("id"),
                "command": command,
                "output": output,
                "exitCode": exit_code,
                "isError": failed,
                "isResult": true,
                "provider": "codex",
            });
            add_log(
                task_id,
                &display,
                if failed { "error" } else { "tool_result" },
                db,
                app,
                Some(meta.clone()),
            );
            store_event(task_id, "tool_result", &meta, db);
        }
        "file_change" | "mcp_tool_call" | "web_search" => {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("tool");
            let name = item
                .get("server")
                .or_else(|| item.get("tool"))
                .or_else(|| item.get("query"))
                .and_then(Value::as_str)
                .unwrap_or(kind);
            let meta = serde_json::json!({"toolName": name, "provider": "codex", "item": item});
            add_log(
                task_id,
                &format!("Tool: {}", name),
                "tool",
                db,
                app,
                Some(meta.clone()),
            );
            store_event(task_id, "tool_call", &meta, db);
        }
        _ => {}
    }
}

fn handle_usage(
    task_id: i64,
    event: &Value,
    model: &str,
    db: &DbPool,
    app: &AppHandle,
    ctx: &EventContext,
) {
    let usage = event.get("usage").cloned().unwrap_or_default();
    let session_input = usage
        .get("input_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let session_output = usage
        .get("output_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let session_cache = usage
        .get("cached_input_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    let trackers = ctx.task_usage.lock();
    let Some(tracker) = trackers.get(&task_id) else {
        return;
    };
    let total_input = tracker.baseline.input + session_input;
    let total_output = tracker.baseline.output + session_output;
    let total_cache = tracker.baseline.cache_read + session_cache;
    let cache_creation = tracker.baseline.cache_creation;
    let cost = tracker.baseline.cost;
    drop(trackers);

    tasks::set_usage_live(
        db,
        task_id,
        total_input,
        total_output,
        total_cache,
        cache_creation,
        cost,
        model,
    );
    add_log(
        task_id,
        &format!(
            "Usage: {} tokens ({} in / {} out) | Model: {}",
            session_input + session_output,
            session_input,
            session_output,
            model
        ),
        "system",
        db,
        app,
        None,
    );
    app.emit(
        "task:usage",
        &serde_json::json!({
            "taskId": task_id,
            "input_tokens": total_input,
            "output_tokens": total_output,
            "cache_read_tokens": total_cache,
            "cache_creation_tokens": cache_creation,
            "total_tokens": total_input + total_output,
            "total_cost": cost,
        }),
    )
    .ok();
}

pub fn handle_event(
    task_id: i64,
    event: &Value,
    model: &str,
    db: &DbPool,
    app: &AppHandle,
    ctx: &EventContext,
) {
    match event.get("type").and_then(Value::as_str).unwrap_or("") {
        "thread.started" => {
            if let Some(id) = event.get("thread_id").and_then(Value::as_str) {
                tasks::update_claude_session(db, task_id, id);
            }
        }
        "item.completed" => {
            if let Some(item) = event.get("item") {
                handle_item(task_id, item, db, app);
            }
        }
        "turn.completed" => handle_usage(task_id, event, model, db, app, ctx),
        "turn.failed" | "error" => {
            let message = event
                .pointer("/error/message")
                .or_else(|| event.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Codex reported an error");
            add_log(task_id, message, "error", db, app, Some(event.clone()));
        }
        _ => {}
    }
}
