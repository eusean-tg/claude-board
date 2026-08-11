use crate::claude::runner;
use crate::claude::state_machine::{EngineConfig, TaskStatus};
use crate::config;
use crate::db::{self, activity, dependencies, projects, tasks, DbPool};
use crate::services::orchestration;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

/// Shared shutdown flag — set to true when app is exiting.
static SHUTDOWN: once_cell::sync::Lazy<Arc<AtomicBool>> =
    once_cell::sync::Lazy::new(|| Arc::new(AtomicBool::new(false)));

/// Signal all background queue threads to stop.
pub fn request_shutdown() {
    SHUTDOWN.store(true, Ordering::SeqCst);
    runner::cleanup_all();
    log::info!("Queue shutdown requested — background threads will exit");
}

/// Recover orphaned tasks and kick-start auto-queue on app startup.
/// Must be called once after db::init_db() in the setup hook.
pub fn startup_recovery(app: &AppHandle) {
    let db = db::get_db();

    // 1. Recover orphaned tasks
    let (recovered, testing_ids) = tasks::recover_orphaned_tasks(&db);
    if recovered > 0 {
        log::info!(
            "Recovered {} orphaned in_progress task(s) back to backlog",
            recovered
        );
        app.emit("task:updated", &serde_json::json!({"recovered": recovered}))
            .ok();
    }

    // 2. Re-trigger auto-test for tasks that were mid-testing when app crashed
    if !testing_ids.is_empty() {
        log::info!(
            "Found {} task(s) in testing state, re-triggering auto-test",
            testing_ids.len()
        );
        let app_test = app.clone();
        std::thread::spawn(move || {
            // Small delay to let the app fully initialize
            std::thread::sleep(std::time::Duration::from_secs(3));
            let db = db::get_db();
            for task_id in testing_ids {
                if let Some(task) = tasks::get_by_id(&db, task_id) {
                    if let Some(project) = projects::get_by_id(&db, task.project_id) {
                        if project.auto_test.unwrap_or(0) == 1 {
                            log::info!(
                                "Re-starting auto-test for task {} ({})",
                                task_id,
                                task.title
                            );
                            tasks::add_log(
                                &db,
                                task_id,
                                "Auto-test: Resuming after app restart...",
                                "system",
                                None,
                            );
                            let mcp_port = config::load_from_handle(&app_test).port;
                            let working_dir =
                                db::workspaces::task_working_dir(&db, &task, &project);
                            runner::start_test(
                                &task,
                                app_test.clone(),
                                &working_dir,
                                &project,
                                mcp_port,
                            );
                        }
                    }
                }
            }
        });
    }

    // 3. Kick-start auto-queue for all projects that have it enabled
    let project_ids = tasks::get_auto_queue_project_ids(&db);
    for pid in &project_ids {
        start_next_queued(&db, app, *pid);
    }

    // 4. Start periodic queue poll (every 15 seconds, shutdown-aware)
    let app_handle = app.clone();
    let shutdown = SHUTDOWN.clone();
    std::thread::Builder::new()
        .name("queue-poll".into())
        .spawn(move || {
            log::info!("Queue poll thread started");
            while !shutdown.load(Ordering::SeqCst) {
                // Sleep in small increments to respond to shutdown quickly
                for _ in 0..15 {
                    if shutdown.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                let db = db::get_db();
                // Enforce task timeouts before starting new tasks
                runner::enforce_timeouts(&app_handle);
                let pids = tasks::get_auto_queue_project_ids(&db);
                for pid in pids {
                    if shutdown.load(Ordering::SeqCst) {
                        return;
                    }
                    start_next_queued(&db, &app_handle, pid);
                }
            }
            log::info!("Queue poll thread stopped");
        })
        .ok();
}

/// Try to start the next queued task(s) respecting concurrency and DAG dependencies.
pub fn start_next_queued(db: &DbPool, app: &AppHandle, project_id: i64) {
    let auto_queue = projects::get_by_id(db, project_id)
        .and_then(|p| p.auto_queue)
        .unwrap_or(0);
    if auto_queue == 0 {
        return;
    }
    start_ready(db, app, project_id, None);
}

/// Start the ready tasks of one group, whatever the project's auto-queue setting is.
///
/// A chain the user explicitly asked to run has to reach the end on its own.
/// `auto_queue` governs whether the app starts work nobody asked for; it is off by
/// default, so routing a group through `start_next_queued` would leave the tasks
/// sitting in Backlog with nothing to explain why.
///
/// Scoped to the group's members so enabling nothing else: unrelated ready tasks
/// stay where they are.
pub fn start_group_members(db: &DbPool, app: &AppHandle, project_id: i64, group_id: i64) {
    start_ready(db, app, project_id, Some(group_id));
}

/// Give the most-downstream waiting task a group and a trunk, and start its leaves.
///
/// Returns true when a chain was started, so the caller can stop there for this tick.
///
/// At most one per call, on purpose. Forming a group claims every task in the chain, so
/// two candidates sharing prerequisites cannot both have them; the first takes them and
/// the second is skipped until that run finishes. Doing one at a time makes that the
/// normal case rather than a collision to report.
fn start_a_chain(db: &DbPool, app: &AppHandle, project_id: i64, mcp_port: u16) -> bool {
    for target in dependencies::get_chain_targets(db, project_id) {
        // Already running as a chain, or held by a run that stopped and is waiting for a
        // person. Either way there is nothing for the queue to start.
        if crate::db::task_groups::run_for_task(db, target.id).is_some() {
            continue;
        }
        if dependencies::are_all_parents_met(db, target.id) {
            // Ready on its own — no prerequisites to run first, so it is ordinary queue
            // work and gets no trunk.
            continue;
        }
        // StopPolicy::Refuse: abandoning a stopped run discards a decision that is the
        // user's to make, and its trunk holds the work that did merge.
        match orchestration::start_chain(
            db,
            app,
            target.id,
            mcp_port,
            orchestration::StopPolicy::Refuse,
        ) {
            Ok(orchestration::ChainStart::Grouped {
                group_id,
                queued,
                trunk,
            }) => {
                log::info!(
                    "auto-queue started run {} on {} over {} task(s), for {}",
                    group_id,
                    trunk,
                    queued.len(),
                    target.title
                );
                activity::add(
                    db,
                    project_id,
                    Some(target.id),
                    "run_started",
                    &format!("Dependency run started on {} for {}", trunk, target.title),
                    None,
                );
                return true;
            }
            Ok(orchestration::ChainStart::Partitioned { groups, queued }) => {
                log::info!(
                    "auto-queue started {} repository integration runs over {} task(s), for {}",
                    groups.len(),
                    queued.len(),
                    target.title
                );
                activity::add(
                    db,
                    project_id,
                    Some(target.id),
                    "run_started",
                    &format!(
                        "Cross-repository dependency run started in {} integrations for {}",
                        groups.len(),
                        target.title
                    ),
                    None,
                );
                return true;
            }
            // Its prerequisites are spoken for by another run, or by one that stopped.
            Ok(orchestration::ChainStart::Claimed(_)) => continue,
            // Reachable only if the target's own prerequisites became met between the
            // query and here, which the next tick handles as ordinary ready work.
            Ok(orchestration::ChainStart::Single { .. }) => return true,
            Err(e) => {
                log::error!(
                    "auto-queue could not start a run for task {}: {}",
                    target.id,
                    e
                );
                continue;
            }
        }
    }
    false
}

/// Start as many ready tasks as the concurrency limit allows.
///
/// With `only_group`, considers just that group's members.
fn start_ready(db: &DbPool, app: &AppHandle, project_id: i64, only_group: Option<i64>) {
    let project = match projects::get_by_id(db, project_id) {
        Some(p) => p,
        None => return,
    };
    // The circuit breaker is a safety mechanism rather than a preference, so it
    // applies to an explicitly requested group too.
    if project.circuit_breaker_active.unwrap_or(0) == 1 {
        return;
    }

    // Polling is also a recovery path for flow condition changes that happened
    // just before a crash or event delivery failure.
    for run in crate::db::flows::list_runs(db, project_id)
        .into_iter()
        .filter(|run| run.status == "active")
    {
        let skipped = crate::services::flows::propagate_skips(db, run.group_id);
        for task_id in skipped {
            app.emit("task:updated", &tasks::get_by_id(db, task_id))
                .ok();
        }
        crate::services::flows::finish_skipped_group_if_terminal(db, run.group_id);
    }

    let mcp_port = config::load_from_handle(app).port;

    // Form chains before starting anything loose, and only when considering the whole
    // project — the scoped call below is a group carrying itself forward, and looking
    // for new chains there would recurse.
    //
    // Auto-Queue asks the same question a person does: not "what has nothing blocking
    // it" (the leaves, which it used to start bare off the base branch) but "what did
    // someone want finished". That task gets a group and a trunk exactly as if its
    // Start button had been pressed, and its leaves start immediately as members.
    if only_group.is_none() && start_a_chain(db, app, project_id, mcp_port) {
        // The chain filled the slots it was entitled to. Whatever else is ready keeps
        // until the next tick, rather than being counted against a stale slot figure.
        return;
    }

    let max_conc = project.max_concurrent.unwrap_or(1) as usize;
    // Count only ACTUALLY running tasks (process alive), not just DB status
    let all_tasks = tasks::get_by_project(db, project_id);
    let running = all_tasks
        .iter()
        .filter(|t| {
            t.status.as_deref() == Some(TaskStatus::InProgress.as_str())
                && (runner::is_running(t.id) || runner::is_starting(t.id))
        })
        .count();
    let slots = max_conc.saturating_sub(running);
    if slots == 0 {
        return;
    }

    // Get backlog tasks with ALL dependencies met (DAG-aware)
    let ready = dependencies::get_ready_tasks(db, project_id);
    let ready: Vec<_> = match only_group {
        Some(group_id) => {
            let members = crate::db::task_groups::members(db, group_id);
            ready
                .into_iter()
                .filter(|t| members.contains(&t.id))
                .collect()
        }
        None => ready,
    };

    let roots = db::workspaces::list_roots(db, project_id);
    let mut running_by_root = std::collections::HashMap::<Option<i64>, usize>::new();
    let mut busy_agents = std::collections::HashSet::<(i64, i64)>::new();
    for running_task in all_tasks.iter().filter(|t| {
        t.status.as_deref() == Some(TaskStatus::InProgress.as_str())
            && (runner::is_running(t.id) || runner::is_starting(t.id))
    }) {
        if let Some((run, node, _)) = crate::db::flows::run_context_for_task(db, running_task.id) {
            busy_agents.insert((run.id, node.agent_id));
        }
        let target_ids = db::workspaces::task_target_ids(db, running_task.id);
        for root_id in if target_ids.is_empty() {
            running_task.primary_root_id.into_iter().collect()
        } else {
            target_ids
        } {
            *running_by_root.entry(Some(root_id)).or_default() += 1;
        }
    }
    let mut started = 0;

    for task in &ready {
        if started >= slots {
            break;
        }
        if runner::is_running(task.id) || runner::is_starting(task.id) {
            continue;
        }
        let agent_key = crate::db::flows::run_context_for_task(db, task.id)
            .map(|(run, node, _)| (run.id, node.agent_id));
        if agent_key.is_some_and(|key| busy_agents.contains(&key)) {
            continue;
        }
        let target_ids = db::workspaces::task_target_ids(db, task.id);
        let target_ids = if target_ids.is_empty() {
            task.primary_root_id.into_iter().collect::<Vec<_>>()
        } else {
            target_ids
        };
        let repository_full = target_ids.iter().any(|root_id| {
            let root_limit = roots
                .iter()
                .find(|root| root.id == *root_id)
                .map(|root| root.max_concurrent)
                .filter(|limit| *limit > 0)
                .unwrap_or(max_conc as i64) as usize;
            running_by_root.get(&Some(*root_id)).copied().unwrap_or(0) >= root_limit
        });
        if repository_full {
            continue;
        }

        tasks::update_status(db, task.id, TaskStatus::InProgress.as_str());
        if task.started_at.is_none() {
            tasks::set_started(db, task.id);
        } else {
            tasks::set_resumed(db, task.id);
        }
        crate::services::gsd::apply_task_status_cascade(db, Some(app), task.id);

        let updated = match tasks::get_by_id(db, task.id) {
            Some(t) => t,
            None => {
                log::error!(
                    "start_next_queued: task {} not found after status update",
                    task.id
                );
                continue;
            }
        };
        let working_dir = db::workspaces::task_working_dir(db, &updated, &project);
        runner::start(&updated, app.clone(), &working_dir, &project, mcp_port);
        activity::add(
            db,
            project_id,
            Some(task.id),
            "queue_auto_started",
            &format!("Auto-started: {}", task.title),
            None,
        );
        crate::services::notification::notify_queue_started(
            app,
            &crate::services::notification::TaskNotification::new(
                &task.title,
                task.task_key.as_deref(),
            ),
        );
        crate::services::webhook::fire(
            project_id,
            "queue_auto_started",
            &format!("Auto-started: {}", task.title),
            serde_json::json!({"taskId": task.id, "taskKey": task.task_key, "title": task.title}),
        );

        if let Ok(mut val) = serde_json::to_value(&updated) {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("is_running".into(), serde_json::Value::Bool(true));
            }
            app.emit("task:updated", &val).ok();
        }
        started += 1;
        if let Some(key) = agent_key {
            busy_agents.insert(key);
        }
        for root_id in target_ids {
            *running_by_root.entry(Some(root_id)).or_default() += 1;
        }
    }
}

/// Called when a task completes — cascades to start newly unblocked dependents
/// and checks if parent task's sub-tasks are all done.
pub fn on_task_completed(db: &DbPool, app: &AppHandle, project_id: i64, task_id: i64) {
    // Check if this task is a sub-task — if so, atomically check if parent can complete
    if let Some(task) = tasks::get_by_id(db, task_id) {
        if let Some(parent_id) = task.parent_task_id {
            // Use transaction to prevent double parent completion from concurrent subtask completions
            let result = db::with_transaction(db, |conn| {
                let total: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM tasks WHERE parent_task_id=?1 AND deleted_at IS NULL",
                        rusqlite::params![parent_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let done: i64 = conn.query_row(
                    &format!("SELECT COUNT(*) FROM tasks WHERE parent_task_id=?1 AND deleted_at IS NULL AND status IN ('{}','{}')",
                        TaskStatus::Done.as_str(), TaskStatus::Testing.as_str()),
                    rusqlite::params![parent_id], |r| r.get(0),
                ).unwrap_or(0);
                if total == 0 || done < total {
                    return Ok(false);
                }

                let awaiting: i64 = conn
                    .query_row(
                        "SELECT COALESCE(awaiting_subtasks, 0) FROM tasks WHERE id=?1",
                        rusqlite::params![parent_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                if awaiting != 1 {
                    return Ok(false);
                }

                // Only auto-complete if parent is still in_progress and awaiting
                conn.execute(
                    &format!("UPDATE tasks SET awaiting_subtasks=0, status='{}', completed_at=datetime('now','localtime'), updated_at=datetime('now','localtime') WHERE id=?1 AND status='{}'",
                        TaskStatus::Testing.as_str(), TaskStatus::InProgress.as_str()),
                    rusqlite::params![parent_id]).map_err(|e| e.to_string())?;
                Ok(true)
            });

            if result.unwrap_or(false) {
                if let Some(parent) = tasks::get_by_id(db, parent_id) {
                    activity::add(
                        db,
                        project_id,
                        Some(parent_id),
                        "subtasks_completed",
                        &format!("All sub-tasks completed for: {}", parent.title),
                        None,
                    );
                    app.emit("task:updated", &parent).ok();
                }
                log::info!("Parent task {} completed — all sub-tasks done", parent_id);
            }
        }
    }
    // Reset circuit breaker counter on success
    projects::reset_consecutive_failures(db, project_id);
    // A grouped task finishing unblocks its siblings, and the group must keep going
    // whether or not the project has auto-queue on.
    if let Some(group) = crate::db::task_groups::for_task(db, task_id) {
        let skipped = crate::services::flows::propagate_skips(db, group.id);
        for skipped_id in skipped {
            app.emit("task:updated", &tasks::get_by_id(db, skipped_id))
                .ok();
        }
        if !crate::services::flows::finish_skipped_group_if_terminal(db, group.id) {
            start_group_members(db, app, project_id, group.id);
        }
    }
    // A completed task can unblock a child in a different repository group. Carry
    // those explicit runs forward even when project auto-queue is disabled.
    let mut downstream_groups = std::collections::HashSet::new();
    for child_id in dependencies::get_child_ids(db, task_id) {
        if let Some(group) = crate::db::task_groups::for_task(db, child_id) {
            if downstream_groups.insert(group.id) {
                start_group_members(db, app, project_id, group.id);
            }
        }
    }
    start_next_queued(db, app, project_id);
}

/// Handle task failure: retry up to max, then permanently fail.
/// Uses EngineConfig for retry limits and backoff parameters.
pub fn handle_task_failure(db: &DbPool, app: &AppHandle, project_id: i64, task_id: i64) {
    let project = match projects::get_by_id(db, project_id) {
        Some(p) => p,
        None => return,
    };
    let task = match tasks::get_by_id(db, task_id) {
        Some(t) => t,
        None => return,
    };

    let config = EngineConfig::from_project(&project);
    let retry_count = task.retry_count.unwrap_or(0);

    if retry_count < config.max_retries {
        tasks::increment_retry(db, task_id);
        tasks::update_status(db, task_id, TaskStatus::Backlog.as_str());
        crate::services::gsd::apply_task_status_cascade(db, Some(app), task_id);
        let new_count = retry_count + 1;
        let final_delay = config.retry_delay(retry_count);
        tasks::set_retry_after(db, task_id, final_delay);
        let msg = format!(
            "Retry {}/{}: {} (backoff {}s)",
            new_count, config.max_retries, task.title, final_delay
        );
        tasks::add_log(
            db,
            task_id,
            &format!(
                "Auto-retry ({}/{}): Waiting {}s before retry...",
                new_count, config.max_retries, final_delay
            ),
            "system",
            None,
        );
        activity::add(db, project_id, Some(task_id), "queue_retry", &msg, None);
        app.emit("task:log", &serde_json::json!({
            "taskId": task_id, "message": format!("Auto-retry ({}/{})", new_count, config.max_retries), "logType": "system"
        })).ok();
        app.emit("task:updated", &tasks::get_by_id(db, task_id))
            .ok();
        start_next_queued(db, app, project_id);
    } else {
        // Retries exhausted — move to failed status
        tasks::increment_retry(db, task_id);
        tasks::update_status(db, task_id, TaskStatus::Failed.as_str());
        crate::services::gsd::apply_task_status_cascade(db, Some(app), task_id);
        let msg = format!(
            "Permanently failed after {} retries: {}",
            config.max_retries, task.title
        );
        tasks::add_log(
            db,
            task_id,
            &format!(
                "All {} retries exhausted. Task will not auto-start. Move manually to retry.",
                config.max_retries
            ),
            "error",
            None,
        );
        activity::add(
            db,
            project_id,
            Some(task_id),
            "task_failed_permanent",
            &msg,
            None,
        );
        app.emit("task:log", &serde_json::json!({
            "taskId": task_id, "message": format!("All {} retries exhausted", config.max_retries), "logType": "error"
        })).ok();
        app.emit("task:updated", &tasks::get_by_id(db, task_id))
            .ok();

        if let Some(group) = crate::db::task_groups::for_task(db, task_id) {
            let skipped = crate::services::flows::propagate_skips(db, group.id);
            for skipped_id in skipped {
                app.emit("task:updated", &tasks::get_by_id(db, skipped_id))
                    .ok();
            }
            if !crate::services::flows::finish_skipped_group_if_terminal(db, group.id) {
                start_group_members(db, app, project_id, group.id);
            }
        }

        // Circuit breaker: track consecutive failures
        let threshold = project.circuit_breaker_threshold.unwrap_or(0);
        if threshold > 0 {
            let count = projects::increment_consecutive_failures(db, project_id);
            if count >= threshold {
                projects::activate_circuit_breaker(db, project_id);
                log::warn!(
                    "Circuit breaker activated for project {} after {} consecutive failures",
                    project_id,
                    count
                );
                tasks::add_log(
                    db,
                    task_id,
                    &format!(
                        "Circuit breaker activated — {} consecutive failures. Queue paused.",
                        count
                    ),
                    "error",
                    None,
                );
                app.emit("project:circuit_breaker", &serde_json::json!({"projectId": project_id, "active": true, "failures": count})).ok();
                crate::services::webhook::fire(
                    project_id,
                    "circuit_breaker_activated",
                    &format!("Circuit breaker: {} failures", count),
                    serde_json::json!({"projectId": project_id, "consecutiveFailures": count}),
                );
            }
        }

        start_next_queued(db, app, project_id);
    }
}
