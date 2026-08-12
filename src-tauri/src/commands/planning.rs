use crate::db::{self, activity, projects as pq, tasks as tq};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use tauri::{AppHandle, Emitter};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

static ACTIVE_PLANS: Lazy<Mutex<HashMap<i64, u32>>> = Lazy::new(|| Mutex::new(HashMap::new()));

#[tauri::command]
pub fn start_planning(
    app: AppHandle,
    project_id: i64,
    topic: String,
    model: Option<String>,
    effort: Option<String>,
    granularity: Option<String>,
    context: Option<String>,
) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let project = pq::get_by_id(&db, project_id).ok_or("Project not found")?;
    if topic.trim().is_empty() {
        return Err("Topic is required".into());
    }
    if ACTIVE_PLANS.lock().contains_key(&project_id) {
        return Err("Planning already in progress".into());
    }

    let model = model.unwrap_or_else(|| "sonnet".into());
    let effort = effort.unwrap_or_else(|| "medium".into());
    let granularity = granularity.unwrap_or_else(|| "balanced".into());
    let plan_id = format!(
        "plan-{}-{}",
        project_id,
        chrono::Utc::now().timestamp_millis()
    );

    let prompt = build_planning_prompt(
        &topic,
        context.as_deref().unwrap_or(""),
        &project,
        &granularity,
        &db::workspaces::context_envelope(&db, project_id, None),
    );
    let mut args = vec![
        "-p".to_string(),
        prompt,
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--dangerously-skip-permissions".to_string(),
        "--model".to_string(),
        model.clone(),
    ];
    if effort != "medium" {
        args.extend(["--effort".to_string(), effort.clone()]);
    }

    let plan_id_clone = plan_id.clone();
    let working_dir = project.working_dir.clone();
    let _topic_clone = topic.clone();

    app.emit("plan:started", &serde_json::json!({
        "projectId": project_id, "planId": &plan_id, "topic": &topic, "model": &model, "effort": &effort
    })).ok();
    activity::add(
        &db,
        project_id,
        None,
        "plan_started",
        &format!("Planning started: {}", topic.trim()),
        None,
    );

    std::thread::spawn(move || {
        log::info!("Planning: spawning claude in {}", working_dir);
        let mut cmd = crate::child_env::claude_command();
        cmd.args(&args)
            .current_dir(&working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                app.emit(
                    "plan:completed",
                    &serde_json::json!({
                        "projectId": project_id, "planId": &plan_id_clone,
                        "proposals": [], "error": e.to_string()
                    }),
                )
                .ok();
                return;
            }
        };

        ACTIVE_PLANS.lock().insert(project_id, child.id());
        log::info!("Planning: claude spawned, pid={}", child.id());

        // Drain stderr in background to prevent buffer deadlock
        let stderr = match child.stderr.take() {
            Some(s) => s,
            None => {
                log::error!("Planning: no stderr pipe");
                return;
            }
        };
        let app_err = app.clone();
        let pid_clone = plan_id_clone.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                log::warn!("Planning stderr: {}", line);
                app_err
                    .emit(
                        "plan:log",
                        &serde_json::json!({
                            "projectId": project_id, "planId": &pid_clone,
                            "type": "error", "message": line
                        }),
                    )
                    .ok();
            }
        });

        let stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                ACTIVE_PLANS.lock().remove(&project_id);
                log::error!("Planning: no stdout pipe");
                return;
            }
        };
        let reader = BufReader::new(stdout);
        let mut full_text = String::new();
        let mut tool_calls = 0;
        let mut turns = 0;
        let mut current_phase = "starting";
        let start_time = std::time::Instant::now();

        for line in reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) {
                if event.get("type").and_then(|v| v.as_str()) == Some("assistant") {
                    turns += 1;
                    if let Some(blocks) =
                        event.pointer("/message/content").and_then(|c| c.as_array())
                    {
                        for block in blocks {
                            if block.get("type").and_then(|v| v.as_str()) == Some("text") {
                                if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                                    full_text.push_str(text);
                                    // Phase transition: exploring -> writing
                                    if current_phase == "exploring" && tool_calls > 2 {
                                        current_phase = "writing";
                                        app.emit(
                                            "plan:phase",
                                            &serde_json::json!({
                                                "projectId": project_id, "phase": "writing"
                                            }),
                                        )
                                        .ok();
                                    }
                                    app.emit(
                                        "plan:progress",
                                        &serde_json::json!({
                                            "projectId": project_id, "planId": &plan_id_clone,
                                            "type": "text", "content": text
                                        }),
                                    )
                                    .ok();
                                }
                            } else if block.get("type").and_then(|v| v.as_str()) == Some("thinking")
                            {
                                if let Some(text) = block.get("thinking").and_then(|v| v.as_str()) {
                                    // Stream thinking content so UI doesn't feel frozen
                                    app.emit(
                                        "plan:progress",
                                        &serde_json::json!({
                                            "projectId": project_id, "planId": &plan_id_clone,
                                            "type": "thinking", "content": text
                                        }),
                                    )
                                    .ok();
                                }
                            } else if block.get("type").and_then(|v| v.as_str()) == Some("tool_use")
                            {
                                tool_calls += 1;
                                // Phase transition: starting -> exploring
                                if current_phase == "starting" {
                                    current_phase = "exploring";
                                    app.emit(
                                        "plan:phase",
                                        &serde_json::json!({
                                            "projectId": project_id, "phase": "exploring"
                                        }),
                                    )
                                    .ok();
                                }
                                let tool = block
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("unknown");
                                let input = block
                                    .get("input")
                                    .cloned()
                                    .unwrap_or(serde_json::Value::Object(Default::default()));
                                let detail = input
                                    .get("file_path")
                                    .or(input.get("command"))
                                    .or(input.get("pattern"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let msg = if detail.is_empty() {
                                    tool.to_string()
                                } else {
                                    let end = detail
                                        .char_indices()
                                        .nth(80)
                                        .map(|(i, _)| i)
                                        .unwrap_or(detail.len());
                                    format!("{} → {}", tool, &detail[..end])
                                };
                                app.emit(
                                    "plan:log",
                                    &serde_json::json!({
                                        "projectId": project_id, "planId": &plan_id_clone,
                                        "type": "tool", "message": msg
                                    }),
                                )
                                .ok();
                            }
                        }
                    }
                }
                // Emit result stats (tokens, turns, cost)
                if event.get("type").and_then(|v| v.as_str()) == Some("result") {
                    let usage = event
                        .get("usage")
                        .cloned()
                        .unwrap_or(serde_json::Value::Object(Default::default()));
                    let in_tok = usage
                        .get("input_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let out_tok = usage
                        .get("output_tokens")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    app.emit(
                        "plan:stats",
                        &serde_json::json!({
                            "projectId": project_id,
                            "tokens": { "input": in_tok, "output": out_tok },
                            "toolCalls": tool_calls,
                            "turns": turns,
                        }),
                    )
                    .ok();
                }

                // Emit system messages (rate limits, errors)
                if event.get("type").and_then(|v| v.as_str()) == Some("system") {
                    let msg = event.get("message").and_then(|v| v.as_str()).unwrap_or("");
                    if !msg.is_empty() {
                        app.emit(
                            "plan:log",
                            &serde_json::json!({
                                "projectId": project_id, "planId": &plan_id_clone,
                                "type": "system", "message": msg
                            }),
                        )
                        .ok();
                    }
                }

                // Emit rate limit events
                if event.get("type").and_then(|v| v.as_str()) == Some("rate_limit_event") {
                    let info = event
                        .get("rate_limit_info")
                        .cloned()
                        .unwrap_or(serde_json::Value::Object(Default::default()));
                    let rlt = info
                        .get("rateLimitType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let status = info.get("status").and_then(|v| v.as_str()).unwrap_or("");
                    if status != "allowed" {
                        app.emit("plan:log", &serde_json::json!({
                            "projectId": project_id, "planId": &plan_id_clone,
                            "type": "error", "message": format!("Rate limited ({}): {}", rlt, status)
                        })).ok();
                    }
                }

                // Emit tool results
                if event.get("type").and_then(|v| v.as_str()) == Some("user") {
                    if let Some(blocks) =
                        event.pointer("/message/content").and_then(|c| c.as_array())
                    {
                        for block in blocks {
                            if block.get("type").and_then(|v| v.as_str()) == Some("tool_result") {
                                let is_error = block
                                    .get("is_error")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                let preview = block
                                    .get("content")
                                    .and_then(|v| v.as_str())
                                    .map(|s| {
                                        s.lines()
                                            .take(5)
                                            .collect::<Vec<_>>()
                                            .join("\n")
                                            .chars()
                                            .take(300)
                                            .collect::<String>()
                                    })
                                    .unwrap_or_default();
                                let icon = if is_error { "✗" } else { "✓" };
                                app.emit(
                                    "plan:log",
                                    &serde_json::json!({
                                        "projectId": project_id, "planId": &plan_id_clone,
                                        "type": if is_error { "error" } else { "result" },
                                        "message": format!("{} {}", icon, preview)
                                    }),
                                )
                                .ok();
                            }
                        }
                    }
                }
            }
        }

        let status = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        ACTIVE_PLANS.lock().remove(&project_id);

        // Phase transition: -> done
        app.emit(
            "plan:phase",
            &serde_json::json!({
                "projectId": project_id, "phase": "done"
            }),
        )
        .ok();
        let elapsed = start_time.elapsed().as_millis() as i64;

        log::info!(
            "Planning: claude exited with code {}, full_text length: {}, tool_calls: {}, turns: {}",
            status,
            full_text.len(),
            tool_calls,
            turns
        );

        // Parse tasks as PROPOSALS — don't create in DB yet
        let plan = parse_tasks_from_output(&full_text);
        log::info!(
            "Planning: parsed {} tasks, {} dependencies",
            plan.tasks.len(),
            plan.dependencies.len()
        );
        if plan.tasks.is_empty() && !full_text.is_empty() {
            // Log last 500 chars to help debug parsing failures
            let tail: String = full_text
                .chars()
                .rev()
                .take(500)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            log::warn!("Planning: no tasks parsed. Tail of output:\n{}", tail);
        }

        app.emit("plan:completed", &serde_json::json!({
            "projectId": project_id, "planId": &plan_id_clone,
            "proposals": plan.tasks,
            "dependencies": plan.dependencies,
            "analysis": full_text,
            "stats": {"elapsed": elapsed, "toolCalls": tool_calls, "turns": turns, "exitCode": status}
        })).ok();
    });

    Ok(serde_json::json!({"planId": plan_id, "status": "started"}))
}

/// User approved the proposed tasks — create them in DB with optional dependency edges.
/// Auto-generates a plan tag from the topic for filtering.
#[tauri::command]
pub fn approve_plan(
    app: AppHandle,
    project_id: i64,
    tasks: Vec<serde_json::Value>,
    model: Option<String>,
    dependencies: Option<Vec<Vec<i64>>>,
    topic: Option<String>,
) -> Result<Vec<tq::Task>, String> {
    let db = db::get_db();
    if pq::get_by_id(&db, project_id).is_none() {
        return Err("Project not found".into());
    }
    let model = model.unwrap_or_else(|| "sonnet".into());

    // Generate plan tag from topic
    let plan_tag = topic
        .as_deref()
        .map(|t| {
            let lower = t.to_lowercase();
            let words: Vec<&str> = lower
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.len() > 2)
                .take(3)
                .collect();
            let slug = if words.is_empty() {
                "plan".to_string()
            } else {
                words.join("-")
            };
            let slug: String = slug.chars().take(15).collect();
            format!("plan:{}", slug.trim_end_matches('-'))
        })
        .unwrap_or_else(|| "plan:unnamed".into());

    let mut created = Vec::new();
    let workspace_roots = db::workspaces::list_roots(&db, project_id);
    let default_root_id = workspace_roots
        .iter()
        .find(|root| root.is_primary)
        .or_else(|| workspace_roots.first())
        .map(|root| root.id);
    let resolve_root = |value: Option<&serde_json::Value>| -> Option<i64> {
        let value = value?;
        if let Some(id) = value.as_i64() {
            return workspace_roots
                .iter()
                .any(|root| root.id == id)
                .then_some(id);
        }
        let requested = value.as_str()?.trim();
        workspace_roots
            .iter()
            .find(|root| {
                root.label.eq_ignore_ascii_case(requested)
                    || root.path == requested
                    || std::path::Path::new(&root.path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(|name| name.eq_ignore_ascii_case(requested))
                        .unwrap_or(false)
            })
            .map(|root| root.id)
    };
    for t in &tasks {
        // Merge plan tag with any proposal-level tags
        let mut task_tags = vec![plan_tag.clone()];
        if let Some(extra) = t.get("tags").and_then(|v| v.as_array()) {
            for tag in extra {
                if let Some(s) = tag.as_str() {
                    if !task_tags.contains(&s.to_string()) {
                        task_tags.push(s.to_string());
                    }
                }
            }
        }
        let tags_json = serde_json::to_string(&task_tags).unwrap_or_else(|_| "[]".into());

        let id = tq::create(
            &db,
            project_id,
            t.get("title").and_then(|v| v.as_str()).unwrap_or(""),
            t.get("description").and_then(|v| v.as_str()).unwrap_or(""),
            t.get("priority").and_then(|v| v.as_i64()).unwrap_or(0),
            t.get("task_type")
                .and_then(|v| v.as_str())
                .unwrap_or("feature"),
            t.get("acceptance_criteria")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            &model,
            "medium",
            None,
            Some(&tags_json),
        );
        let mut target_root_ids: Vec<i64> = t
            .get("repositories")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| resolve_root(Some(value)))
                    .collect()
            })
            .unwrap_or_default();
        if target_root_ids.is_empty() {
            if let Some(root_id) = resolve_root(t.get("repository")).or(default_root_id) {
                target_root_ids.push(root_id);
            }
        }
        let reference_root_ids: Vec<i64> = t
            .get("reference_repositories")
            .and_then(|value| value.as_array())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| resolve_root(Some(value)))
                    .filter(|id| !target_root_ids.contains(id))
                    .collect()
            })
            .unwrap_or_default();
        db::workspaces::set_task_workspace(&db, id, &target_root_ids, &reference_root_ids)?;
        if let Some(task) = tq::get_by_id(&db, id) {
            app.emit("task:created", &task).ok();
            created.push(task);
        }
    }

    // Create dependency edges: each entry is [parentIndex, childIndex] referencing the tasks array
    if let Some(deps) = dependencies {
        for edge in &deps {
            if edge.len() == 2 {
                let parent_idx = edge[0] as usize;
                let child_idx = edge[1] as usize;
                if parent_idx < created.len() && child_idx < created.len() {
                    let parent_id = created[parent_idx].id;
                    let child_id = created[child_idx].id;
                    db::dependencies::add_dependency(&db, child_id, parent_id, None).ok();
                }
            }
        }
    }

    activity::add(
        &db,
        project_id,
        None,
        "plan_completed",
        &format!("Plan approved: {} tasks created", created.len()),
        None,
    );
    Ok(created)
}

#[tauri::command]
pub fn cancel_planning(app: AppHandle, project_id: i64) -> Result<(), String> {
    let pid = ACTIVE_PLANS
        .lock()
        .remove(&project_id)
        .ok_or("No active planning session")?;
    #[cfg(target_os = "windows")]
    {
        if let Err(e) = std::process::Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            log::warn!("Failed to kill planning process {}: {}", pid, e);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let rc = unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        if rc != 0 {
            log::warn!("Failed to signal planning process {}", pid);
        }
    }
    app.emit(
        "plan:cancelled",
        &serde_json::json!({"projectId": project_id}),
    )
    .ok();
    Ok(())
}

#[tauri::command]
pub fn get_planning_status(project_id: i64) -> serde_json::Value {
    let active = ACTIVE_PLANS.lock().contains_key(&project_id);
    serde_json::json!({"active": active})
}

fn build_planning_prompt(
    topic: &str,
    context: &str,
    project: &pq::Project,
    granularity: &str,
    workspace_context: &str,
) -> String {
    let (count, style) = match granularity {
        "high-level" => ("3-5", "Create FEW large tasks (3-5 maximum). Each task should be a major milestone. Include sub-steps as bullet points."),
        "detailed" => ("10-20", "Create detailed, atomic tasks (10-20). Each should be small and focused on a single concern."),
        _ => ("5-10", "Create a moderate number of tasks (5-10). Group related changes into single tasks."),
    };

    format!(
        r#"You are a senior software architect performing a codebase analysis and task planning exercise. Your goal is to produce a precise, actionable task breakdown that another AI agent (Claude) can execute autonomously, one task at a time.

## Project
- **Name:** {}
- **Working Directory:** {}

{}

## Planning Request
{}

{}

## Granularity: {}
{}

## Step-by-Step Process

### Step 1 — Explore
Examine the codebase structure, key files, and existing patterns. Focus on:
- Entry points and module organization
- Existing conventions (naming, error handling, testing patterns)
- Files and modules that will need to change

### Step 2 — Analyze
Identify what needs to change and what risks exist:
- Which components are affected
- What new code or files are needed
- Potential breaking changes or edge cases

### Step 3 — Plan
Write a brief summary of your findings, then produce the task breakdown as a JSON code block.

## Task Prioritization Guidelines
- **Priority 0 (highest):** Foundation work — schemas, core types, shared utilities that other tasks depend on
- **Priority 1:** Primary feature implementation — the main functional changes
- **Priority 2:** Integration and wiring — connecting components, updating routes/commands
- **Priority 3 (lowest):** Polish — tests, documentation, error handling improvements

## Parallel Execution
Tasks without dependency relationships will be executed in parallel by separate Claude agents. Maximize parallelism by only adding a dependency when one task truly cannot start until another finishes. Independent modules, separate files, and unrelated concerns should be separate parallel tasks.

## CRITICAL: Output Format
You MUST end your response with exactly one JSON code block in this format:

```json
{{
  "tasks": [
    {{
      "title": "Short, imperative task title (e.g. Add user auth middleware)",
      "description": "Detailed implementation instructions. Include specific file paths, function signatures, and expected behavior. This must be detailed enough for Claude to implement without further clarification.",
      "task_type": "feature|bugfix|refactor|docs|test|chore",
      "priority": 0,
      "acceptance_criteria": "Concrete, verifiable definition of done (e.g. 'The /api/users endpoint returns 401 for unauthenticated requests')",
      "repositories": ["Exact workspace root labels for every repository this job must modify; first is the coordinating start directory"],
      "reference_repositories": ["Exact labels of other workspace roots this task may inspect read-only"],
      "checkpoint_type": "auto|human-verify|decision|human-action"
    }}
  ],
  "dependencies": [[0, 1], [0, 2], [1, 3]]
}}
```

### Field Reference
- **title**: Short imperative description (under 80 chars)
- **description**: Full implementation guide — file paths, logic, edge cases
- **task_type**: One of `feature`, `bugfix`, `refactor`, `docs`, `test`, `chore`
- **priority**: 0 (highest) to 3 (lowest), following the guidelines above
- **acceptance_criteria**: Testable condition that proves the task is complete
- **repositories**: Required writable repository set. Use exact labels from Workspace Context. One user-facing task may own coordinated changes across any number of repositories.
- **reference_repositories**: Optional exact workspace root labels that this task needs to inspect but must not modify.
- **checkpoint_type**: One of `auto` (default, fully automated), `human-verify` (AI implements, human verifies), `decision` (human chooses between options), `human-action` (human must perform non-automatable action)
- **dependencies**: Array of `[parentIndex, childIndex]` pairs. `[0, 1]` means task 1 depends on task 0. Tasks with no dependency edges run in parallel.

### Rules
- Create {} tasks
- Every description must be self-contained — assume the implementing agent has no context beyond the task itself and access to the codebase
- Split work by independent job/outcome, not by repository. A cohesive feature such as “add reactions to DMs” should remain one task and list frontend, backend, and network repositories together. Create separate tasks only for genuinely independent jobs or sequencing boundaries.
- Maximize parallel execution: only add dependency edges where strictly required
- Each task must be independently executable once its dependencies are complete"#,
        project.name,
        project.working_dir,
        workspace_context,
        topic.trim(),
        if context.is_empty() {
            String::new()
        } else {
            format!("## Additional Context\n{}", context)
        },
        granularity.to_uppercase(),
        style,
        count
    )
}

/// Parsed planning output: tasks + optional dependency edges.
struct ParsedPlan {
    tasks: Vec<serde_json::Value>,
    dependencies: Vec<Vec<i64>>,
}

fn parse_tasks_from_output(text: &str) -> ParsedPlan {
    // Strategy 1: Find JSON in markdown code blocks (try all blocks, prefer ones with "tasks")
    let re = regex_lite::Regex::new(r"```(?:json)?\s*\n?([\s\S]*?)```").unwrap();
    let mut blocks: Vec<String> = vec![];
    for cap in re.captures_iter(text) {
        blocks.push(cap[1].trim().to_string());
    }

    // Try blocks in reverse (last block is most likely the final output)
    for block in blocks.iter().rev() {
        if let Some(plan) = try_parse_plan(block) {
            return plan;
        }
    }

    // Strategy 2: Find raw JSON object with "tasks" key using brace matching (no code fences)
    if let Some(plan) = find_json_in_text(text) {
        return plan;
    }

    // Strategy 3: Try to parse any JSON array in the text
    for block in blocks.iter().rev() {
        if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(block) {
            let tasks: Vec<_> = arr
                .into_iter()
                .filter(|t| {
                    t.get("title")
                        .and_then(|v| v.as_str())
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false)
                })
                .collect();
            if !tasks.is_empty() {
                return ParsedPlan {
                    tasks,
                    dependencies: vec![],
                };
            }
        }
    }

    ParsedPlan {
        tasks: vec![],
        dependencies: vec![],
    }
}

fn try_parse_plan(block: &str) -> Option<ParsedPlan> {
    let obj = serde_json::from_str::<serde_json::Value>(block).ok()?;

    // Format: { "tasks": [...], "dependencies": [...] }
    if let Some(tasks) = obj.get("tasks").and_then(|v| v.as_array()) {
        let filtered: Vec<serde_json::Value> = tasks
            .iter()
            .filter(|t| {
                t.get("title")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if !filtered.is_empty() {
            let deps = obj
                .get("dependencies")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let a = e.as_array()?;
                            Some(vec![a.first()?.as_i64()?, a.get(1)?.as_i64()?])
                        })
                        .collect()
                })
                .unwrap_or_default();
            return Some(ParsedPlan {
                tasks: filtered,
                dependencies: deps,
            });
        }
    }

    // Format: plain array of task objects
    if let Some(arr) = obj.as_array() {
        let tasks: Vec<_> = arr
            .iter()
            .filter(|t| {
                t.get("title")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if !tasks.is_empty() {
            return Some(ParsedPlan {
                tasks,
                dependencies: vec![],
            });
        }
    }

    None
}

/// Scan text for a JSON object containing "tasks" using brace-depth matching.
fn find_json_in_text(text: &str) -> Option<ParsedPlan> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut best: Option<ParsedPlan> = None;

    while i < bytes.len() {
        if bytes[i] == b'{' {
            let start = i;
            let mut depth = 0i32;
            let mut j = i;
            while j < bytes.len() {
                if bytes[j] == b'{' {
                    depth += 1;
                }
                if bytes[j] == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if depth == 0 && j < bytes.len() {
                let candidate = &text[start..=j];
                if candidate.contains("\"tasks\"") {
                    if let Some(plan) = try_parse_plan(candidate) {
                        best = Some(plan);
                    }
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }

    best
}

fn json_value_from_output(text: &str) -> Option<serde_json::Value> {
    let re = regex_lite::Regex::new(r"```(?:json)?\s*\n?([\s\S]*?)```").ok()?;
    for capture in re.captures_iter(text).collect::<Vec<_>>().into_iter().rev() {
        if let Ok(value) = serde_json::from_str(capture[1].trim()) {
            return Some(value);
        }
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim()) {
        if let Some(result) = value.get("result").and_then(|item| item.as_str()) {
            return json_value_from_output(result);
        }
        return Some(value);
    }
    let bytes = text.as_bytes();
    for start in (0..bytes.len()).filter(|index| bytes[*index] == b'{') {
        let mut depth = 0i32;
        let mut in_string = false;
        let mut escaped = false;
        for end in start..bytes.len() {
            let byte = bytes[end];
            if in_string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                continue;
            }
            if byte == b'"' {
                in_string = true;
            } else if byte == b'{' {
                depth += 1;
            } else if byte == b'}' {
                depth -= 1;
                if depth == 0 {
                    if let Ok(value) = serde_json::from_str(&text[start..=end]) {
                        return Some(value);
                    }
                    break;
                }
            }
        }
    }
    None
}

fn flow_planning_prompt(
    request: &str,
    project: &pq::Project,
    agents: &[db::flow_agents::FlowAgent],
) -> String {
    let roster = agents
        .iter()
        .map(|agent| {
            format!(
                "- id {}: {} — {} ({}/{}) skills={} MCP={}",
                agent.id,
                agent.name,
                agent.description,
                agent.model,
                agent.thinking_effort,
                agent.skills.join(", "),
                agent.mcp_servers
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        r##"Design an editable Agent Flow for this request:

{request}

Project: {name}
Primary repository only: {working_dir}

Existing Flow agents (reuse by numeric existingAgentId whenever suitable):
{roster}

Return exactly one JSON object, with no prose after it:
```json
{{
  "name": "Flow name",
  "description": "Outcome",
  "agents": [
    {{"key":"builder","existingAgentId":1}},
    {{"key":"reviewer","name":"Reviewer","description":"Reviews changes","prompt":"Review the implementation","model":"sonnet","thinkingEffort":"high","color":"#8B5CF6"}}
  ],
  "nodes": [
    {{"id":"build","kind":"work","agentRef":"builder","title":"Build it","description":"Self-contained instructions","taskType":"feature","acceptanceCriteria":"Observable proof","position":{{"x":80,"y":100}}}}
  ],
  "edges": [{{"from":"build","to":"review","condition":"on_success"}}]
}}
```
Rules: node kind is work or review. Edge condition is always, on_success, on_failure, or on_any. The graph must be acyclic and have exactly one deliverable sink through always/on_success edges. Every agentRef must match an agents[].key. Reuse existing agents before proposing new ones. Include selected skill names and MCP server configuration only when needed. Approval saves an editable flow; it does not run unless the user separately requests start now."##,
        request = request.trim(),
        name = project.name,
        working_dir = project.working_dir,
        roster = roster
    )
}

fn normalize_flow_proposal(
    db: &db::DbPool,
    project_id: i64,
    value: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let object = value
        .as_object()
        .ok_or("Flow proposal must be a JSON object")?;
    let raw_agents = object
        .get("agents")
        .and_then(|item| item.as_array())
        .ok_or("Flow proposal needs agents")?;
    let raw_nodes = object
        .get("nodes")
        .and_then(|item| item.as_array())
        .ok_or("Flow proposal needs nodes")?;
    let raw_edges = object
        .get("edges")
        .and_then(|item| item.as_array())
        .cloned()
        .unwrap_or_default();
    let mut refs = HashMap::<String, i64>::new();
    let mut agents = Vec::new();
    let mut next_temp = -1i64;
    for raw in raw_agents {
        let key = raw
            .get("key")
            .and_then(|item| item.as_str())
            .ok_or("Every proposed agent needs a key")?
            .trim();
        if key.is_empty() || refs.contains_key(key) {
            return Err(format!("Duplicate or empty agent reference: {key}"));
        }
        let existing = raw.get("existingAgentId").and_then(|item| item.as_i64());
        let id = if let Some(id) = existing {
            let agent = db::flow_agents::get(db, id)
                .ok_or(format!("Existing Flow agent {id} was not found"))?;
            if agent.project_id.is_some() && agent.project_id != Some(project_id) {
                return Err(format!("Flow agent {id} is not available to this project"));
            }
            id
        } else {
            let id = next_temp;
            next_temp -= 1;
            id
        };
        refs.insert(key.to_string(), id);
        let mut normalized = raw.clone();
        normalized["tempId"] = serde_json::json!(id);
        agents.push(normalized);
    }
    let mut nodes = Vec::new();
    for raw in raw_nodes {
        let agent_ref = raw
            .get("agentRef")
            .and_then(|item| item.as_str())
            .ok_or("Every node needs agentRef")?;
        let agent_id = *refs
            .get(agent_ref)
            .ok_or(format!("Unknown agentRef: {agent_ref}"))?;
        nodes.push(serde_json::json!({
            "id": raw.get("id").and_then(|item| item.as_str()).unwrap_or(""),
            "kind": raw.get("kind").and_then(|item| item.as_str()).unwrap_or("work"),
            "agentId": agent_id,
            "title": raw.get("title").and_then(|item| item.as_str()).unwrap_or(""),
            "description": raw.get("description").and_then(|item| item.as_str()).unwrap_or(""),
            "taskType": raw.get("taskType").and_then(|item| item.as_str()).unwrap_or("feature"),
            "acceptanceCriteria": raw.get("acceptanceCriteria").and_then(|item| item.as_str()).unwrap_or(""),
            "model": raw.get("model").and_then(|item| item.as_str()).unwrap_or(""),
            "thinkingEffort": raw.get("thinkingEffort").and_then(|item| item.as_str()).unwrap_or(""),
            "position": raw.get("position").cloned().unwrap_or_else(|| serde_json::json!({}))
        }));
    }
    let graph: db::flows::FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": nodes, "edges": raw_edges, "viewport": {"x":0,"y":0,"zoom":1}
    }))
    .map_err(|error| error.to_string())?;
    let validation = crate::services::flows::validate_graph(db, project_id, &graph);
    // Negative IDs stand for proposed agents and are intentionally absent from DB.
    let errors: Vec<_> = validation
        .errors
        .into_iter()
        .filter(|error| !error.contains("missing or inaccessible Flow agent -"))
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(serde_json::json!({
        "name": object.get("name").and_then(|item| item.as_str()).unwrap_or("Generated flow"),
        "description": object.get("description").and_then(|item| item.as_str()).unwrap_or(""),
        "agents": agents,
        "graph": graph,
        "warnings": validation.warnings,
    }))
}

#[tauri::command]
pub fn start_flow_planning(
    app: AppHandle,
    project_id: i64,
    request: String,
    model: Option<String>,
) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let project = pq::get_by_id(&db, project_id).ok_or("Project not found")?;
    if request.trim().is_empty() {
        return Err("Describe the flow you want".into());
    }
    if ACTIVE_PLANS.lock().contains_key(&project_id) {
        return Err("Planning already in progress".into());
    }
    let prompt = flow_planning_prompt(
        &request,
        &project,
        &db::flow_agents::list_for_project(&db, project_id),
    );
    let plan_id = format!(
        "flow-plan-{}-{}",
        project_id,
        chrono::Utc::now().timestamp_millis()
    );
    let result_id = plan_id.clone();
    let working_dir = project.working_dir.clone();
    let selected_model = model.unwrap_or_else(|| "sonnet".into());
    app.emit(
        "flow_plan:started",
        serde_json::json!({"projectId":project_id,"planId":plan_id}),
    )
    .ok();
    std::thread::spawn(move || {
        app.emit("flow_plan:log", serde_json::json!({"projectId":project_id,"type":"system","message":"Inspecting the project and designing operators…"})).ok();
        let mut command = crate::child_env::claude_command();
        command
            .args([
                "-p",
                &prompt,
                "--output-format",
                "json",
                "--dangerously-skip-permissions",
                "--model",
                &selected_model,
            ])
            .current_dir(&working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        #[cfg(target_os = "windows")]
        command.creation_flags(CREATE_NO_WINDOW);
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                app.emit("flow_plan:completed", serde_json::json!({"projectId":project_id,"planId":result_id,"error":error.to_string()})).ok();
                return;
            }
        };
        ACTIVE_PLANS.lock().insert(project_id, child.id());
        let output = child.wait_with_output();
        ACTIVE_PLANS.lock().remove(&project_id);
        match output {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stdout);
                let proposal = json_value_from_output(&text)
                    .ok_or_else(|| "Planner did not return a JSON flow".to_string())
                    .and_then(|value| normalize_flow_proposal(&db::get_db(), project_id, value));
                match proposal {
                    Ok(proposal) => {
                        app.emit("flow_plan:completed", serde_json::json!({"projectId":project_id,"planId":result_id,"proposal":proposal})).ok();
                    }
                    Err(error) => {
                        app.emit("flow_plan:completed", serde_json::json!({"projectId":project_id,"planId":result_id,"error":error,"analysis":text})).ok();
                    }
                }
            }
            Err(error) => {
                app.emit("flow_plan:completed", serde_json::json!({"projectId":project_id,"planId":result_id,"error":error.to_string()})).ok();
            }
        }
    });
    Ok(serde_json::json!({"planId": plan_id, "status":"started"}))
}

#[tauri::command]
pub fn approve_flow_plan(
    app: AppHandle,
    project_id: i64,
    proposal: serde_json::Value,
    start_now: bool,
) -> Result<serde_json::Value, String> {
    let db = db::get_db();
    let mut graph: db::flows::FlowGraph = serde_json::from_value(
        proposal
            .get("graph")
            .cloned()
            .ok_or("Proposal has no graph")?,
    )
    .map_err(|error| error.to_string())?;
    let structural = crate::services::flows::validate_graph(&db, project_id, &graph);
    let structural_errors: Vec<_> = structural
        .errors
        .into_iter()
        .filter(|error| !error.contains("missing or inaccessible Flow agent -"))
        .collect();
    if !structural_errors.is_empty() {
        return Err(structural_errors.join("\n"));
    }
    let raw_agents = proposal
        .get("agents")
        .and_then(|item| item.as_array())
        .cloned()
        .unwrap_or_default();
    let existing_names: std::collections::HashSet<_> =
        db::flow_agents::list_for_project(&db, project_id)
            .into_iter()
            .filter(|agent| agent.project_id == Some(project_id))
            .map(|agent| agent.name.to_ascii_lowercase())
            .collect();
    let mut proposed_names = std::collections::HashSet::new();
    for raw in &raw_agents {
        if raw
            .get("tempId")
            .and_then(|item| item.as_i64())
            .unwrap_or(0)
            >= 0
        {
            continue;
        }
        let name = raw
            .get("name")
            .and_then(|item| item.as_str())
            .unwrap_or("Flow agent");
        let normalized = name.trim().to_ascii_lowercase();
        if normalized.is_empty()
            || existing_names.contains(&normalized)
            || !proposed_names.insert(normalized)
        {
            return Err(format!(
                "A project Flow agent named ‘{}’ already exists",
                name.trim()
            ));
        }
    }
    let mut ids = HashMap::new();
    let mut created_agent_ids = Vec::new();
    for raw in raw_agents {
        let temp = raw
            .get("tempId")
            .and_then(|item| item.as_i64())
            .ok_or("Proposed agent has no temporary ID")?;
        if temp > 0 {
            ids.insert(temp, temp);
            continue;
        }
        let name = raw
            .get("name")
            .and_then(|item| item.as_str())
            .unwrap_or("Flow agent");
        let input =
            match crate::commands::flow_agents::normalize_input(db::flow_agents::FlowAgentInput {
                project_id: Some(project_id),
                name: name.into(),
                description: raw
                    .get("description")
                    .and_then(|item| item.as_str())
                    .unwrap_or("")
                    .into(),
                color: raw
                    .get("color")
                    .and_then(|item| item.as_str())
                    .unwrap_or("#8B5CF6")
                    .into(),
                avatar_seed: name.into(),
                prompt: raw
                    .get("prompt")
                    .and_then(|item| item.as_str())
                    .unwrap_or("")
                    .into(),
                model: raw
                    .get("model")
                    .and_then(|item| item.as_str())
                    .unwrap_or("sonnet")
                    .into(),
                thinking_effort: raw
                    .get("thinkingEffort")
                    .and_then(|item| item.as_str())
                    .unwrap_or("medium")
                    .into(),
                permission_mode: "inherit".into(),
                allowed_tools: String::new(),
                skills: raw
                    .get("skills")
                    .and_then(|item| item.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                mcp_servers: raw
                    .get("mcpServers")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({})),
                memory: String::new(),
            }) {
                Ok(input) => input,
                Err(error) => {
                    let conn = db.lock();
                    for id in &created_agent_ids {
                        let _ = conn
                            .execute("DELETE FROM flow_agents WHERE id=?1", rusqlite::params![id]);
                    }
                    return Err(error);
                }
            };
        let id = match db::flow_agents::create(&db, &input) {
            Ok(id) => id,
            Err(error) => {
                let conn = db.lock();
                for id in &created_agent_ids {
                    let _ =
                        conn.execute("DELETE FROM flow_agents WHERE id=?1", rusqlite::params![id]);
                }
                return Err(error.to_string());
            }
        };
        created_agent_ids.push(id);
        ids.insert(temp, id);
    }
    for node in &mut graph.nodes {
        if let Some(id) = ids.get(&node.agent_id) {
            node.agent_id = *id;
        }
    }
    let input = db::flows::FlowInput {
        project_id,
        name: proposal
            .get("name")
            .and_then(|item| item.as_str())
            .unwrap_or("Generated flow")
            .into(),
        description: proposal
            .get("description")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .into(),
        graph,
    };
    let validation = crate::services::flows::validate_graph(&db, project_id, &input.graph);
    if !validation.is_valid() {
        let conn = db.lock();
        for id in &created_agent_ids {
            let _ = conn.execute("DELETE FROM flow_agents WHERE id=?1", rusqlite::params![id]);
        }
        return Err(validation.errors.join("\n"));
    }
    let id = match db::flows::save(&db, None, &input) {
        Ok(id) => id,
        Err(error) => {
            let conn = db.lock();
            for id in &created_agent_ids {
                let _ = conn.execute("DELETE FROM flow_agents WHERE id=?1", rusqlite::params![id]);
            }
            return Err(error.to_string());
        }
    };
    let Some(flow) = db::flows::get(&db, id) else {
        let _ = db::flows::delete(&db, id);
        let conn = db.lock();
        for id in &created_agent_ids {
            let _ = conn.execute("DELETE FROM flow_agents WHERE id=?1", rusqlite::params![id]);
        }
        return Err("Saved flow disappeared".into());
    };
    let run = if start_now {
        let project = pq::get_by_id(&db, project_id).ok_or("Project not found")?;
        let base = project.pr_base_branch.as_deref().unwrap_or("main");
        let trunk = crate::claude::runner::sanitize_branch_name(&format!(
            "trunk/flow/generated-{}",
            chrono::Utc::now().timestamp_millis()
        ));
        match crate::services::flows::start_flow_run(&db, &app, &flow, &trunk, base) {
            Ok(run) => Some(run),
            Err(error) => {
                let _ = db::flows::delete(&db, id);
                let conn = db.lock();
                for id in &created_agent_ids {
                    let _ =
                        conn.execute("DELETE FROM flow_agents WHERE id=?1", rusqlite::params![id]);
                }
                return Err(error);
            }
        }
    } else {
        None
    };
    Ok(serde_json::json!({"flow":flow,"run":run}))
}

#[cfg(test)]
mod flow_plan_tests {
    use super::*;
    use parking_lot::Mutex;
    use std::sync::Arc;

    fn pool() -> db::DbPool {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        db::schema::create_tables(&connection);
        db::schema::run_migrations(&connection);
        let db = Arc::new(Mutex::new(connection));
        db.lock().execute(
            "INSERT INTO projects(id,name,slug,working_dir) VALUES(1,'Board','board','/tmp/board')",
            [],
        ).unwrap();
        db
    }

    #[test]
    fn json_extraction_handles_fences_prose_wrappers_and_strings_with_braces() {
        let fenced = "analysis\n```json\n{\"name\":\"one\",\"note\":\"{safe}\"}\n```";
        assert_eq!(json_value_from_output(fenced).unwrap()["name"], "one");
        let wrapped = "Before {\"name\":\"two\",\"nodes\":[]} after";
        assert_eq!(json_value_from_output(wrapped).unwrap()["name"], "two");
        assert!(json_value_from_output("not json").is_none());
    }

    #[test]
    fn flow_prompt_exposes_roster_schema_and_save_before_run_rule() {
        let db = pool();
        let agent_id = db::flow_agents::create(
            &db,
            &db::flow_agents::FlowAgentInput {
                project_id: Some(1),
                name: "Builder".into(),
                description: "Ships".into(),
                color: "#fff".into(),
                avatar_seed: "builder".into(),
                prompt: "Build".into(),
                model: "sonnet".into(),
                thinking_effort: "high".into(),
                permission_mode: "inherit".into(),
                allowed_tools: String::new(),
                skills: vec!["testing".into()],
                mcp_servers: serde_json::json!({"git":{}}),
                memory: String::new(),
            },
        )
        .unwrap();
        let project = pq::get_by_id(&db, 1).unwrap();
        let prompt = flow_planning_prompt(
            "Ship a feature",
            &project,
            &db::flow_agents::list_for_project(&db, 1),
        );
        assert!(prompt.contains(&format!("id {agent_id}: Builder")));
        assert!(prompt.contains("agentRef"));
        assert!(prompt.contains("on_failure"));
        assert!(prompt.contains("does not run"));
        assert!(prompt.contains("testing"));
    }

    #[test]
    fn normalizer_resolves_existing_and_proposed_agents_into_an_editable_graph() {
        let db = pool();
        let existing = db::flow_agents::create(
            &db,
            &db::flow_agents::FlowAgentInput {
                project_id: Some(1),
                name: "Builder".into(),
                description: String::new(),
                color: "#fff".into(),
                avatar_seed: "builder".into(),
                prompt: "Build".into(),
                model: "sonnet".into(),
                thinking_effort: "medium".into(),
                permission_mode: "inherit".into(),
                allowed_tools: String::new(),
                skills: vec![],
                mcp_servers: serde_json::json!({}),
                memory: String::new(),
            },
        )
        .unwrap();
        let raw = serde_json::json!({
            "name":"Ship", "agents":[
                {"key":"build","existingAgentId":existing},
                {"key":"review","name":"Reviewer","prompt":"Review"}
            ],
            "nodes":[
                {"id":"build","kind":"work","agentRef":"build","title":"Build"},
                {"id":"review","kind":"review","agentRef":"review","title":"Review"}
            ],
            "edges":[{"from":"build","to":"review","condition":"on_success"}]
        });
        let proposal = normalize_flow_proposal(&db, 1, raw).unwrap();
        assert_eq!(proposal["graph"]["nodes"][0]["agentId"], existing);
        assert_eq!(proposal["graph"]["nodes"][1]["agentId"], -1);
        assert_eq!(proposal["agents"][1]["tempId"], -1);
    }
}
