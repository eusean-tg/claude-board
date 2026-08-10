use crate::db::{self, activity, projects as pq, stats as sq};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

fn codex_account_snapshot_uncached() -> Value {
    let version = crate::child_env::codex_command()
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());

    let mut child = match crate::child_env::codex_command()
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return serde_json::json!({
                "available": false,
                "version": version,
                "error": format!("Codex CLI is unavailable: {}", error),
            });
        }
    };

    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            return serde_json::json!({"available": false, "version": version, "error": "Codex app server did not expose stdout"});
        }
    };
    let mut stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let _ = child.kill();
            return serde_json::json!({"available": false, "version": version, "error": "Codex app server did not expose stdin"});
        }
    };

    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                let _ = sender.send(value);
            }
        }
    });

    let init = serde_json::json!({
        "method": "initialize",
        "id": 0,
        "params": {"clientInfo": {"name": "claude-board", "title": "Claude Board", "version": env!("CARGO_PKG_VERSION")}}
    });
    if writeln!(stdin, "{}", init)
        .and_then(|_| stdin.flush())
        .is_err()
    {
        let _ = child.kill();
        return serde_json::json!({"available": false, "version": version, "error": "Could not initialize the Codex app server"});
    }

    let init_deadline = Instant::now() + Duration::from_secs(3);
    let mut initialized = false;
    while Instant::now() < init_deadline {
        match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(message) if message.get("id").and_then(Value::as_i64) == Some(0) => {
                initialized = message.get("result").is_some();
                break;
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    if !initialized {
        let _ = child.kill();
        return serde_json::json!({"available": false, "version": version, "error": "Codex app server initialization timed out"});
    }

    for message in [
        serde_json::json!({"method": "initialized", "params": {}}),
        serde_json::json!({"method": "account/read", "id": 1, "params": {"refreshToken": false}}),
        serde_json::json!({"method": "account/rateLimits/read", "id": 2}),
        serde_json::json!({"method": "account/usage/read", "id": 3}),
    ] {
        let _ = writeln!(stdin, "{}", message);
    }
    let _ = stdin.flush();

    let deadline = Instant::now() + Duration::from_secs(6);
    let mut account = None;
    let mut rate_limits = None;
    let mut usage = None;
    let mut errors = Vec::new();
    while Instant::now() < deadline
        && (account.is_none() || rate_limits.is_none() || usage.is_none())
    {
        match receiver.recv_timeout(Duration::from_millis(300)) {
            Ok(message) => {
                let id = message.get("id").and_then(Value::as_i64);
                if let Some(error) = message.get("error") {
                    if matches!(id, Some(1 | 2 | 3)) {
                        errors.push(error.clone());
                    }
                    continue;
                }
                let result = message.get("result").cloned();
                match id {
                    Some(1) => account = result,
                    Some(2) => rate_limits = result,
                    Some(3) => usage = result,
                    _ => {}
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    serde_json::json!({
        "available": true,
        "version": version,
        "account": account,
        "rateLimits": rate_limits,
        "usage": usage,
        "errors": errors,
        "fastMode": true,
    })
}

pub fn codex_account_snapshot() -> Value {
    static CACHE: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((created_at, value)) = guard.as_ref() {
            if created_at.elapsed() < Duration::from_secs(60) {
                return value.clone();
            }
        }
    }
    let value = codex_account_snapshot_uncached();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), value.clone()));
    }
    value
}

pub fn ai_usage_snapshot() -> Value {
    let db = db::get_db();
    serde_json::json!({
        "usage": sq::get_global_usage(&db),
        "models": sq::get_global_model_breakdown(&db),
        "timeline": sq::get_usage_timeline(&db),
        "limits": sq::get_claude_limits(&db),
        "providers": {
            "claude": {
                "usage": sq::get_provider_usage(&db, "claude"),
                "models": sq::get_provider_model_breakdown(&db, "claude"),
                "timeline": sq::get_provider_usage_timeline(&db, "claude"),
                "limits": sq::get_claude_limits(&db),
            },
            "codex": {
                "usage": sq::get_provider_usage(&db, "codex"),
                "models": sq::get_provider_model_breakdown(&db, "codex"),
                "timeline": sq::get_provider_usage_timeline(&db, "codex"),
                "account": codex_account_snapshot(),
            }
        }
    })
}

#[tauri::command]
pub fn get_project_stats(project_id: i64) -> Result<sq::ProjectStats, String> {
    let db = db::get_db();
    if pq::get_by_id(&db, project_id).is_none() {
        return Err("Project not found".into());
    }
    Ok(sq::get_project_stats(&db, project_id))
}

#[tauri::command]
pub fn get_claude_usage() -> serde_json::Value {
    ai_usage_snapshot()
}

#[tauri::command]
pub fn get_activity(
    project_id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Vec<activity::ActivityEntry> {
    activity::get_by_project(
        &db::get_db(),
        project_id,
        limit.unwrap_or(50),
        offset.unwrap_or(0),
    )
}

#[tauri::command]
pub fn get_claude_md(project_id: i64) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let project = pq::get_by_id(&db, project_id).ok_or("Project not found")?;
    let path = std::path::Path::new(&project.working_dir).join("CLAUDE.md");
    if path.exists() {
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        Ok(serde_json::json!({"exists": true, "content": content}))
    } else {
        Ok(serde_json::json!({"exists": false, "content": ""}))
    }
}

#[tauri::command]
pub fn save_claude_md(project_id: i64, content: String) -> Result<(), String> {
    let db = db::get_db();
    let project = pq::get_by_id(&db, project_id).ok_or("Project not found")?;
    let path = std::path::Path::new(&project.working_dir).join("CLAUDE.md");
    std::fs::write(&path, &content).map_err(|e| e.to_string())
}
