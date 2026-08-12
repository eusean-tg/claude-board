use super::events::{EventContext, UsageBaseline, UsageSession, UsageTracker};
use super::prompt::build_prompt;
use super::state_machine::{EngineConfig, TaskStatus};
use crate::db::{self, DbPool};
use crate::db::{activity, attachments, flow_agents, projects, roles, snippets, tasks, templates};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tauri::{AppHandle, Emitter};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Active process info: PID and start instant for timeout enforcement.
struct ProcessInfo {
    pid: u32,
    started_at: std::time::Instant,
    project_id: i64,
    working_dir: String,
}

type ProcessMap = Mutex<HashMap<i64, ProcessInfo>>;
type StartingSet = Mutex<HashSet<i64>>;
type WorktreeMap = Mutex<HashMap<i64, Vec<String>>>;

static ACTIVE_PROCESSES: once_cell::sync::Lazy<ProcessMap> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));
static STARTING_TASKS: once_cell::sync::Lazy<StartingSet> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashSet::new()));
static EVENT_CTX: once_cell::sync::Lazy<EventContext> =
    once_cell::sync::Lazy::new(EventContext::new);
/// Maps task_id → repository worktree paths. One logical task may own one path per
/// writable repository and all survive across start/test phases.
static TASK_WORKTREES: once_cell::sync::Lazy<WorktreeMap> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));
/// One lock per repository path, guarding operations that check a branch out in the
/// shared working tree. See [`repo_lock`].
static REPO_LOCKS: once_cell::sync::Lazy<Mutex<HashMap<String, std::sync::Arc<Mutex<()>>>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));

const AGENT_NAMES: &[&str] = &[
    "Nova", "Atlas", "Spark", "Echo", "Pulse", "Drift", "Flux", "Blaze", "Cipher", "Nexus",
    "Orbit", "Prism", "Surge", "Volt", "Apex", "Helix", "Pixel", "Byte", "Quark", "Zephyr", "Onyx",
    "Jade", "Iris", "Sol", "Astra", "Cosmo", "Flare", "Rune", "Vega", "Luna",
];

/// The CLI responsible for a model. Keeping this inference at the execution
/// boundary preserves the existing task schema: old Claude tasks remain valid,
/// while a Codex model id immediately opts a task into Codex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentProvider {
    Claude,
    Codex,
}

impl AgentProvider {
    fn for_model(model: &str) -> Self {
        let id = model.trim().to_ascii_lowercase();
        if id.starts_with("gpt-")
            || id.starts_with("o1")
            || id.starts_with("o3")
            || id.starts_with("o4")
            || id.starts_with("codex")
        {
            Self::Codex
        } else {
            Self::Claude
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
        }
    }

    fn command(self) -> std::process::Command {
        match self {
            Self::Claude => crate::child_env::claude_command(),
            Self::Codex => crate::child_env::codex_command(),
        }
    }
}

struct EffectiveAgentSettings {
    model: String,
    effort: String,
    permission_mode: String,
    allowed_tools: String,
    skill_names: Vec<String>,
    extra_mcp_servers: Option<serde_json::Value>,
}

fn first_nonblank(values: &[Option<&str>], fallback: &str) -> String {
    values
        .iter()
        .flatten()
        .map(|value| value.trim())
        .find(|value| !value.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn resolve_agent_settings(
    task_model: Option<&str>,
    task_effort: Option<&str>,
    agent: Option<&flow_agents::FlowAgent>,
    project_permission_mode: &str,
    project_allowed_tools: &str,
) -> EffectiveAgentSettings {
    let agent_model = agent.map(|value| value.model.as_str());
    let agent_effort = agent.map(|value| value.thinking_effort.as_str());
    let agent_overrides_permissions = agent
        .map(|value| value.permission_mode.trim() != "inherit")
        .unwrap_or(false);

    EffectiveAgentSettings {
        model: first_nonblank(&[task_model, agent_model], "sonnet"),
        effort: first_nonblank(&[task_effort, agent_effort], "medium"),
        permission_mode: if agent_overrides_permissions {
            agent.unwrap().permission_mode.trim().to_string()
        } else {
            project_permission_mode.to_string()
        },
        allowed_tools: if agent_overrides_permissions {
            agent.unwrap().allowed_tools.clone()
        } else {
            project_allowed_tools.to_string()
        },
        skill_names: agent.map(|value| value.skills.clone()).unwrap_or_default(),
        extra_mcp_servers: agent.map(|value| value.mcp_servers.clone()),
    }
}

fn assign_agent_name(task_id: i64, db: &crate::db::DbPool) -> String {
    let idx = (task_id as usize + rand::random::<usize>()) % AGENT_NAMES.len();
    let name = AGENT_NAMES[idx].to_string();
    crate::db::tasks::set_agent_name(db, task_id, &name);
    name
}

pub fn is_running(task_id: i64) -> bool {
    ACTIVE_PROCESSES.lock().contains_key(&task_id)
}

pub fn is_starting(task_id: i64) -> bool {
    STARTING_TASKS.lock().contains(&task_id)
}

/// Fetch task and set is_running field, then emit task:updated event.
/// Send one task's current UI state to the board.
///
/// `is_running` is set here rather than in `get_for_ui`, which reads rows only: a
/// card that has just been started is not running according to its row.
pub(crate) fn emit_task_updated(db: &DbPool, app: &AppHandle, task_id: i64) {
    if let Some(mut task) = tasks::get_for_ui(db, task_id) {
        task.is_running = is_running(task_id);
        app.emit("task:updated", &task).ok();
    }
}

pub fn stop(task_id: i64, db: &DbPool, app: &AppHandle) {
    if let Some(info) = ACTIVE_PROCESSES.lock().remove(&task_id) {
        let working_dir = info.working_dir.clone();
        kill_process(info.pid);
        STARTING_TASKS.lock().remove(&task_id);
        EVENT_CTX.task_usage.lock().remove(&task_id);
        EVENT_CTX
            .active_tool_calls
            .lock()
            .retain(|_, tc| tc.task_id != task_id);
        super::events::clear_task_file_access(task_id);
        // Clean up worktree — use project working_dir (parent of .worktrees)
        // Determine project root: if working_dir is a worktree, its parent's parent is the project root
        let project_root = if let Some(task) = tasks::get_by_id(db, task_id) {
            projects::get_by_id(db, task.project_id)
                .map(|p| p.working_dir)
                .unwrap_or(working_dir)
        } else {
            working_dir
        };
        cleanup_task_worktree(task_id, &project_root);
        tasks::add_log(
            db,
            task_id,
            "Claude process stopped by user.",
            "system",
            None,
        );
        app.emit(
            "task:log",
            &serde_json::json!({
                "taskId": task_id, "message": "Claude process stopped by user.", "logType": "system"
            }),
        )
        .ok();
    }
}

/// Check active processes for timeout violations and kill them.
/// Called periodically from queue poll thread.
pub fn enforce_timeouts(app: &AppHandle) {
    let db = crate::db::get_db();

    // Collect tasks that exceeded timeout (snapshot under lock, then act outside lock)
    let timed_out: Vec<(i64, u32, String)> = {
        let procs = ACTIVE_PROCESSES.lock();
        let mut result = Vec::new();
        for (task_id, info) in procs.iter() {
            let project = projects::get_by_id(&db, info.project_id);
            let timeout_min = project
                .as_ref()
                .and_then(|p| p.task_timeout_minutes)
                .unwrap_or(0);
            if timeout_min > 0 {
                let elapsed_min = info.started_at.elapsed().as_secs() / 60;
                if elapsed_min >= timeout_min as u64 {
                    result.push((*task_id, info.pid, info.working_dir.clone()));
                }
            }
        }
        result
    };

    for (task_id, _pid, working_dir) in timed_out {
        let task = tasks::get_by_id(&db, task_id);
        let title = task.as_ref().map(|t| t.title.as_str()).unwrap_or("unknown");
        let project_id = task.as_ref().map(|t| t.project_id).unwrap_or(0);

        log::warn!("Task {} ({}) timed out — killing process", task_id, title);
        tasks::add_log(
            &db,
            task_id,
            "Task timed out — process killed.",
            "error",
            None,
        );
        app.emit(
            "task:log",
            &serde_json::json!({
                "taskId": task_id, "message": "Task timed out — process killed.", "logType": "error"
            }),
        )
        .ok();

        // Stop the process (this removes from ACTIVE_PROCESSES and cleans up)
        stop(task_id, &db, app);

        // Clean up attachments copied to working dir
        let attach_dir = Path::new(&working_dir).join(".claude-attachments");
        if attach_dir.exists() {
            std::fs::remove_dir_all(&attach_dir).ok();
        }

        // Only retry if task is still in_progress (not manually moved by user)
        let current_status = task
            .as_ref()
            .and_then(|t| t.status.as_deref())
            .unwrap_or("");
        if current_status == TaskStatus::InProgress.as_str() {
            crate::services::queue::handle_task_failure(&db, app, project_id, task_id);
        }
        crate::services::webhook::fire(
            project_id,
            "task_timeout",
            &format!("Task timed out: {}", title),
            serde_json::json!({"taskId": task_id, "title": title}),
        );
    }
}

/// Cleanup all process tracking state. Called on app shutdown.
pub fn cleanup_all() {
    ACTIVE_PROCESSES.lock().clear();
    STARTING_TASKS.lock().clear();
    TASK_WORKTREES.lock().clear();
    EVENT_CTX.task_usage.lock().clear();
    EVENT_CTX.active_tool_calls.lock().clear();
}

/// Ends a process by pid, whatever the platform.
///
/// `pub(crate)` because `services::agent_watch` reaps tails left by a previous run
/// the same way; one cross-platform kill is better than two.
pub(crate) fn kill_process(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        if let Err(e) = std::process::Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            log::warn!("Failed to kill process {}: {}", pid, e);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
}

/// Sanitize a branch name to only allow safe git ref characters.
/// Permits alphanumeric, dash, underscore, slash, and dot.
pub(crate) fn sanitize_branch_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == '/' || *c == '.')
        .collect::<String>()
}

pub(crate) fn generate_branch_slug(title: &str) -> String {
    title
        .to_lowercase()
        .replace(['ç', 'Ç'], "c")
        .replace(['ğ', 'Ğ'], "g")
        .replace(['ı', 'İ'], "i")
        .replace(['ö', 'Ö'], "o")
        .replace(['ş', 'Ş'], "s")
        .replace(['ü', 'Ü'], "u")
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '-')
        .collect::<String>()
        .trim()
        .replace(char::is_whitespace, "-")
        .replace("--", "-")
        .trim_matches('-')
        .to_string()
        .chars()
        .take(40)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

/// Resolve the effective working directory for a task.
/// If auto_branch is enabled, creates a git worktree for isolation.
/// Returns (effective_working_dir, Option<branch_name>).
/// The branch a task's worktree should start from.
///
/// Its group's trunk when it has one, the project's base branch otherwise. Kept as
/// its own function so the choice is stated in one place rather than inline in a
/// hundred-line worktree routine.
fn resolve_task_base(trunk: Option<&str>, project_base: &str) -> String {
    trunk.unwrap_or(project_base).to_string()
}

/// The worktree a task already has, if it still exists on disk.
///
/// Checks `TASK_WORKTREES` first and the conventional path second. The map only
/// knows about worktrees created since the process started, so it is empty after
/// a restart — and a task blocked overnight is answered in a different process
/// from the one that created its worktree.
fn existing_task_worktree(task_id: i64, working_dir: &str) -> Option<String> {
    let conventional = Path::new(working_dir)
        .join(".worktrees")
        .join(format!("task-{}", task_id));
    if conventional.exists() {
        let dir = conventional.to_string_lossy().to_string();
        // Re-register it so cleanup can find it later in this process.
        let mut tracked = TASK_WORKTREES.lock();
        let paths = tracked.entry(task_id).or_default();
        if !paths.contains(&dir) {
            paths.push(dir.clone());
        }
        return Some(dir);
    }
    None
}

/// Where a resumed agent should run.
///
/// The task's existing worktree when it still has one, otherwise the project's
/// working directory. Never creates and never removes: a resume exists to
/// continue work that is already there, and `ensure_task_worktree` would delete
/// the worktree to build a clean one.
pub(crate) fn resolve_resume_dir(task_id: i64, working_dir: &str) -> String {
    if let Some(db) = db::get_db_if_initialized() {
        if let Some((_, _, session)) = crate::db::flows::run_context_for_task(&db, task_id) {
            if let Some(path) = session
                .worktree_path
                .filter(|path| Path::new(path).exists())
            {
                return path;
            }
        }
    }
    existing_task_worktree(task_id, working_dir).unwrap_or_else(|| working_dir.to_string())
}

fn run_git(dir: &str, args: &[&str]) -> Result<String, String> {
    let output = crate::child_env::command("git")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn ensure_flow_agent_worktree(
    task: &tasks::Task,
    project: &projects::Project,
    db: &DbPool,
) -> Result<(String, Option<String>), String> {
    let (run, _, session) =
        crate::db::flows::run_context_for_task(db, task.id).ok_or("Flow run context not found")?;
    let group = crate::db::task_groups::get(db, run.group_id).ok_or("Flow task group not found")?;
    let worktree = session
        .worktree_path
        .ok_or("Flow agent worktree path not recorded")?;
    let root = project.working_dir.as_str();
    run_git(root, &["rev-parse", "--is-inside-work-tree"])?;
    if let Some(parent) = Path::new(&worktree).parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if !Path::new(&worktree).exists() {
        run_git(
            root,
            &[
                "worktree",
                "add",
                "--detach",
                &worktree,
                &group.trunk_branch,
            ],
        )?;
    }
    let dirty = run_git(&worktree, &["status", "--porcelain"])?;
    if !dirty.is_empty() {
        let label = format!("claude-board flow run {} agent recovery", run.id);
        run_git(&worktree, &["stash", "push", "-u", "-m", &label])?;
        tasks::add_log(
            db,
            task.id,
            "Recovered a dirty shared agent worktree by stashing its changes.",
            "system",
            None,
        );
    }
    let _ = run_git(&worktree, &["checkout", "--detach", "--quiet"]);
    let slug = generate_branch_slug(&task.title);
    let branch = sanitize_branch_name(&task.branch_name.clone().unwrap_or_else(|| {
        format!(
            "{}/task-{}-{}",
            task.task_type.as_deref().unwrap_or("feature"),
            task.id,
            if slug.is_empty() {
                format!("task-{}", task.id)
            } else {
                slug
            }
        )
    }));
    if branch_ref_exists(&branch, root) {
        run_git(&worktree, &["checkout", "--quiet", &branch])?;
    } else {
        run_git(&worktree, &["checkout", "-b", &branch, &group.trunk_branch])?;
    }
    tasks::update_branch(db, task.id, &branch);
    Ok((worktree, Some(branch)))
}

fn park_flow_agent_worktree(task_id: i64, db: &DbPool, clear_session: bool) {
    let Some((run, node, session)) = crate::db::flows::run_context_for_task(db, task_id) else {
        return;
    };
    if let Some(path) = session
        .worktree_path
        .as_deref()
        .filter(|path| Path::new(path).exists())
    {
        if let Err(error) = run_git(path, &["checkout", "--detach", "--quiet"]) {
            log::warn!("could not park flow agent worktree for task {task_id}: {error}");
        }
    }
    if clear_session {
        let _ = crate::db::flows::clear_agent_session(db, run.id, node.agent_id);
    } else if let Some(task_session) =
        tasks::get_by_id(db, task_id).and_then(|task| task.claude_session_id)
    {
        let _ = crate::db::flows::update_agent_session(
            db,
            run.id,
            node.agent_id,
            Some(&task_session),
            Some(task_id),
        );
    }
}

/// Why a task is being picked up again.
#[derive(Clone, Copy, Debug)]
pub enum Resume<'a> {
    /// The answer to the question the agent stopped to ask.
    Answer(&'a str),
    /// A conversation about the approach, from "chat about this". Redirects the
    /// work rather than answering a question, and never counts as a revision.
    Discussion(&'a str),
}

impl Resume<'_> {
    fn text(&self) -> &str {
        match self {
            Self::Answer(t) | Self::Discussion(t) => t,
        }
    }
}

/// The prompt a resumed agent gets: what changed, then the task as first given.
///
/// What changed goes first and the original follows, because a resumed session may
/// have lost the thread and a fresh one never had it — either way the agent needs
/// the new information before it re-reads the task.
pub(crate) fn build_resume_prompt(resume: Resume, original: &str) -> String {
    let lead = match resume {
        Resume::Answer(answer) => format!(
            "You asked a question and stopped. The user has answered:\n\n{}\n\n\
             Continue the task using that answer.",
            answer.trim()
        ),
        Resume::Discussion(thread) => format!(
            "You and the user have been discussing how to approach this task:\n\n{}\n\n\
             Continue the task along the lines you agreed. Where the discussion \
             changes what you decided earlier, follow the discussion.",
            thread.trim()
        ),
    };
    format!(
        "{}\n\n\
         Your earlier work is still in this working directory — do not start over, \
         and do not revert anything.\n\n\
         ---\n\n\
         {}",
        lead, original
    )
}

fn ensure_task_worktree(
    task: &tasks::Task,
    working_dir: &str,
    project: &projects::Project,
    db: &DbPool,
) -> Result<(String, Option<String>), String> {
    if project.auto_branch.unwrap_or(1) == 0 {
        return Ok((working_dir.to_string(), None));
    }

    let git_hidden = |args: &[&str], dir: &str| -> std::io::Result<std::process::Output> {
        let mut c = crate::child_env::command("git");
        c.args(args)
            .current_dir(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        c.creation_flags(CREATE_NO_WINDOW);
        c.output()
    };

    let git_ok = |args: &[&str], dir: &str| -> bool {
        git_hidden(args, dir)
            .map(|o| o.status.success())
            .unwrap_or(false)
    };

    // Check if we're in a git repo
    if !git_ok(&["rev-parse", "--is-inside-work-tree"], working_dir) {
        return Err(format!(
            "task repository is not a Git work tree: {working_dir}"
        ));
    }

    let is_revision = task.revision_count.unwrap_or(0) > 0;
    let slug = generate_branch_slug(&task.title);
    let slug = if slug.is_empty() {
        format!("task-{}", task.id)
    } else {
        slug
    };
    let branch_name = sanitize_branch_name(&task.branch_name.clone().unwrap_or_else(|| {
        format!(
            "{}/task-{}-{}",
            task.task_type.as_deref().unwrap_or("feature"),
            task.id,
            slug
        )
    }));
    // A grouped task starts from its group's trunk, which already carries every
    // dependency that has landed. Branching from the base instead is what left a
    // dependent task unable to see the work it was told it depends on, and had the
    // agent hunting for sibling branches and merging them by hand.
    //
    // A stopped run counts. Starting one of its members by hand should still put the
    // task on the trunk holding the run's work; the base branch has none of it.
    let trunk = crate::db::task_groups::trunk_for_task(db, task.id)
        .filter(|branch| git_ok(&["rev-parse", "--verify", "--quiet", branch], working_dir));
    let base = resolve_task_base(
        trunk.as_deref(),
        project.pr_base_branch.as_deref().unwrap_or("main"),
    );
    let base = base.as_str();

    // For revisions, reuse existing worktree.
    //
    // The filesystem is consulted when the in-memory map comes up empty, which is
    // what happens after a restart: TASK_WORKTREES is only populated by worktrees
    // this process created. Without the fallback a revision requested after a
    // restart drops through to the branch below, which removes the worktree —
    // taking any uncommitted work with it.
    if is_revision {
        if let Some(wt_dir) = existing_task_worktree(task.id, working_dir) {
            tasks::update_branch(db, task.id, &branch_name);
            return Ok((wt_dir, Some(branch_name)));
        }
    }

    // Worktree directory: .worktrees/task-{id} relative to repo root
    let worktree_dir = Path::new(working_dir)
        .join(".worktrees")
        .join(format!("task-{}", task.id));
    let worktree_str = worktree_dir.to_string_lossy().to_string();

    // If worktree already exists (e.g. from a previous failed run), remove it first
    if worktree_dir.exists() {
        let _ = git_hidden(
            &["worktree", "remove", "--force", &worktree_str],
            working_dir,
        );
        // Fallback: remove directory manually if git worktree remove failed
        if worktree_dir.exists() {
            std::fs::remove_dir_all(&worktree_dir).ok();
        }
        // Prune stale worktree references
        let _ = git_hidden(&["worktree", "prune"], working_dir);
    }

    // Ensure .worktrees directory exists and is git-ignored
    let worktrees_parent = Path::new(working_dir).join(".worktrees");
    if !worktrees_parent.exists() {
        std::fs::create_dir_all(&worktrees_parent).ok();
        // Add .worktrees to .git/info/exclude so it doesn't show as untracked
        let exclude_file = Path::new(working_dir)
            .join(".git")
            .join("info")
            .join("exclude");
        if let Ok(content) = std::fs::read_to_string(&exclude_file) {
            if !content.contains(".worktrees") {
                let mut new_content = content.trim_end().to_string();
                new_content.push_str("\n.worktrees\n");
                std::fs::write(&exclude_file, new_content).ok();
            }
        }
    }

    // Create worktree with branch
    let branch_exists = git_ok(&["rev-parse", "--verify", &branch_name], working_dir);
    let created = if branch_exists {
        // Branch exists — create worktree checking out that branch
        git_ok(
            &["worktree", "add", &worktree_str, &branch_name],
            working_dir,
        )
    } else {
        // New branch — create worktree with new branch from base
        git_ok(
            &["worktree", "add", "-b", &branch_name, &worktree_str, base],
            working_dir,
        ) || git_ok(
            &["worktree", "add", "-b", &branch_name, &worktree_str],
            working_dir,
        )
    };

    if created {
        let mut tracked = TASK_WORKTREES.lock();
        let paths = tracked.entry(task.id).or_default();
        if !paths.contains(&worktree_str) {
            paths.push(worktree_str.clone());
        }
        drop(tracked);
        tasks::update_branch(db, task.id, &branch_name);
        log::info!(
            "Created worktree for task {} at {} (branch: {})",
            task.id,
            worktree_str,
            branch_name
        );
        let _ = crate::db::git_resources::upsert(
            db,
            task.project_id,
            task.primary_root_id,
            Some(task.id),
            crate::db::task_groups::for_task(db, task.id).map(|group| group.id),
            "task",
            &branch_name,
            base,
            Some(&worktree_str),
            "active",
            None,
        );
        Ok((worktree_str, Some(branch_name)))
    } else {
        let message = format!(
            "could not create isolated worktree for task {} on branch {} from {}",
            task.id, branch_name, base
        );
        let _ = crate::db::git_resources::upsert(
            db,
            task.project_id,
            task.primary_root_id,
            Some(task.id),
            crate::db::task_groups::for_task(db, task.id).map(|group| group.id),
            "task",
            &branch_name,
            base,
            Some(&worktree_str),
            "failed",
            Some(&message),
        );
        Err(message)
    }
}

/// Provision every repository owned by one logical task. The first worktree is
/// the process working directory; the rest are passed to the provider as additional
/// writable directories.
fn ensure_task_change_set(
    task: &tasks::Task,
    project: &projects::Project,
    db: &DbPool,
) -> Result<(String, Vec<String>, Option<String>), String> {
    let mut roots = crate::db::workspaces::task_target_roots(db, task.id);
    if roots.is_empty() {
        roots.push(crate::db::workspaces::WorkspaceRoot {
            id: task.primary_root_id.unwrap_or(0),
            project_id: task.project_id,
            path: project.working_dir.clone(),
            label: "Primary".into(),
            is_primary: true,
            access_mode: "write".into(),
            sort_order: 0,
            max_concurrent: 0,
        });
    }

    let mut dirs = Vec::new();
    let mut branch = task.branch_name.clone();
    for root in roots {
        let mut unit_task = task.clone();
        unit_task.primary_root_id = (root.id > 0).then_some(root.id);
        unit_task.branch_name = branch.clone();
        match ensure_task_worktree(&unit_task, &root.path, project, db) {
            Ok((dir, created_branch)) => {
                branch = branch.or(created_branch);
                dirs.push(dir);
            }
            Err(error) => {
                cleanup_task_worktree(task.id, &project.working_dir);
                return Err(format!("{}: {}", root.label, error));
            }
        }
    }
    let primary = dirs
        .first()
        .cloned()
        .ok_or("task has no writable repository")?;
    Ok((primary, dirs.into_iter().skip(1).collect(), branch))
}

fn resolve_task_change_set(
    task: &tasks::Task,
    project: &projects::Project,
    db: &DbPool,
) -> (String, Vec<String>) {
    let roots = crate::db::workspaces::task_target_roots(db, task.id);
    if roots.is_empty() {
        return (resolve_resume_dir(task.id, &project.working_dir), vec![]);
    }
    let dirs: Vec<String> = roots
        .into_iter()
        .map(|root| resolve_resume_dir(task.id, &root.path))
        .collect();
    (
        dirs.first()
            .cloned()
            .unwrap_or_else(|| project.working_dir.clone()),
        dirs.into_iter().skip(1).collect(),
    )
}

/// Remove worktree for a task and clean up tracking state.
fn cleanup_task_worktree(task_id: i64, working_dir: &str) {
    let mut worktrees = TASK_WORKTREES.lock().remove(&task_id).unwrap_or_default();
    if worktrees.is_empty() {
        worktrees.push(
            Path::new(working_dir)
                .join(".worktrees")
                .join(format!("task-{}", task_id))
                .to_string_lossy()
                .to_string(),
        );
    }
    for wt in worktrees {
        let wt_path = Path::new(&wt);
        let repo_dir = wt_path
            .parent()
            .and_then(Path::parent)
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_else(|| working_dir.to_string());
        if wt_path.exists() {
            let mut cmd = crate::child_env::command("git");
            cmd.args(["worktree", "remove", "--force", &wt])
                .current_dir(&repo_dir)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(target_os = "windows")]
            cmd.creation_flags(CREATE_NO_WINDOW);
            cmd.output().ok();

            // Fallback manual removal
            if wt_path.exists() {
                std::fs::remove_dir_all(wt_path).ok();
            }
        }
        // Prune stale worktree references
        let mut prune = crate::child_env::command("git");
        prune
            .args(["worktree", "prune"])
            .current_dir(&repo_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        prune.creation_flags(CREATE_NO_WINDOW);
        prune.output().ok();

        log::info!("Cleaned up worktree for task {} at {}", task_id, wt);
        if let Some(db) = db::get_db_if_initialized() {
            for resource in crate::db::git_resources::for_task_all(&db, task_id) {
                if resource.worktree_path.as_deref() == Some(wt.as_str()) {
                    crate::db::git_resources::set_status(&db, resource.id, "removed", None);
                }
            }
        }
    }
}

pub fn cleanup_task_worktrees(task_id: i64, working_dir: &str) {
    cleanup_task_worktree(task_id, working_dir);
}

/// Get the worktree directory for a task, if one exists.
pub fn get_task_worktree(task_id: i64) -> Option<String> {
    TASK_WORKTREES
        .lock()
        .get(&task_id)
        .and_then(|paths| paths.first().cloned())
}

fn scan_git_info(working_dir: &str, task_id: i64, db: &DbPool) {
    let exec = |args: &[&str]| -> Option<String> {
        let mut cmd = crate::child_env::command("git");
        cmd.args(args)
            .current_dir(working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };

    let log_output = exec(&[
        "log",
        "--oneline",
        "-10",
        "--no-merges",
        // %aI, not %ai: %ai emits "2026-08-06 12:36:47 +0800", which the
        // WebKit engine Tauri uses on macOS refuses to parse, so the commit
        // list rendered every date as "Invalid Date". %aI is strict ISO 8601.
        "--format=%H|%h|%s|%an|%aI",
    ])
    .unwrap_or_default();
    let commits: Vec<serde_json::Value> = log_output
        .lines()
        .filter(|l| !l.is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.splitn(5, '|').collect();
            serde_json::json!({
                "hash": parts.first().unwrap_or(&""),
                "short": parts.get(1).unwrap_or(&""),
                "message": parts.get(2).unwrap_or(&""),
                "author": parts.get(3).unwrap_or(&""),
                "date": parts.get(4).unwrap_or(&""),
            })
        })
        .collect();

    let diff_stat = exec(&["diff", "--stat", "HEAD~1..HEAD"]);
    let pr_url = exec(&["branch", "--show-current"]).and_then(|branch| {
        if branch == "main" || branch == "master" {
            return None;
        }
        exec(&["gh", "pr", "view", &branch, "--json", "url", "--jq", ".url"])
            .filter(|u| u.starts_with("http"))
    });

    let commits_json = serde_json::to_string(&commits).unwrap_or_else(|_| "[]".into());
    tasks::update_git_info(
        db,
        task_id,
        &commits_json,
        pr_url.as_deref(),
        diff_stat.as_deref(),
    );
}

/// True when every commit on `branch` is already reachable from `base`.
///
/// Deleting a task branch destroys its commits unless they survive somewhere
/// else, and `git branch -D` will do that without asking. Anything short of a
/// clean yes — a base branch that does not exist, a repo git cannot read, git
/// missing entirely — answers false, so the branch is kept.
///
/// `base` is resolved locally. A branch merged only on the remote reads as
/// unmerged here, which errs toward keeping a branch that is safe to delete
/// rather than deleting one that is not.
fn branch_is_merged_into(branch: &str, base: &str, working_dir: &str) -> bool {
    let mut cmd = crate::child_env::command("git");
    cmd.args(["merge-base", "--is-ancestor", branch, base])
        .current_dir(working_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

/// Whether a local branch of this name still exists.
///
/// Named to avoid confusion with the test helper of the same idea: this one takes the
/// branch first and works from a path string, like its neighbours here.
fn branch_ref_exists(branch: &str, working_dir: &str) -> bool {
    let mut cmd = crate::child_env::command("git");
    cmd.args([
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/heads/{}", branch),
    ])
    .current_dir(working_dir)
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

/// Why a merge into the base branch could not be attempted or did not finish.
#[derive(Debug, PartialEq, Eq)]
pub enum MergeRefusal {
    /// Uncommitted changes in the working directory. Merging would either fail
    /// halfway or sweep the user's edits into a merge commit.
    DirtyWorkingTree,
    /// The checkout could not be moved to the base branch.
    CannotCheckoutBase,
    /// The merge produced conflicts and was aborted.
    Conflict,
    /// There is no branch of that name to merge. Reporting this as a conflict sent
    /// people off to resolve one that did not exist.
    UnknownBranch,
}

impl MergeRefusal {
    pub(crate) fn reason(&self) -> &'static str {
        match self {
            Self::DirtyWorkingTree => "the working directory has uncommitted changes",
            Self::CannotCheckoutBase => "the base branch could not be checked out",
            Self::Conflict => "the merge conflicted and was rolled back",
            Self::UnknownBranch => "there is no branch of that name",
        }
    }
}

/// What `cleanup_task_branch` did, so the caller can tell the user about it.
#[derive(Debug, PartialEq, Eq)]
pub enum BranchCleanup {
    /// Nothing to do: branching disabled, a PR may still need the branch, no
    /// branch recorded, or the branch *is* the base branch.
    Skipped,
    /// Branch deleted. Its commits are reachable from the base branch.
    Deleted,
    /// Merged into the base branch and then deleted.
    Merged { branch: String, base: String },
    /// Branch kept: deleting it would have destroyed the only copy of its commits.
    KeptUnmerged { branch: String, base: String },
    /// Merge was requested but refused; the branch is kept and still holds the work.
    KeptMergeRefused {
        branch: String,
        base: String,
        refusal: MergeRefusal,
    },
    /// A group finished and its trunk was kept on purpose, because Auto Merge is off.
    /// Every member's work is on the trunk, waiting to be merged by hand.
    KeptGroupTrunk { trunk: String, base: String },
    /// A resolve task's branch was refused the trunk because the resolution does not
    /// contain the work the run is missing. The branch is kept — quarantined where it
    /// can be read or deleted — and the trunk is untouched.
    ///
    /// Distinct from [`Self::KeptMergeRefused`], which means git would not merge. Here
    /// git was never asked: the resolution failed the check that comes first.
    KeptResolutionRejected {
        branch: String,
        base: String,
        missing: Vec<String>,
    },
}

/// True when the working directory has no uncommitted changes.
/// Whether the working tree has changes to *tracked* files.
///
/// Untracked files are not counted. They cannot be absorbed by a merge — nothing
/// stages them — and where one genuinely is in the way, git refuses on its own and
/// that refusal keeps the branch. Counting them meant a single stray file disabled
/// every merge in the repository, and on macOS Finder leaves a `.DS_Store` in any
/// directory it displays, so browsing to a project silently stopped its work from
/// ever landing.
fn working_tree_is_clean(working_dir: &str) -> bool {
    let mut cmd = crate::child_env::command("git");
    cmd.args(["status", "--porcelain", "--untracked-files=no"])
        .current_dir(working_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output()
        .map(|o| o.status.success() && o.stdout.iter().all(|b| b.is_ascii_whitespace()))
        .unwrap_or(false)
}

fn current_branch(working_dir: &str) -> Option<String> {
    let mut cmd = crate::child_env::command("git");
    cmd.args(["branch", "--show-current"])
        .current_dir(working_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|b| !b.is_empty())
}

/// Merge `branch` into `base` in the project's own checkout.
///
/// Done here rather than in a scratch worktree because git refuses to check out
/// a branch that is already checked out elsewhere, and `base` usually is. The
/// checkout is moved to `base` only when it is not already there and is restored
/// afterwards, so the branch the user left selected survives the round trip.
///
/// Refuses rather than forces: a dirty working directory or a conflict leaves
/// the repository exactly as it was, and the task branch keeps the work.
/// The lock for one repository, created on first use.
///
/// Keyed by the path string the caller passes. Every call site takes it from
/// `project.working_dir`, so the same repository is always named the same way.
fn repo_lock(working_dir: &str) -> std::sync::Arc<Mutex<()>> {
    REPO_LOCKS
        .lock()
        .entry(working_dir.to_string())
        .or_default()
        .clone()
}

fn merge_task_branch(branch: &str, base: &str, working_dir: &str) -> Result<(), MergeRefusal> {
    // Merging checks the base branch out in the shared working tree, so two tasks
    // finishing at once would interleave: the second reads the branch the first
    // temporarily checked out, decides it needs no switch, and merges onto whatever
    // the first restores. That silently lands an unapproved branch on the base.
    // A group makes it likely rather than theoretical — a wave of prerequisites all
    // merge onto the same trunk, and every grouped task merges whatever auto-merge
    // says.
    let lock = repo_lock(working_dir);
    let _guard = lock.lock();

    // Without this, `git merge <gone>` fails and every failure below is reported as a
    // conflict — sending the user to resolve one that does not exist.
    if !branch_ref_exists(branch, working_dir) {
        return Err(MergeRefusal::UnknownBranch);
    }

    let git = |args: &[&str]| -> bool {
        let mut cmd = crate::child_env::command("git");
        cmd.args(args)
            .current_dir(working_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.output().map(|o| o.status.success()).unwrap_or(false)
    };

    // Checked before touching anything: a merge over uncommitted work either
    // aborts partway or absorbs edits that were never meant to be committed.
    if !working_tree_is_clean(working_dir) {
        return Err(MergeRefusal::DirtyWorkingTree);
    }

    let started_on = current_branch(working_dir);
    let switched = started_on.as_deref() != Some(base);
    if switched && !git(&["checkout", "--quiet", base]) {
        return Err(MergeRefusal::CannotCheckoutBase);
    }

    // --no-ff keeps each task's work identifiable as a unit in the history
    // rather than collapsing it into a straight line.
    let merged = git(&["merge", "--no-ff", "--no-edit", branch]);
    if !merged {
        git(&["merge", "--abort"]);
    }

    if switched {
        if let Some(original) = started_on {
            git(&["checkout", "--quiet", &original]);
        }
    }

    if merged {
        Ok(())
    } else {
        Err(MergeRefusal::Conflict)
    }
}

/// Rebase a task branch onto `base`, then fast-forward `base` to it.
///
/// The feature branch is checked out only in an isolated worktree. The shared
/// checkout is used solely for the final fast-forward and is restored afterwards.
pub fn rebase_branch_into_base(
    task_id: i64,
    branch: &str,
    base: &str,
    working_dir: &str,
    known_worktree: Option<&str>,
) -> Result<(), String> {
    let lock = repo_lock(working_dir);
    let _guard = lock.lock();
    if !branch_ref_exists(branch, working_dir) {
        return Err(format!("branch {branch} does not exist"));
    }
    if !working_tree_is_clean(working_dir) {
        return Err("the repository checkout has uncommitted changes".into());
    }

    let temp = Path::new(working_dir)
        .join(".worktrees")
        .join(format!("integrate-task-{task_id}"));
    let existing = known_worktree.filter(|path| Path::new(path).exists());
    let worktree = existing
        .map(str::to_string)
        .unwrap_or_else(|| temp.to_string_lossy().to_string());
    let created_temp = existing.is_none();
    let git_in = |dir: &str, args: &[&str]| -> Result<(), String> {
        let output = crate::child_env::command("git")
            .args(args)
            .current_dir(dir)
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    };

    if created_temp {
        std::fs::create_dir_all(temp.parent().unwrap()).map_err(|e| e.to_string())?;
        git_in(working_dir, &["worktree", "add", &worktree, branch])?;
    }
    if !working_tree_is_clean(&worktree) {
        if created_temp {
            let _ = git_in(working_dir, &["worktree", "remove", "--force", &worktree]);
        }
        return Err("the task worktree has uncommitted changes".into());
    }
    if let Err(error) = git_in(&worktree, &["rebase", base]) {
        let _ = git_in(&worktree, &["rebase", "--abort"]);
        if created_temp {
            let _ = git_in(working_dir, &["worktree", "remove", "--force", &worktree]);
        }
        return Err(format!("rebase stopped: {error}"));
    }

    let started_on = current_branch(working_dir);
    if started_on.as_deref() != Some(base) {
        if let Err(error) = git_in(working_dir, &["checkout", "--quiet", base]) {
            if created_temp {
                let _ = git_in(working_dir, &["worktree", "remove", "--force", &worktree]);
            }
            return Err(format!("could not check out {base}: {error}"));
        }
    }
    let landed = git_in(working_dir, &["merge", "--ff-only", branch]);
    if let Some(original) = started_on.filter(|original| original != base) {
        let _ = git_in(working_dir, &["checkout", "--quiet", &original]);
    }
    if created_temp {
        let _ = git_in(working_dir, &["worktree", "remove", "--force", &worktree]);
    }
    landed
}

/// Read-only validation used to guarantee a task-level batch refuses before any
/// repository is changed when one of its units is not ready to integrate.
pub fn preflight_rebase_branch(
    branch: &str,
    base: &str,
    working_dir: &str,
    known_worktree: Option<&str>,
) -> Result<(), String> {
    if branch == base {
        return Err("branch is already the base branch".into());
    }
    if !branch_ref_exists(branch, working_dir) {
        return Err(format!("branch {branch} does not exist"));
    }
    if !branch_ref_exists(base, working_dir) {
        return Err(format!("base branch {base} does not exist"));
    }
    if !working_tree_is_clean(working_dir) {
        return Err("repository checkout has uncommitted changes".into());
    }
    if let Some(worktree) = known_worktree.filter(|path| Path::new(path).exists()) {
        if !working_tree_is_clean(worktree) {
            return Err("task worktree has uncommitted changes".into());
        }
    }
    Ok(())
}

/// Land a group's trunk on its base branch, if the task that just finished was the
/// one the group exists to deliver and every member has been approved.
///
/// Returns `None` when there is nothing to do — the task is not a group target, or
/// members remain. The result is a [`BranchCleanup`] so the caller can pass it to
/// [`report_branch_cleanup`] and have the landing show up in the task's log.
///
/// Members must all be `done` rather than merely finished running. Their work is
/// already on the trunk by then, so landing early would move a sibling's unapproved
/// changes onto the base branch.
pub fn finish_group_if_complete(
    db: &DbPool,
    task_id: i64,
    working_dir: &str,
    project: &projects::Project,
) -> Option<BranchCleanup> {
    let group = crate::db::task_groups::for_task(db, task_id)?;
    if group.target_task_id != task_id {
        // A prerequisite finishing leaves its work on the trunk and nothing else.
        return None;
    }
    let members = crate::db::task_groups::members(db, group.id);
    let all_done = members.iter().all(|id| {
        tasks::get_by_id(db, *id)
            .and_then(|t| t.status)
            .map(|s| matches!(s.as_str(), "done" | "skipped"))
            .unwrap_or(false)
    });
    if !all_done {
        return None;
    }

    let base = if group.base_branch.is_empty() {
        project
            .pr_base_branch
            .as_deref()
            .unwrap_or("main")
            .to_string()
    } else {
        group.base_branch.clone()
    };
    // Moving the project's base branch is the decision Auto Merge governs, and a
    // group does not get to override it. Merging each member onto the trunk is a
    // different question with a different answer — the chain cannot function without
    // it — so that stays unconditional and only this last step is a setting.
    let outcome = if project.auto_merge.unwrap_or(0) == 1 {
        land_trunk(working_dir, &group.trunk_branch, &base)
    } else {
        BranchCleanup::KeptGroupTrunk {
            trunk: group.trunk_branch.clone(),
            base: base.clone(),
        }
    };

    // finish() rather than set_status(): it releases the members too. The trunk is
    // gone on success, and when it survives — refused, or kept because Auto Merge is
    // off — leaving the tasks claimed by this group would refuse to ever run them in
    // another chain.
    let status = match &outcome {
        BranchCleanup::Merged { .. } | BranchCleanup::KeptGroupTrunk { .. } => {
            crate::db::task_groups::STATUS_COMPLETED
        }
        _ => crate::db::task_groups::STATUS_FAILED,
    };
    if let Err(e) = crate::db::task_groups::finish(db, group.id, status) {
        log::error!("could not close group {}: {}", group.id, e);
    }
    crate::services::flows::finalize_run_for_group(db, group.id, status);
    if let Some(resource) = crate::db::git_resources::for_group(db, group.id) {
        let resource_status = match &outcome {
            BranchCleanup::Merged { .. } => "merged",
            BranchCleanup::KeptGroupTrunk { .. } => "ready",
            _ => "failed",
        };
        crate::db::git_resources::set_status(db, resource.id, resource_status, None);
    }
    Some(outcome)
}

/// What a resume attempt found.
#[derive(Debug)]
pub enum RunResumeOutcome {
    /// Every member's committed work is on the trunk. The run can carry on.
    Ready { merged: Vec<String> },
    /// A branch still cannot be merged, so the run stays stopped.
    StillRefused {
        branch: String,
        refusal: MergeRefusal,
    },
}

/// Put every member's committed work on the trunk, so a stopped run can carry on.
///
/// A member already on the trunk is skipped rather than merged again: the usual way
/// out of a stopped run is the user merging by hand, and reporting that as work this
/// call performed would claim something it did not do.
///
/// Stops at the first branch that still cannot merge. Carrying on past it would start
/// the rest of the run against work that is still not there, which is the whole thing
/// stopping the run prevented.
pub fn remerge_stopped_members(
    db: &DbPool,
    group: &crate::db::task_groups::TaskGroup,
    working_dir: &str,
) -> RunResumeOutcome {
    let mut merged = Vec::new();
    for id in crate::db::task_groups::members(db, group.id) {
        let Some(task) = tasks::get_by_id(db, id) else {
            continue;
        };
        let Some(branch) = task.branch_name.as_deref().filter(|b| !b.is_empty()) else {
            continue;
        };
        if branch == group.trunk_branch {
            continue;
        }
        // A member that merged successfully had its branch deleted afterwards, which
        // is the normal end state for one that worked. `merge-base --is-ancestor`
        // cannot answer for a ref that no longer resolves, so without this check the
        // resume tried to merge it and failed — every time, for every member that had
        // already done its job.
        if !branch_ref_exists(branch, working_dir) {
            continue;
        }
        if branch_is_merged_into(branch, &group.trunk_branch, working_dir) {
            continue;
        }
        match merge_task_branch(branch, &group.trunk_branch, working_dir) {
            Ok(()) => {
                log::info!(
                    "Resuming run {}: merged {} into {}",
                    group.id,
                    branch,
                    group.trunk_branch
                );
                merged.push(branch.to_string());
            }
            Err(refusal) => {
                return RunResumeOutcome::StillRefused {
                    branch: branch.to_string(),
                    refusal,
                }
            }
        }
    }
    RunResumeOutcome::Ready { merged }
}

/// The member branches a stopped run is still missing from its trunk.
///
/// The debt a resolution is created for, gated on, and resumed against. A branch is
/// counted when its member is `done`, the branch still exists, it is not the trunk
/// itself, and its commits are not already reachable from the trunk — the same three
/// ref checks [`remerge_stopped_members`] skips on, so "resolved" and "Carry on would
/// find nothing to merge" are one fact.
///
/// Two filters beyond those checks, each load-bearing:
///
/// - **`done` only.** An in-flight member's branch also exists unmerged, but nothing
///   has refused it: its merge is attempted at `done` and not before. Handing it to a
///   resolution would land half-finished, unreviewed work on the trunk.
/// - **Never the group's own resolve task.** At verification time the resolve task is
///   `done` and its branch is, correctly, not yet on the trunk. Counting it would make
///   every resolution list itself as debt, and no resolution could ever verify.
pub fn unresolved_member_branches(
    db: &DbPool,
    group: &crate::db::task_groups::TaskGroup,
    working_dir: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for id in crate::db::task_groups::members(db, group.id) {
        if group.resolve_task_id == Some(id) {
            continue;
        }
        let Some(task) = tasks::get_by_id(db, id) else {
            continue;
        };
        if task.status.as_deref() != Some("done") {
            continue;
        }
        let Some(branch) = task.branch_name.as_deref().filter(|b| !b.is_empty()) else {
            continue;
        };
        if branch == group.trunk_branch {
            continue;
        }
        if !branch_ref_exists(branch, working_dir) {
            continue;
        }
        if branch_is_merged_into(branch, &group.trunk_branch, working_dir) {
            continue;
        }
        out.push(branch.to_string());
    }
    out
}

/// Take a stopped run off hold and start what is ready.
///
/// Shared by the panel's Carry on button and the automatic resume after a verified
/// resolution, so the two cannot drift into meaning different things. Merges whatever
/// is still missing from the trunk first; if anything still cannot merge, the run
/// stays stopped and nothing else here happens — carrying on into the same refusal
/// would start the rest of the chain against work that is still not there.
///
/// `app: None` sets the state and writes the activity row but starts nothing and
/// emits nothing, which is what makes the transition testable.
pub fn carry_run_on(
    db: &DbPool,
    app: Option<&AppHandle>,
    group: &crate::db::task_groups::TaskGroup,
    project: &projects::Project,
    anchor_task_id: i64,
) -> RunResumeOutcome {
    let working_dir = project.working_dir.as_str();
    let outcome = remerge_stopped_members(db, group, working_dir);
    let RunResumeOutcome::Ready { merged } = outcome else {
        return outcome;
    };

    if let Err(e) =
        crate::db::task_groups::set_status(db, group.id, crate::db::task_groups::STATUS_ACTIVE)
    {
        log::error!("could not resume group {}: {}", group.id, e);
    }
    // Before the remaining members start, so a branch this sweep considers cannot be
    // one a starting task has just cut.
    delete_landed_member_branches(db, group, project);
    if let Some(app) = app {
        crate::services::queue::start_group_members(db, app, group.project_id, group.id);
    }
    activity::add(
        db,
        group.project_id,
        Some(anchor_task_id),
        "run_resumed",
        &format!("Dependency run resumed on {}", group.trunk_branch),
        None,
    );
    if let Some(app) = app {
        // The markers have to clear without a refresh, for the reason the stop emits
        // per member: the board is event-driven and every member's card is carrying a
        // run-stopped marker that is no longer true.
        for member in crate::db::task_groups::members(db, group.id) {
            emit_task_updated(db, app, member);
        }
    }
    RunResumeOutcome::Ready { merged }
}

/// Delete the member branches whose commits the trunk now holds.
///
/// A refused merge keeps its branch, because at that moment the branch is the only
/// copy of the work. Once a resolution has put those commits on the trunk the branch
/// is litter — but nothing revisits it, so it outlived the run it belonged to.
///
/// The deletion rule is the one `cleanup_task_branch_in` uses, and for the reason
/// that rule exists: a branch goes only when its commits are reachable from where
/// they need to be. `-D` rather than `-d`, because `-d` measures merged-ness against
/// whatever HEAD happens to be rather than against the trunk.
///
/// Skipped wholesale when the project manages no branches, or when Auto PR is on and
/// an open pull request may still need them.
fn delete_landed_member_branches(
    db: &DbPool,
    group: &crate::db::task_groups::TaskGroup,
    project: &projects::Project,
) -> Vec<String> {
    if project.auto_branch.unwrap_or(1) == 0 || project.auto_pr.unwrap_or(0) == 1 {
        return Vec::new();
    }
    let working_dir = project.working_dir.as_str();
    let mut deleted = Vec::new();
    for id in crate::db::task_groups::members(db, group.id) {
        let Some(task) = tasks::get_by_id(db, id) else {
            continue;
        };
        // `done` only, for the same reason the debt query filters on it: an in-flight
        // member's branch is checked out in a live worktree.
        if task.status.as_deref() != Some("done") {
            continue;
        }
        let Some(branch) = task.branch_name.as_deref().filter(|b| !b.is_empty()) else {
            continue;
        };
        if branch == group.trunk_branch || !branch_ref_exists(branch, working_dir) {
            continue;
        }
        if !branch_is_merged_into(branch, &group.trunk_branch, working_dir) {
            continue;
        }
        let mut cmd = crate::child_env::command("git");
        cmd.args(["branch", "-D", branch])
            .current_dir(working_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        if cmd.output().map(|o| o.status.success()).unwrap_or(false) {
            log::info!(
                "Deleted {} — its commits are on {}",
                branch,
                group.trunk_branch
            );
            deleted.push(branch.to_string());
            if project.auto_push.unwrap_or(0) == 1 {
                let mut push = crate::child_env::command("git");
                push.args(["push", "origin", "--delete", branch])
                    .current_dir(working_dir)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(target_os = "windows")]
                push.creation_flags(CREATE_NO_WINDOW);
                push.output().ok();
            }
        }
    }
    deleted
}

/// Carry the run on once its resolution has landed and verified.
///
/// Called for every task that finishes inside a stopped run, and does nothing unless
/// that task is the group's own resolve task. Sits strictly downstream of `done`, so
/// with `require_approval` on nothing here runs until the user has read the
/// resolution and approved it.
///
/// The condition is not the same one the gate checked. The gate asked, before the
/// merge, whether the refused work was inside the resolution; this asks, after it,
/// whether the *trunk* is whole. The trunk form is the right resume condition because
/// it also passes when the user merged something by hand mid-flight, and because it
/// is the same predicate `remerge_stopped_members` skips on — so "verified" and
/// "Carry on would find nothing to do" are one fact. Both checks exist because a
/// branch can be refused *between* them: an in-flight member finishing badly while
/// the resolution waited for review.
fn resume_after_resolve(
    db: &DbPool,
    app: Option<&AppHandle>,
    task_id: i64,
    project: &projects::Project,
    outcome: &BranchCleanup,
) {
    let working_dir = project.working_dir.as_str();
    let Some(group) = crate::db::task_groups::stopped_for_task(db, task_id) else {
        return;
    };
    if group.resolve_task_id != Some(task_id) {
        return;
    }

    if let BranchCleanup::KeptResolutionRejected {
        branch, missing, ..
    } = outcome
    {
        activity::add(
            db,
            group.project_id,
            Some(task_id),
            "resolve_rejected",
            &format!(
                "Resolution rejected: {} does not contain {}",
                branch,
                missing.join(", ")
            ),
            None,
        );
        if let Some(app) = app {
            // Nothing cleared, so every card must still say so.
            for member in crate::db::task_groups::members(db, group.id) {
                emit_task_updated(db, app, member);
            }
        }
        return;
    }

    if !matches!(outcome, BranchCleanup::Merged { .. }) {
        tasks::add_log(
            db,
            task_id,
            &format!(
                "The resolution did not reach {}, so the run is still stopped. Merge it by hand and carry on, or abandon the run.",
                group.trunk_branch
            ),
            "error",
            None,
        );
        return;
    }

    let still_missing = unresolved_member_branches(db, &group, working_dir);
    if !still_missing.is_empty() {
        tasks::add_log(
            db,
            task_id,
            &format!(
                "The resolution landed, but {} is still not on {}, so the run is still stopped.",
                still_missing.join(", "),
                group.trunk_branch
            ),
            "error",
            None,
        );
        return;
    }

    carry_run_on(db, app, &group, project, task_id);
}

/// Stop a run whose member could not put its work on the trunk.
///
/// Every task after this one was told it depends on work that is now not there, so
/// continuing would run them against a premise that is false. Their prerequisite
/// reports `done` and its commits are safe on its own branch, which is exactly why
/// this has to be said out loud: nothing else about the board looks wrong.
///
/// Returns true when a run was stopped, so the caller can skip trying to land it.
pub fn stop_group_after_failed_merge(
    db: &DbPool,
    app: Option<&AppHandle>,
    task_id: i64,
    outcome: &BranchCleanup,
) -> bool {
    let (branch, base, refusal) = match outcome {
        BranchCleanup::KeptMergeRefused {
            branch,
            base,
            refusal,
        } => (branch, base, refusal),
        _ => return false,
    };
    let Some(group) = crate::db::task_groups::for_task(db, task_id) else {
        return false;
    };
    // A refusal to merge onto the *project's* base branch is a different event: the
    // task's own work is waiting, and no chain depends on it having landed.
    if base != &group.trunk_branch {
        return false;
    }

    // set_status, not finish(): a stopped run keeps its membership. That is what the
    // board reads to mark the cards waiting on it, and what resolving it acts on.
    if let Err(e) =
        crate::db::task_groups::set_status(db, group.id, crate::db::task_groups::STATUS_STOPPED)
    {
        log::error!("could not stop group {}: {}", group.id, e);
    }

    let msg = format!(
        "This run stopped. {} could not be merged into {} because {}, so the tasks after it were not started — the work they depend on is not on {}. Nothing is lost: {} still holds its commits, and so does {}.",
        branch,
        base,
        refusal.reason(),
        base,
        branch,
        base
    );
    tasks::add_log(db, task_id, &msg, "error", None);
    if let Some(task) = tasks::get_by_id(db, task_id) {
        activity::add(
            db,
            task.project_id,
            Some(task_id),
            "run_stopped",
            &format!("Dependency run stopped: {} was not merged", branch),
            None,
        );
        if let Some(app) = app {
            // The same treatment a raised blocker gets, for the same reason: the run
            // is waiting on a person and nothing else on the board looks wrong.
            crate::services::notification::notify_run_stopped(
                app,
                &crate::services::notification::TaskNotification::new(
                    &task.title,
                    task.task_key.as_deref(),
                ),
                base,
            );
        }
    }
    if let Some(app) = app {
        app.emit(
            "task:log",
            &serde_json::json!({"taskId": task_id, "message": msg, "logType": "error"}),
        )
        .ok();
        // Every member's card carries the marker, and the board is event-driven — it
        // never polls. Without this the stop reaches the log, the activity timeline and
        // a desktop notification, and no card: the run looks untouched until something
        // else happens to refetch the list, which is exactly the "nothing else on the
        // board looks wrong" the message above warns about.
        //
        // All members, not just this one. The marker is how the other three explain why
        // they are not running, and each is the button that opens the resolution panel.
        for member in crate::db::task_groups::members(db, group.id) {
            emit_task_updated(db, app, member);
        }
    }
    log::warn!("group {} stopped: {}", group.id, msg);
    true
}

/// Merge `trunk` into `base` and delete the trunk once its commits are reachable.
fn land_trunk(working_dir: &str, trunk: &str, base: &str) -> BranchCleanup {
    match merge_task_branch(trunk, base, working_dir) {
        Ok(()) => {
            // Reachability is what makes the delete safe, exactly as for a task
            // branch. Do not shortcut it because the merge reported success.
            if branch_is_merged_into(trunk, base, working_dir) {
                let mut cmd = crate::child_env::command("git");
                cmd.args(["branch", "-D", trunk])
                    .current_dir(working_dir)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(target_os = "windows")]
                cmd.creation_flags(CREATE_NO_WINDOW);
                cmd.output().ok();
            }
            log::info!("Landed group trunk {} on {}", trunk, base);
            BranchCleanup::Merged {
                branch: trunk.to_string(),
                base: base.to_string(),
            }
        }
        Err(refusal) => {
            log::warn!(
                "Keeping group trunk {}: it could not be merged into {} ({}). Merge it by hand to land the group's work.",
                trunk,
                base,
                refusal.reason()
            );
            BranchCleanup::KeptMergeRefused {
                branch: trunk.to_string(),
                base: base.to_string(),
                refusal,
            }
        }
    }
}

/// Delete feature branch (local + remote) and worktree after task completion.
/// Skips if auto_pr is enabled (branch needed for open PR).
/// Only acts if task has a branch, the branch is not the base branch, and the
/// branch's commits are already reachable from the base branch.
///
/// Pass the result to [`report_branch_cleanup`] so a kept branch is visible in
/// the task's log rather than only in the app log file.
pub fn cleanup_task_branch(
    task: &tasks::Task,
    working_dir: &str,
    project: &projects::Project,
    db: &DbPool,
) -> BranchCleanup {
    let trunk = crate::db::task_groups::trunk_for_task(db, task.id);
    if let Some(rejected) = reject_unfaithful_resolution(db, task, working_dir, trunk.as_deref()) {
        return rejected;
    }
    cleanup_task_branch_in(task, working_dir, project, trunk.as_deref())
}

/// Refuse to land a resolution that does not contain the work it was created to
/// bring in.
///
/// The check the whole feature turns on, and it runs *before* the merge rather than
/// after it. An agent that abandoned the merge and hand-copied the content — or
/// cherry-picked, or rebased, or wrote a convincing look-alike — produces a branch
/// that does not have the refused branch in its history. Landing that on the trunk
/// and rejecting it afterwards would leave the run worse than the stop found it: the
/// look-alike would be on the trunk, and merging the real branch by hand afterwards
/// would then conflict with it. So the trunk is never touched.
///
/// It answers `None` — no opinion — for every task that is not its group's resolve
/// task, which is every task on the board bar one per stopped run.
///
/// What it proves is narrow, and worth stating plainly: ancestry shows the branch was
/// merged, not that the merge was faithful. A genuine merge commit that discarded one
/// side passes this. The approval gate is what stands against that one.
fn reject_unfaithful_resolution(
    db: &DbPool,
    task: &tasks::Task,
    working_dir: &str,
    trunk: Option<&str>,
) -> Option<BranchCleanup> {
    let trunk = trunk?;
    let group = crate::db::task_groups::stopped_for_task(db, task.id)?;
    if group.resolve_task_id != Some(task.id) {
        return None;
    }
    let branch = task.branch_name.as_deref().filter(|b| !b.is_empty())?;

    let missing: Vec<String> = unresolved_member_branches(db, &group, working_dir)
        .into_iter()
        .filter(|refused| !branch_is_merged_into(refused, branch, working_dir))
        .collect();
    if missing.is_empty() {
        return None;
    }

    log::warn!(
        "Keeping resolution branch {}: it does not contain {}. {} was not touched.",
        branch,
        missing.join(", "),
        trunk
    );
    Some(BranchCleanup::KeptResolutionRejected {
        branch: branch.to_string(),
        base: trunk.to_string(),
        missing,
    })
}

/// The body of [`cleanup_task_branch`] with the group trunk already resolved, so it
/// can be tested against a repository without a database.
fn cleanup_task_branch_in(
    task: &tasks::Task,
    working_dir: &str,
    project: &projects::Project,
    trunk: Option<&str>,
) -> BranchCleanup {
    // Always clean up worktree regardless of other settings
    cleanup_task_worktree(task.id, working_dir);

    if project.auto_branch.unwrap_or(1) == 0 {
        return BranchCleanup::Skipped;
    }
    // Don't delete branch if auto_pr is on — PR may still be open
    if project.auto_pr.unwrap_or(0) == 1 {
        return BranchCleanup::Skipped;
    }
    let branch = match task.branch_name.as_deref() {
        Some(b) if !b.is_empty() => b,
        _ => return BranchCleanup::Skipped,
    };
    // A grouped task lands on its trunk; the group's target task is what moves the
    // project's base branch.
    let base = trunk.unwrap_or_else(|| project.pr_base_branch.as_deref().unwrap_or("main"));
    if branch == base {
        return BranchCleanup::Skipped;
    }

    let git = |args: &[&str]| {
        let mut cmd = crate::child_env::command("git");
        cmd.args(args)
            .current_dir(working_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.output().ok();
    };

    // With auto_merge on, this is the step that makes "done" mean "landed".
    // Without it nothing in the task lifecycle ever moves work onto the base
    // branch, so branches accumulate — safe, but never finished.
    // Inside a group this is not optional. The next task in the chain branches from
    // the trunk and has to see this work, so gating it behind auto_merge — off by
    // default — would leave every dependent task building on nothing.
    let must_merge = trunk.is_some() || project.auto_merge.unwrap_or(0) == 1;
    let mut merged_here = false;
    if must_merge && !branch_is_merged_into(branch, base, working_dir) {
        match merge_task_branch(branch, base, working_dir) {
            Ok(()) => {
                merged_here = true;
                log::info!(
                    "Merged branch {} into {} for task {}",
                    branch,
                    base,
                    task.id
                );
            }
            Err(refusal) => {
                log::warn!(
                    "Keeping branch {} for task {}: {}",
                    branch,
                    task.id,
                    refusal.reason()
                );
                return BranchCleanup::KeptMergeRefused {
                    branch: branch.to_string(),
                    base: base.to_string(),
                    refusal,
                };
            }
        }
    }

    // A task branch arrives here unmerged whenever neither auto_merge, auto_pr
    // nor auto_push is on — the shipped default — because nothing in the task
    // lifecycle merges it into the base branch. Deleting it then strands every
    // commit the task made: the worktree is already gone, so the commits become
    // unreachable and the next `git gc` collects them.
    if !branch_is_merged_into(branch, base, working_dir) {
        log::warn!(
            "Keeping branch {} for task {}: its commits are not reachable from {}",
            branch,
            task.id,
            base
        );
        return BranchCleanup::KeptUnmerged {
            branch: branch.to_string(),
            base: base.to_string(),
        };
    }

    // Reachability from `base` is established above, so these commits outlive the
    // branch. `-D` rather than `-d` because `-d` measures merged-ness against
    // whatever HEAD happens to be, not against the base branch.
    git(&["branch", "-D", branch]);
    // Delete remote branch (best-effort, only if auto_push is on)
    if project.auto_push.unwrap_or(0) == 1 {
        git(&["push", "origin", "--delete", branch]);
    }
    log::info!("Cleaned up branch {} for task {}", branch, task.id);
    if merged_here {
        BranchCleanup::Merged {
            branch: branch.to_string(),
            base: base.to_string(),
        }
    } else {
        BranchCleanup::Deleted
    }
}

/// Record what happened to the task's branch in the task's own log.
///
/// `log::warn!` reaches the app log file, stdout and the webview console — none
/// of which the agent that produced the commits can see, and none of which the
/// user is likely to be looking at. The task log is where they would find out
/// their work is still sitting on a branch.
/// Report what happened to a task's branch, stopping its run if the work did not
/// reach the trunk.
///
/// One entry point for both, because they are one decision. The stop message already
/// names the branch, the trunk, the reason and where both copies of the commits are;
/// following it with the generic refusal line repeats all of that in fewer words, and
/// three call sites were doing exactly that.
pub fn report_task_branch_outcome(
    outcome: BranchCleanup,
    task_id: i64,
    db: &DbPool,
    app: &AppHandle,
) {
    if stop_group_after_failed_merge(db, Some(app), task_id, &outcome) {
        return;
    }
    // Never returns early: whatever the resolution did, the outcome's own log line
    // still belongs in the task's log.
    if let Some(project) =
        tasks::get_by_id(db, task_id).and_then(|t| projects::get_by_id(db, t.project_id))
    {
        resume_after_resolve(db, Some(app), task_id, &project, &outcome);
    }
    report_branch_cleanup(outcome, task_id, db, app);
}

pub fn report_branch_cleanup(outcome: BranchCleanup, task_id: i64, db: &DbPool, app: &AppHandle) {
    let (msg, level) = match outcome {
        BranchCleanup::Skipped | BranchCleanup::Deleted => return,
        BranchCleanup::Merged { branch, base } => (
            format!("Merged {} into {} and deleted the branch.", branch, base),
            "success",
        ),
        BranchCleanup::KeptUnmerged { branch, base } => (
            format!(
                "Kept branch {} — its commits are not on {} yet. Merge or push it before deleting.",
                branch, base
            ),
            // 'info' rather than 'warning': the task_logs CHECK constraint has
            // no warning level, and nothing here failed.
            "info",
        ),
        BranchCleanup::KeptMergeRefused {
            branch,
            base,
            refusal,
        } => (
            format!(
                "Did not merge {} into {} because {}. The branch still has the work.",
                branch,
                base,
                refusal.reason()
            ),
            "error",
        ),
        BranchCleanup::KeptGroupTrunk { trunk, base } => (
            format!(
                "Every task in this run is on {}. Auto Merge is off, so {} was not moved — merge {} when you are ready.",
                trunk, base, trunk
            ),
            "info",
        ),
        BranchCleanup::KeptResolutionRejected {
            branch,
            base,
            missing,
        } => (
            format!(
                "Rejected: this resolution does not contain {}. {} is kept so you can read it, and {} was not touched.",
                missing.join(", "),
                branch,
                base
            ),
            "error",
        ),
    };

    tasks::add_log(db, task_id, &msg, level, None);
    app.emit(
        "task:log",
        &serde_json::json!({"taskId": task_id, "message": msg, "logType": level}),
    )
    .ok();
}

/// Public wrapper for auto_create_pr (called from commands/tasks.rs on manual done transition)
pub fn auto_create_pr_public(
    task: &tasks::Task,
    working_dir: &str,
    project: &projects::Project,
    db: &DbPool,
    app: &AppHandle,
) {
    auto_create_pr(task, working_dir, project, db, app);
}

/// Auto-create a PR/MR for the task's branch if auto_pr is enabled and no PR
/// exists yet. Provider (GitHub / GitLab / Azure DevOps / Gitea) is detected
/// from the project's `pr_provider` setting or the origin URL.
fn auto_create_pr(
    task: &tasks::Task,
    working_dir: &str,
    project: &projects::Project,
    db: &DbPool,
    app: &AppHandle,
) {
    use crate::services::pr_providers::{self, PrCreateContext, PrCreateOutcome};

    if project.auto_pr.unwrap_or(0) == 0 {
        return;
    }
    let branch = match task.branch_name.as_deref() {
        Some(b) if !b.is_empty() => b,
        _ => return,
    };
    let base = project.pr_base_branch.as_deref().unwrap_or("main");
    if branch == base {
        return;
    }
    if task.pr_url.is_some() {
        return;
    }

    // Push branch (auto_pr implies push is needed for any provider).
    {
        let mut push_cmd = crate::child_env::command("git");
        push_cmd
            .args(["push", "-u", "origin", branch])
            .current_dir(working_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        push_cmd.creation_flags(CREATE_NO_WINDOW);
        push_cmd.output().ok();
    }

    let provider =
        pr_providers::detect_remote_provider(working_dir, project.pr_provider.as_deref());

    let title = format!(
        "{}: {}",
        task.task_type.as_deref().unwrap_or("feat"),
        task.title
    );
    let body = format!(
        "## {}\n\n{}\n\n**Task Key:** {}\n**Type:** {}\n**Model:** {}",
        task.title,
        task.description.as_deref().unwrap_or(""),
        task.task_key.as_deref().unwrap_or(""),
        task.task_type.as_deref().unwrap_or("feature"),
        task.model_used
            .as_deref()
            .or(task.model.as_deref())
            .unwrap_or("sonnet"),
    );
    let ctx = PrCreateContext {
        working_dir,
        branch,
        base,
        title: &title,
        body: &body,
    };

    let outcome = pr_providers::create_pr(provider, &ctx);
    match outcome {
        PrCreateOutcome::Created { url, provider } => {
            tasks::update_git_info(
                db,
                task.id,
                task.commits.as_deref().unwrap_or("[]"),
                Some(&url),
                task.diff_stat.as_deref(),
            );
            let msg = format!("Auto-PR created on {}: {}", provider.display_name(), url);
            tasks::add_log(db, task.id, &msg, "success", None);
            app.emit("task:log", &serde_json::json!({"taskId": task.id, "message": msg.clone(), "logType": "success"})).ok();
            log::info!(
                "Auto-PR created for task {} on {}: {}",
                task.id,
                provider.display_name(),
                url
            );
        }
        PrCreateOutcome::CliMissing {
            provider,
            install_url,
        } => {
            let msg = format!(
                "Auto-PR skipped: {} CLI ({}) not installed. Install: {}",
                provider.display_name(),
                provider.cli_tool().unwrap_or(""),
                install_url
            );
            tasks::add_log(db, task.id, &msg, "info", None);
            log::warn!("Auto-PR for task {}: {}", task.id, msg);
        }
        PrCreateOutcome::NotAuthenticated {
            provider,
            login_hint,
        } => {
            let msg = format!(
                "Auto-PR skipped: not authenticated to {}. Run: {}",
                provider.display_name(),
                login_hint
            );
            tasks::add_log(db, task.id, &msg, "info", None);
            log::warn!("Auto-PR for task {}: {}", task.id, msg);
        }
        PrCreateOutcome::Failed { provider, error } => {
            let msg = format!("Auto-PR failed on {}: {}", provider.display_name(), error);
            tasks::add_log(db, task.id, &msg, "error", None);
            log::warn!("Auto-PR for task {}: {}", task.id, msg);
        }
        PrCreateOutcome::Skipped { reason } => {
            tasks::add_log(
                db,
                task.id,
                &format!("Auto-PR skipped: {}", reason),
                "info",
                None,
            );
            log::info!("Auto-PR skipped for task {}: {}", task.id, reason);
        }
    }
}

/// Generate a context summary from task completion data for Agent Context Handoff.
/// This summary is injected into dependent task prompts so they understand what was done.
fn generate_context_summary(task_id: i64, task_title: &str, db: &DbPool) {
    let task = match tasks::get_by_id(db, task_id) {
        Some(t) => t,
        None => return,
    };

    let mut parts = Vec::new();
    parts.push(format!("## Completed: {}", task_title));

    // Changes made (diff stat)
    if let Some(ref diff) = task.diff_stat {
        if !diff.is_empty() {
            parts.push("### Changes Made".into());
            // Limit diff_stat to first 10 lines
            let limited: String = diff.lines().take(10).collect::<Vec<_>>().join("\n");
            parts.push(limited);
        }
    }

    // Key commits
    if let Some(ref commits_json) = task.commits {
        if let Ok(commits) = serde_json::from_str::<Vec<serde_json::Value>>(commits_json) {
            if !commits.is_empty() {
                parts.push("### Key Commits".into());
                for c in commits.iter().take(5) {
                    let short = c.get("short").and_then(|v| v.as_str()).unwrap_or("");
                    let msg = c.get("message").and_then(|v| v.as_str()).unwrap_or("");
                    if !short.is_empty() {
                        parts.push(format!("- {} {}", short, msg));
                    }
                }
            }
        }
    }

    // Summary from last claude logs
    let logs = tasks::get_last_claude_logs(db, task_id, 5);
    if !logs.is_empty() {
        parts.push("### Summary".into());
        let combined: String = logs.into_iter().rev().collect::<Vec<_>>().join(" ");
        // Limit to 500 chars (safe UTF-8 boundary)
        let trimmed: String = combined.chars().take(500).collect();
        parts.push(trimmed);
    }

    // Branch info
    if let Some(ref branch) = task.branch_name {
        parts.push(format!("\n**Branch:** `{}`", branch));
    }

    let summary = parts.join("\n");
    tasks::set_context_summary(db, task_id, &summary);
}

/// Generate a lifecycle summary describing the full journey of a task.
/// Called when task reaches done status (after auto-test if applicable).
fn generate_lifecycle_summary(task_id: i64, db: &DbPool) {
    let task = match tasks::get_by_id(db, task_id) {
        Some(t) => t,
        None => return,
    };

    let mut parts = Vec::new();

    // Duration
    let duration_str = if let Some(ms) = task.work_duration_ms {
        if ms > 0 {
            let secs = ms / 1000;
            let mins = secs / 60;
            if mins > 60 {
                format!("{}h {}m", mins / 60, mins % 60)
            } else if mins > 0 {
                format!("{}m {}s", mins, secs % 60)
            } else {
                format!("{}s", secs)
            }
        } else {
            "unknown duration".into()
        }
    } else {
        "unknown duration".into()
    };

    // Token info
    let total_tokens = task.input_tokens.unwrap_or(0) + task.output_tokens.unwrap_or(0);
    let cost = task.total_cost.unwrap_or(0.0);
    let model = task
        .model_used
        .as_deref()
        .or(task.model.as_deref())
        .unwrap_or("sonnet");
    let turns = task.num_turns.unwrap_or(0);

    // Commit count
    let commit_count = task
        .commits
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(s).ok())
        .map(|c| c.len())
        .unwrap_or(0);

    // Retry info
    let retry_count = task.retry_count.unwrap_or(0);
    let revision_count = task.revision_count.unwrap_or(0);

    // Test report info
    let test_info = task
        .test_report
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    let test_verdict = test_info
        .as_ref()
        .and_then(|r| r.get("verdict").and_then(|v| v.as_str()));
    let test_checks: Vec<String> = test_info
        .as_ref()
        .and_then(|r| r.get("checks").and_then(|v| v.as_array()))
        .map(|checks| {
            checks
                .iter()
                .filter_map(|c| {
                    let name = c.get("name").and_then(|v| v.as_str())?;
                    let status = c.get("status").and_then(|v| v.as_str())?;
                    Some(format!("{}: {}", name, status))
                })
                .collect()
        })
        .unwrap_or_default();

    // Sub-tasks
    let subtasks = tasks::get_subtasks(db, task_id);
    let sub_done = subtasks
        .iter()
        .filter(|s| s.status.as_deref() == Some("done") || s.status.as_deref() == Some("testing"))
        .count();

    // Rate limits
    let rate_limits = task.rate_limit_hits.unwrap_or(0);

    // Branch + PR
    let branch = task.branch_name.as_deref().unwrap_or("");
    let has_pr = task.pr_url.is_some();

    // Build narrative
    parts.push(format!(
        "This {} task was completed using the **{}** model in **{}**, taking **{}** conversation turns and consuming **{}** tokens (${:.4}).",
        task.task_type.as_deref().unwrap_or("feature"), model, duration_str, turns,
        format_token_count(total_tokens), cost
    ));

    if commit_count > 0 {
        let pr_str = if has_pr {
            " and a pull request was created"
        } else {
            ""
        };
        parts.push(format!(
            "The agent made **{}** commit(s) on branch `{}`{}.",
            commit_count, branch, pr_str
        ));
    }

    if retry_count > 0 {
        parts.push(format!(
            "The task required **{}** retry attempt(s) before succeeding.",
            retry_count
        ));
    }

    if revision_count > 0 {
        parts.push(format!(
            "It went through **{}** revision cycle(s) based on review feedback.",
            revision_count
        ));
    }

    if test_verdict.is_some() {
        let verdict_str = if test_verdict == Some("approve") {
            "passed"
        } else {
            "failed"
        };
        let checks_str = if test_checks.is_empty() {
            String::new()
        } else {
            format!(" Checks: {}.", test_checks.join(", "))
        };
        parts.push(format!(
            "Auto-test verification **{}**.{}",
            verdict_str, checks_str
        ));
    }

    if !subtasks.is_empty() {
        parts.push(format!(
            "The task spawned **{}** sub-task(s), of which **{}** completed successfully.",
            subtasks.len(),
            sub_done
        ));
    }

    if rate_limits > 0 {
        parts.push(format!(
            "During execution, **{}** rate limit event(s) were encountered.",
            rate_limits
        ));
    }

    let summary = parts.join(" ");
    tasks::set_lifecycle_summary(db, task_id, &summary);
}

fn format_token_count(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        format!("{}", n)
    }
}

/// Copy task attachments from uploads dir to working dir for Claude access.
fn copy_task_attachments(
    task_id: i64,
    working_dir: &str,
    db: &DbPool,
) -> (Vec<attachments::Attachment>, std::path::PathBuf) {
    let task_attachments = attachments::get_by_task(db, task_id);
    let uploads_dir = db::get_data_dir()
        .parent()
        .map(|p| p.join("uploads"))
        .unwrap_or_default();
    let attach_dir = Path::new(working_dir).join(".claude-attachments");

    if !task_attachments.is_empty() {
        // Prevent symlink attacks - remove if exists and is symlink, then create fresh
        if attach_dir.exists() && attach_dir.is_symlink() {
            log::warn!("Symlink detected at {:?}, removing", attach_dir);
            std::fs::remove_file(&attach_dir).ok();
        }
        if !attach_dir.exists() {
            std::fs::create_dir(&attach_dir).ok();
        }
        for a in &task_attachments {
            let src = uploads_dir.join(&a.filename);
            let dest = attach_dir.join(&a.filename);
            if src.exists() {
                std::fs::copy(&src, &dest).ok();
            }
        }
    }

    (task_attachments, attach_dir)
}

/// Build Claude CLI arguments from task configuration.
/// Every place the bundled MCP sidecar can live, in the order to try them.
///
/// The layouts genuinely differ, and one of them is not `<exe-dir>/resources`:
///
/// - Dev builds put it at `<exe-dir>/resources/mcp-server.js`, and so do the
///   Windows and Linux bundles, where resources sit beside the executable.
/// - A macOS `.app` puts the executable in `Contents/MacOS` and its resources in
///   `Contents/Resources`, so the sidecar is at
///   `Contents/Resources/resources/mcp-server.js` — a sibling of the executable's
///   directory, not a child of it.
///
/// Tauri's own resource directory is tried first when it is available, since it
/// knows the layout per platform. The explicit candidates cover the case where the
/// app handle is not set, and are what makes this testable.
fn mcp_sidecar_candidates(exe_dir: &Path, resource_dir: Option<&Path>) -> Vec<PathBuf> {
    // The bundle first, everywhere. It is the shipped artifact: the plain source
    // file imports two npm packages and only resolves them from inside this
    // repository, so outside it Node exits with ERR_MODULE_NOT_FOUND before Claude
    // can list a tool. The unbundled name stays as a fallback for a tree where the
    // bundle has not been generated yet.
    const NAMES: [&str; 2] = ["mcp-server.bundle.js", "mcp-server.js"];
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(res) = resource_dir {
        dirs.push(res.join("resources"));
        dirs.push(res.to_path_buf());
    }
    dirs.push(exe_dir.join("resources"));
    if let Some(contents) = exe_dir.parent() {
        dirs.push(contents.join("Resources").join("resources"));
    }
    // Layouts that kept it directly beside the executable.
    dirs.push(exe_dir.to_path_buf());

    dirs.iter()
        .flat_map(|d| NAMES.iter().map(move |n| d.join(n)))
        .collect()
}

/// The first candidate that exists, or `None` when the sidecar is missing.
pub(crate) fn resolve_mcp_sidecar() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    let resource_dir = crate::app_handle().and_then(|app| {
        use tauri::Manager;
        app.path().resource_dir().ok()
    });
    mcp_sidecar_candidates(exe_dir, resource_dir.as_deref())
        .into_iter()
        .find(|p| p.exists())
}

/// The candidate list as one line, so a failure names every path that was tried
/// rather than only the last one.
pub(crate) fn sidecar_search_description() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return "<the executable's own path could not be read>".to_string();
    };
    let Some(exe_dir) = exe.parent() else {
        return "<the executable has no parent directory>".to_string();
    };
    mcp_sidecar_candidates(exe_dir, None)
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[allow(clippy::too_many_arguments)]
fn build_claude_args(
    prompt: &str,
    model: &str,
    effort: &str,
    permission_mode: &str,
    allowed_tools: &str,
    skill_names: &[String],
    extra_mcp_servers: Option<&serde_json::Value>,
    mcp_server_port: u16,
    resume_session: Option<&str>,
    additional_dirs: &[String],
) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        prompt.to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--model".to_string(),
        model.to_string(),
    ];

    // Only ever with a value. `--resume` on its own opens an interactive picker,
    // which would hang a run that has no terminal attached to it.
    if let Some(id) = resume_session.map(str::trim).filter(|s| !s.is_empty()) {
        args.extend(["--resume".to_string(), id.to_string()]);
    }

    let mcp_server_path = resolve_mcp_sidecar()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    if mcp_server_path.is_empty() {
        log::warn!(
            "MCP sidecar (mcp-server.js) not found; tasks will run without claude-board MCP tools. Looked in: {}",
            sidecar_search_description()
        );
    }

    let mcp_config = merge_claude_mcp_servers(&mcp_server_path, mcp_server_port, extra_mcp_servers);
    args.extend(["--mcp-config".to_string(), mcp_config.to_string()]);
    for dir in additional_dirs {
        args.extend(["--add-dir".to_string(), dir.clone()]);
    }

    // Permission mode: "auto-accept" skips all permissions, "allow-tools" whitelists specific tools,
    // "default" passes no flags (Claude CLI prompts user for each tool use)
    if permission_mode == "auto-accept" {
        args.push("--dangerously-skip-permissions".to_string());
    } else if permission_mode == "allow-tools" {
        let mut tools: Vec<String> = allowed_tools
            .split(',')
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        tools.extend(skill_names.iter().map(|name| format!("Skill({})", name)));
        let mut seen = HashSet::new();
        tools.retain(|tool| seen.insert(tool.clone()));
        if tools.is_empty() {
            log::warn!(
                "Allow-tools mode has an empty allow-list; using Claude's safe default permissions"
            );
        } else {
            for t in tools {
                args.extend(["--allowedTools".to_string(), t]);
            }
        }
    }
    // "default" mode: no permission flags — Claude CLI uses its default interactive approval

    if effort != "medium" {
        args.extend(["--effort".to_string(), effort.to_string()]);
    }

    args
}

fn merge_claude_mcp_servers(
    sidecar_path: &str,
    mcp_server_port: u16,
    extra_mcp_servers: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut servers = extra_mcp_servers
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    servers.insert(
        "claude-board".into(),
        serde_json::json!({
            "command": "node",
            "args": [sidecar_path],
            "env": { "CLAUDE_BOARD_URL": format!("http://localhost:{}", mcp_server_port) }
        }),
    );
    serde_json::json!({ "mcpServers": servers })
}

#[allow(clippy::too_many_arguments)]
fn build_codex_args(
    prompt: &str,
    model: &str,
    effort: &str,
    _permission_mode: &str,
    _allowed_tools: &str,
    mcp_server_port: u16,
    resume_session: Option<&str>,
    additional_dirs: &[String],
) -> Vec<String> {
    let codex_effort = match effort {
        "max" => "xhigh",
        "minimal" | "low" | "medium" | "high" | "xhigh" => effort,
        _ => "medium",
    };
    let mut args = vec![
        "exec".to_string(),
        "--json".to_string(),
        "--model".to_string(),
        model.to_string(),
        "--skip-git-repo-check".to_string(),
        // Board jobs have no interactive stdin. Workspace-write keeps the
        // agent useful without granting access outside the selected project.
        "-c".to_string(),
        "approval_policy=\"never\"".to_string(),
        "-c".to_string(),
        "sandbox_mode=\"workspace-write\"".to_string(),
        "-c".to_string(),
        format!("model_reasoning_effort=\"{}\"", codex_effort),
        // Codex tasks in Claude Board are unattended execution jobs, so use
        // the lower-latency service tier consistently instead of relying on a
        // user's current interactive CLI toggle.
        "-c".to_string(),
        "service_tier=\"fast\"".to_string(),
        "-c".to_string(),
        "features.fast_mode=true".to_string(),
    ];

    if let Some(path) = resolve_mcp_sidecar() {
        let path = serde_json::to_string(&path.to_string_lossy()).unwrap_or_else(|_| "\"\"".into());
        let url = serde_json::to_string(&format!("http://localhost:{}", mcp_server_port))
            .unwrap_or_else(|_| "\"\"".into());
        for value in [
            "mcp_servers.claude-board.command=\"node\"".to_string(),
            format!("mcp_servers.claude-board.args=[{}]", path),
            format!("mcp_servers.claude-board.env={{CLAUDE_BOARD_URL={}}}", url),
            "mcp_servers.claude-board.required=true".to_string(),
        ] {
            args.extend(["-c".to_string(), value]);
        }
    } else {
        log::warn!(
            "MCP sidecar not found; Codex tasks will run without claude-board MCP tools. Looked in: {}",
            sidecar_search_description()
        );
    }

    for dir in additional_dirs {
        args.extend(["--add-dir".to_string(), dir.clone()]);
    }

    if let Some(id) = resume_session.map(str::trim).filter(|id| !id.is_empty()) {
        args.extend(["resume".to_string(), id.to_string(), prompt.to_string()]);
    } else {
        args.push(prompt.to_string());
    }
    args
}

#[allow(clippy::too_many_arguments)]
fn build_agent_args(
    provider: AgentProvider,
    prompt: &str,
    model: &str,
    effort: &str,
    permission_mode: &str,
    allowed_tools: &str,
    skill_names: &[String],
    extra_mcp_servers: Option<&serde_json::Value>,
    mcp_server_port: u16,
    resume_session: Option<&str>,
    additional_dirs: &[String],
) -> Vec<String> {
    match provider {
        AgentProvider::Claude => build_claude_args(
            prompt,
            model,
            effort,
            permission_mode,
            allowed_tools,
            skill_names,
            extra_mcp_servers,
            mcp_server_port,
            resume_session,
            additional_dirs,
        ),
        AgentProvider::Codex => build_codex_args(
            prompt,
            model,
            effort,
            permission_mode,
            allowed_tools,
            mcp_server_port,
            resume_session,
            additional_dirs,
        ),
    }
}

/// Handle process output, track events, and update task state on completion.
#[allow(clippy::too_many_arguments)]
fn handle_process_lifecycle(
    task_id: i64,
    mut child: std::process::Child,
    db: &DbPool,
    app: &AppHandle,
    working_dir: &str,
    project_id: i64,
    task_title: &str,
    task_key: Option<&str>,
    attach_dir: &Path,
    project_working_dir: &str,
    provider: AgentProvider,
    model: &str,
) {
    let pid = child.id();
    ACTIVE_PROCESSES.lock().insert(
        task_id,
        ProcessInfo {
            pid,
            started_at: std::time::Instant::now(),
            project_id,
            working_dir: working_dir.to_string(),
        },
    );
    STARTING_TASKS.lock().remove(&task_id);

    // CRITICAL: Drain stderr in background thread to prevent pipe buffer deadlock.
    // On Windows, the pipe buffer is ~64KB. If stderr fills and nobody reads it,
    // the child process blocks writing to stderr, while we block reading stdout → deadlock.
    if let Some(stderr) = child.stderr.take() {
        let app_err = app.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                // Show stderr in task logs so users see rate limits, errors, warnings
                let db = db::get_db();
                let lower = line.to_lowercase();
                if lower.contains("rate limit")
                    || lower.contains("429")
                    || lower.contains("overloaded")
                    || lower.contains("session limit")
                {
                    let meta = serde_json::json!({"source": "stderr", "raw": &line});
                    tasks::add_log(
                        &db,
                        task_id,
                        &format!("Rate limit warning: {}", line),
                        "error",
                        Some(&meta.to_string()),
                    );
                    app_err
                        .emit(
                            "task:rate_limited",
                            &serde_json::json!({"taskId": task_id, "message": &line}),
                        )
                        .ok();
                    app_err.emit("task:log", &serde_json::json!({
                        "taskId": task_id, "message": format!("Rate limit warning: {}", line),
                        "logType": "error", "meta": meta,
                    })).ok();
                } else if lower.contains("error") || lower.contains("fatal") {
                    tasks::add_log(&db, task_id, &line, "error", None);
                    app_err
                        .emit(
                            "task:log",
                            &serde_json::json!({
                                "taskId": task_id, "message": &line, "logType": "error",
                            }),
                        )
                        .ok();
                } else if !line.is_empty() {
                    tasks::add_log(&db, task_id, &line, "system", None);
                }
            }
        });
    }

    // Read stdout (safe: we configured Stdio::piped, stderr is drained above)
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<serde_json::Value>(&line) {
                Ok(event) => match provider {
                    AgentProvider::Claude => {
                        super::events::handle_event(task_id, &event, db, app, &EVENT_CTX)
                    }
                    AgentProvider::Codex => super::codex_events::handle_event(
                        task_id, &event, model, db, app, &EVENT_CTX,
                    ),
                },
                Err(_) => {
                    tasks::add_log(db, task_id, &line, "claude", None);
                }
            }
        }
    }

    let status = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);

    // Check if process was stopped by user (stop() removes from ACTIVE_PROCESSES before kill)
    let was_user_stopped = !ACTIVE_PROCESSES.lock().contains_key(&task_id);

    // Cleanup process tracking
    ACTIVE_PROCESSES.lock().remove(&task_id);
    STARTING_TASKS.lock().remove(&task_id);
    EVENT_CTX.task_usage.lock().remove(&task_id);
    EVENT_CTX
        .active_tool_calls
        .lock()
        .retain(|_, tc| tc.task_id != task_id);
    super::events::clear_task_file_access(task_id);

    // User manually stopped — don't treat as success or failure
    if was_user_stopped {
        tasks::add_log(db, task_id, "Task stopped by user.", "system", None);
        generate_lifecycle_summary(task_id, db);
        crate::db::workspaces::record_task_handoff(db, task_id);
        if crate::db::flows::run_context_for_task(db, task_id).is_some() {
            park_flow_agent_worktree(task_id, db, false);
        } else {
            cleanup_task_worktree(task_id, project_working_dir);
        }
        emit_task_updated(db, app, task_id);
        app.emit(
            "claude:finished",
            &serde_json::json!({"taskId": task_id, "exitCode": status}),
        )
        .ok();
        if attach_dir.exists() {
            std::fs::remove_dir_all(attach_dir).ok();
        }
        return;
    }

    if status == 0 {
        scan_git_info(working_dir, task_id, db);
        park_flow_agent_worktree(task_id, db, false);

        // PR creation moved to change_task_status (done transition) — not here

        // Generate context summary for Agent Context Handoff
        generate_context_summary(task_id, task_title, db);
        generate_lifecycle_summary(task_id, db);

        tasks::add_log(
            db,
            task_id,
            &format!("{} finished successfully.", provider.name()),
            "success",
            None,
        );

        // A reviewer can deliberately move itself to Backlog (changes requested)
        // or Blocked (human input required) before its process exits. Preserve that
        // decision instead of overwriting it with Testing/Done in the ordinary
        // completion path.
        let reviewer_parked =
            crate::db::flows::run_context_for_task(db, task_id).is_some_and(|(_, node, _)| {
                node.kind == "review"
                    && tasks::get_by_id(db, task_id).is_some_and(|task| {
                        matches!(task.status.as_deref(), Some("backlog") | Some("blocked"))
                    })
            });
        if reviewer_parked {
            crate::db::workspaces::record_task_handoff(db, task_id);
            emit_task_updated(db, app, task_id);
            crate::services::queue::start_next_queued(db, app, project_id);
            if attach_dir.exists() {
                std::fs::remove_dir_all(attach_dir).ok();
            }
            app.emit(
                "claude:finished",
                &serde_json::json!({"taskId": task_id, "exitCode": status}),
            )
            .ok();
            return;
        }

        // Check if this task spawned sub-tasks that haven't completed yet
        let subtasks = tasks::get_subtasks(db, task_id);
        let has_pending_subtasks =
            !subtasks.is_empty() && !tasks::are_all_subtasks_done(db, task_id);

        if has_pending_subtasks {
            // Sub-tasks still running — keep task in_progress but mark as awaiting
            tasks::set_awaiting_subtasks(db, task_id, true);
            tasks::add_log(
                db,
                task_id,
                &format!("Awaiting {} sub-task(s) to complete...", subtasks.len()),
                "system",
                None,
            );
            activity::add(
                db,
                project_id,
                Some(task_id),
                "awaiting_subtasks",
                &format!("Awaiting sub-tasks: {}", task_title),
                None,
            );
            emit_task_updated(db, app, task_id);
        } else {
            // Normal completion — no pending sub-tasks
            tasks::update_status(db, task_id, TaskStatus::Testing.as_str());
            tasks::pause_timer(db, task_id);
            tasks::set_completed(db, task_id);
            emit_task_updated(db, app, task_id);
            crate::services::gsd::apply_task_status_cascade(db, Some(app), task_id);

            // Auto-test: if enabled, start verification — don't cascade yet
            let project = projects::get_by_id(db, project_id);
            let should_auto_test = project
                .as_ref()
                .is_some_and(|p| p.auto_test.unwrap_or(0) == 1);
            if should_auto_test {
                activity::add(
                    db,
                    project_id,
                    Some(task_id),
                    "test_started",
                    &format!("Auto-test started: {}", task_title),
                    None,
                );
                crate::services::notification::notify_task_completed(
                    app,
                    &crate::services::notification::TaskNotification::new(task_title, task_key),
                );
                crate::services::webhook::fire(
                    project_id,
                    "test_started",
                    &format!("Auto-test started: {}", task_title),
                    serde_json::json!({"taskId": task_id, "taskKey": task_key, "title": task_title}),
                );
                if let (Some(task), Some(proj)) = (tasks::get_by_id(db, task_id), project) {
                    let mcp_port = crate::config::load_from_handle(app).port;
                    start_test(&task, app.clone(), project_working_dir, &proj, mcp_port);
                }
                // Don't cascade — auto-test completion handler will cascade when done
            } else {
                activity::add(
                    db,
                    project_id,
                    Some(task_id),
                    "task_completed",
                    &format!("Task completed: {}", task_title),
                    None,
                );
                crate::services::notification::notify_task_completed(
                    app,
                    &crate::services::notification::TaskNotification::new(task_title, task_key),
                );
                crate::services::webhook::fire(
                    project_id,
                    "task_completed",
                    &format!("Task completed: {}", task_title),
                    serde_json::json!({"taskId": task_id, "taskKey": task_key, "title": task_title}),
                );

                // Without auto-test, the approval flag still governs the next status.
                // require_approval=false means "auto-approve" → move directly to Done.
                let needs_approval = project
                    .as_ref()
                    .and_then(|p| p.require_approval)
                    .unwrap_or(0)
                    == 1;

                if needs_approval {
                    // Manual approval required — leave task in Testing for user review and cascade.
                    crate::services::queue::on_task_completed(db, app, project_id, task_id);
                } else {
                    // Auto-approve: promote Testing → Done and run the same finalization
                    // that the auto-test pass path performs (PR, branch cleanup, GH issue close).
                    tasks::update_status(db, task_id, TaskStatus::Done.as_str());
                    tasks::finalize_timer(db, task_id);
                    generate_lifecycle_summary(task_id, db);
                    emit_task_updated(db, app, task_id);
                    crate::services::gsd::apply_task_status_cascade(db, Some(app), task_id);
                    activity::add(
                        db,
                        project_id,
                        Some(task_id),
                        "task_approved",
                        &format!("Task auto-approved: {}", task_title),
                        None,
                    );

                    if let (Some(done_task), Some(proj)) = (
                        tasks::get_by_id(db, task_id),
                        projects::get_by_id(db, project_id),
                    ) {
                        let is_multi_repo = db::workspaces::task_target_ids(db, task_id).len() > 1;
                        if is_multi_repo {
                            activity::add(
                                db,
                                project_id,
                                Some(task_id),
                                "change_set_ready",
                                "Multi-repository change set is ready. Use Create PRs or Rebase all into main to land every repository together.",
                                None,
                            );
                        } else {
                            auto_create_pr_public(&done_task, working_dir, &proj, db, app);
                            let after_pr =
                                tasks::get_by_id(db, task_id).unwrap_or(done_task.clone());
                            let cleanup =
                                cleanup_task_branch(&after_pr, project_working_dir, &proj, db);
                            report_task_branch_outcome(cleanup, task_id, db, app);
                            // The task's work is on the trunk now; if it was the one the
                            // group exists to deliver, the trunk goes to the base branch.
                            if let Some(landed) =
                                finish_group_if_complete(db, task_id, project_working_dir, &proj)
                            {
                                report_branch_cleanup(landed, task_id, db, app);
                            }
                        }

                        let after_pr = tasks::get_by_id(db, task_id).unwrap_or(done_task.clone());

                        if proj.github_sync_enabled.unwrap_or(0) == 1 {
                            if let Some(issue_num) = done_task.github_issue_number {
                                let repo = proj.github_repo.as_deref().unwrap_or("").to_string();
                                if !repo.is_empty() {
                                    let pr_url =
                                        after_pr.pr_url.as_deref().unwrap_or("").to_string();
                                    let tk =
                                        done_task.task_key.as_deref().unwrap_or("").to_string();
                                    let comment = if !pr_url.is_empty() {
                                        format!(
                                            "Completed via Claude Board task `{}`. PR: {}",
                                            tk, pr_url
                                        )
                                    } else {
                                        format!("Completed via Claude Board task `{}`.", tk)
                                    };
                                    std::thread::spawn(move || {
                                        if let Ok(token) =
                                            crate::commands::github::get_gh_token_pub()
                                        {
                                            let _ = crate::services::github_sync::close_and_comment(
                                                &token, &repo, issue_num, &comment,
                                            );
                                        }
                                    });
                                }
                            }
                        }
                    }
                    crate::services::queue::on_task_completed(db, app, project_id, task_id);
                }
            }
        }
    } else {
        tasks::add_log(
            db,
            task_id,
            &format!("{} exited with code {}.", provider.name(), status),
            "error",
            None,
        );
        activity::add(
            db,
            project_id,
            Some(task_id),
            "task_failed",
            &format!("Task failed (exit {}): {}", status, task_title),
            None,
        );
        crate::services::notification::notify_task_failed(
            app,
            &crate::services::notification::TaskNotification::new(task_title, task_key),
            &format!("exit code {}", status),
        );
        crate::services::webhook::fire(
            project_id,
            "task_failed",
            &format!("Task failed (exit {}): {}", status, task_title),
            serde_json::json!({"taskId": task_id, "taskKey": task_key, "title": task_title, "exitCode": status}),
        );
        // Clean up worktree on failure (will be re-created on retry)
        if crate::db::flows::run_context_for_task(db, task_id).is_some() {
            park_flow_agent_worktree(task_id, db, true);
        } else {
            cleanup_task_worktree(task_id, project_working_dir);
        }
        crate::services::queue::handle_task_failure(db, app, project_id, task_id);
    }

    // Cleanup attachments
    if attach_dir.exists() {
        std::fs::remove_dir_all(attach_dir).ok();
    }

    app.emit(
        "claude:finished",
        &serde_json::json!({"taskId": task_id, "exitCode": status}),
    )
    .ok();
}

pub fn start(
    task: &tasks::Task,
    app: AppHandle,
    working_dir: &str,
    project: &projects::Project,
    mcp_server_port: u16,
) -> bool {
    start_inner(task, app, working_dir, project, mcp_server_port, None)
}

/// Restart a blocked task's agent with the answer it was waiting for.
///
/// Taken when the question was answered after the agent's wait expired, so the
/// agent is gone but its commits and its uncommitted files are not. The existing
/// worktree is reused, never rebuilt, and the stored `claude_session_id` is passed
/// to `--resume` so the agent picks up its own context where it can.
pub fn resume_with_answer(
    task: &tasks::Task,
    app: AppHandle,
    working_dir: &str,
    project: &projects::Project,
    mcp_server_port: u16,
    answer: &str,
) -> bool {
    start_inner(
        task,
        app,
        working_dir,
        project,
        mcp_server_port,
        Some(Resume::Answer(answer)),
    )
}

/// Restart a task's agent along the lines the user discussed with it.
///
/// The other half of "chat about this": the conversation is stored without
/// touching anything, and this is what acts on it. Reuses the worktree, so
/// redirecting the approach costs none of the work already done, and leaves
/// `revision_count` alone — a discussion is not a rejection.
pub fn resume_with_discussion(
    task: &tasks::Task,
    app: AppHandle,
    working_dir: &str,
    project: &projects::Project,
    mcp_server_port: u16,
    thread: &str,
) -> bool {
    start_inner(
        task,
        app,
        working_dir,
        project,
        mcp_server_port,
        Some(Resume::Discussion(thread)),
    )
}

fn start_inner(
    task: &tasks::Task,
    app: AppHandle,
    working_dir: &str,
    project: &projects::Project,
    mcp_server_port: u16,
    resume: Option<Resume>,
) -> bool {
    let task_id = task.id;
    let db = db::get_db();

    // Atomic check-and-insert: single lock scope prevents TOCTOU race
    {
        let active = ACTIVE_PROCESSES.lock();
        let mut starting = STARTING_TASKS.lock();
        if active.contains_key(&task_id) || starting.contains(&task_id) {
            return false;
        }
        starting.insert(task_id);
    }

    // Assign agent name
    let agent_name = assign_agent_name(task_id, &db);

    let revisions = tasks::get_revisions(&db, task_id);
    let enabled_snippets = snippets::get_enabled_by_project(&db, task.project_id);
    let role = task.role_id.and_then(|rid| roles::get_by_id(&db, rid));
    let flow_agent = task
        .agent_id
        .and_then(|id| flow_agents::get(&db, id))
        .filter(|agent| agent.project_id.is_none() || agent.project_id == Some(task.project_id));
    let agent_skills = flow_agent
        .as_ref()
        .map(|agent| crate::commands::claude_manager::selected_skill_summaries(&agent.skills))
        .unwrap_or_default();

    // Collect context from completed parent tasks (Agent Context Handoff)
    let parent_contexts: Vec<(String, String)> = {
        let parent_ids = crate::db::dependencies::get_parent_ids(&db, task.id);
        parent_ids
            .iter()
            .filter_map(|pid| tasks::get_by_id(&db, *pid))
            .filter_map(|p| {
                p.context_summary
                    .as_ref()
                    .map(|s| (p.title.clone(), s.clone()))
            })
            .collect()
    };

    // Load matching prompt template for this task type
    let template = templates::find_for_task(
        &db,
        task.project_id,
        task.task_type.as_deref().unwrap_or("feature"),
    );

    // Create isolated worktree (or just branch) BEFORE building prompt so branch name is included in instructions
    let mut task_clone = task.clone();
    let flow_context = crate::db::flows::run_context_for_task(&db, task_id);
    if flow_context
        .as_ref()
        .is_some_and(|(_, node, _)| node.kind == "review")
    {
        // A new reviewer pass may submit a new verdict. The previous record stays
        // in place until this pass actually starts, making retries of the MCP call
        // idempotent while the original process is still alive.
        let _ = crate::db::flows::clear_review_verdict(&db, task_id);
    }
    let isolation = if flow_context.is_some() {
        ensure_flow_agent_worktree(task, project, &db)
            .map(|(primary, branch)| (primary, vec![], branch))
    } else if resume.is_some() {
        // A resume continues work that is already on disk. ensure_task_worktree
        // would remove the worktree and build a clean one whenever its in-memory
        // record is missing, which is always the case after a restart — and a
        // task blocked overnight is answered in a different process.
        let (primary, additional) = resolve_task_change_set(task, project, &db);
        Ok((primary, additional, task.branch_name.clone()))
    } else {
        ensure_task_change_set(task, project, &db)
    };
    let (effective_dir, additional_dirs, branch_opt) = match isolation {
        Ok(value) => value,
        Err(message) => {
            STARTING_TASKS.lock().remove(&task_id);
            tasks::update_status(&db, task_id, TaskStatus::Backlog.as_str());
            tasks::add_log(
                &db,
                task_id,
                &format!("Start refused: {message}"),
                "error",
                None,
            );
            app.emit(
                "task:error",
                serde_json::json!({"taskId": task_id, "error": message}),
            )
            .ok();
            log::error!("Task {} start refused: {}", task_id, message);
            return false;
        }
    };
    if let Some(branch) = branch_opt {
        task_clone.branch_name = Some(branch);
    }

    // Copy attachments to effective dir (worktree if created, else working dir)
    let (task_attachments, attach_dir) = copy_task_attachments(task_id, &effective_dir, &db);

    // Referenced documents go in as absolute store paths, so the agent reads and
    // updates the live copy rather than a repository copy that nothing syncs.
    let referenced_artifacts = {
        let data_dir = db::get_data_dir().to_string_lossy().to_string();
        // Explicit references first, then anything carrying the project's shared
        // tag. Deduplicated by id, so a document that is both referenced and
        // shared is named once.
        let mut seen = std::collections::HashSet::new();
        let shared_tag = project.shared_artifact_tag.clone().unwrap_or_default();
        db::artifact_refs::artifacts_for_task(&db, task.id)
            .into_iter()
            .chain(db::artifacts::list_by_tag(
                &db,
                task.project_id,
                &shared_tag,
            ))
            .filter(|a| seen.insert(a.id))
            .filter_map(|a| {
                let path =
                    crate::services::artifact_store::resolve(&data_dir, &a.stored_name).ok()?;
                Some(crate::claude::prompt::ArtifactRef {
                    title: a.title.clone().unwrap_or_else(|| a.stored_name.clone()),
                    kind: a.kind.clone(),
                    path: path.to_string_lossy().to_string(),
                })
            })
            .collect::<Vec<_>>()
    };

    let mut prompt = build_prompt(
        &task_clone,
        &revisions,
        &enabled_snippets,
        &task_attachments,
        &referenced_artifacts,
        role.as_ref(),
        flow_agent.as_ref(),
        &agent_skills,
        task.project_id,
        &parent_contexts,
        template.as_ref(),
        Some(project),
        &crate::db::workspaces::context_envelope(&db, task.project_id, Some(task.id)),
    );
    if let Some(instructions) = crate::services::flows::reviewer_instructions(&db, task_id) {
        prompt.push_str(&instructions);
    }
    let prompt = match resume {
        Some(r) => build_resume_prompt(r, &prompt),
        None => prompt,
    };
    let effective = resolve_agent_settings(
        task.model.as_deref(),
        task.thinking_effort.as_deref(),
        flow_agent.as_ref(),
        project.permission_mode.as_deref().unwrap_or("auto-accept"),
        project.allowed_tools.as_deref().unwrap_or(""),
    );
    let model = effective.model.as_str();
    let provider = AgentProvider::for_model(model);
    let effort = effective.effort.as_str();
    let permission_mode = effective.permission_mode.as_str();
    let allowed_tools = effective.allowed_tools.as_str();

    // Snapshot baseline usage
    if let Some(current) = tasks::get_by_id(&db, task_id) {
        EVENT_CTX.task_usage.lock().insert(
            task_id,
            UsageTracker {
                baseline: UsageBaseline {
                    input: current.input_tokens.unwrap_or(0),
                    output: current.output_tokens.unwrap_or(0),
                    cache_read: current.cache_read_tokens.unwrap_or(0),
                    cache_creation: current.cache_creation_tokens.unwrap_or(0),
                    cost: current.total_cost.unwrap_or(0.0),
                },
                session: UsageSession::default(),
            },
        );
    }

    crate::services::notification::notify_task_started(
        &app,
        &crate::services::notification::TaskNotification::new(
            &task.title,
            task.task_key.as_deref(),
        ),
    );
    crate::services::webhook::fire(
        task.project_id,
        "task_started",
        &format!("Task started: {}", task.title),
        serde_json::json!({"taskId": task_id, "taskKey": task.task_key, "title": task.title, "model": task.model}),
    );
    tasks::add_log(
        &db,
        task_id,
        &format!("Agent {} starting task: {}", agent_name, task.title),
        "system",
        None,
    );
    tasks::add_log(
        &db,
        task_id,
        &format!(
            "Provider: {} | Model: {} | Effort: {} | Permissions: {}",
            provider.name(),
            model,
            effort,
            permission_mode
        ),
        "info",
        None,
    );
    activity::add(
        &db,
        task.project_id,
        Some(task_id),
        "agent_started",
        &format!("{} started: {}", provider.name(), task.title),
        None,
    );

    // Build CLI arguments. A resume passes the stored session id when there is
    // one; sessions expire, and Claude falling back to a fresh one is recoverable
    // because the answer and the original task are both in the prompt.
    let resume_session = if provider == AgentProvider::Claude {
        resume.and(task.claude_session_id.as_deref()).or_else(|| {
            flow_context
                .as_ref()
                .and_then(|(_, _, session)| session.claude_session_id.as_deref())
        })
    } else {
        resume.and(task.claude_session_id.as_deref())
    };
    let args = build_agent_args(
        provider,
        &prompt,
        model,
        effort,
        permission_mode,
        allowed_tools,
        &effective.skill_names,
        effective.extra_mcp_servers.as_ref(),
        mcp_server_port,
        resume_session,
        &additional_dirs,
    );

    let project_working_dir = working_dir.to_string();
    let project_id = task.project_id;
    let task_title = task.title.clone();
    let task_key = task.task_key.clone();
    let model_for_run = model.to_string();

    std::thread::spawn(move || {
        let mut cmd = provider.command();
        cmd.args(&args)
            .current_dir(&effective_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let db = db::get_db();
                tasks::add_log(
                    &db,
                    task_id,
                    &format!("Failed to start {}: {}", provider.name(), e),
                    "error",
                    None,
                );
                STARTING_TASKS.lock().remove(&task_id);
                EVENT_CTX.task_usage.lock().remove(&task_id);
                app.emit(
                    "claude:finished",
                    &serde_json::json!({"taskId": task_id, "exitCode": -1}),
                )
                .ok();
                return;
            }
        };

        let db = db::get_db();
        handle_process_lifecycle(
            task_id,
            child,
            &db,
            &app,
            &effective_dir,
            project_id,
            &task_title,
            task_key.as_deref(),
            &attach_dir,
            &project_working_dir,
            provider,
            &model_for_run,
        );
    });

    true
}

/// Run auto-test verification: starts Claude with a test-specific prompt.
/// On success → task moves to "done". On failure → requests changes with feedback.
pub fn start_test(
    task: &tasks::Task,
    app: AppHandle,
    working_dir: &str,
    project: &projects::Project,
    mcp_server_port: u16,
) {
    let task_id = task.id;
    let db = db::get_db();

    // Atomic check-and-insert: single lock scope prevents TOCTOU race
    {
        let active = ACTIVE_PROCESSES.lock();
        let mut starting = STARTING_TASKS.lock();
        if active.contains_key(&task_id) || starting.contains(&task_id) {
            return;
        }
        starting.insert(task_id);
    }

    let custom_prompt = project.test_prompt.as_deref().unwrap_or("").to_string();

    // Build test verification prompt
    let diff_stat = task.diff_stat.as_deref().unwrap_or("(no diff available)");
    let test_prompt = format!(
        r#"You are a QA verification agent. A development task has been completed and you must run a thorough verification.

## Completed Task
- **Title:** {title}
- **Type:** {task_type}
- **Description:** {description}
- **Acceptance Criteria:** {criteria}

## Changes Made (diff stat)
```
{diff}
```

{custom}

## CRITICAL: Tool Call Rules
- **NEVER run multiple Bash commands in parallel.** Always run them ONE AT A TIME, sequentially.
  If you run parallel tool calls and one fails, ALL sibling calls get cancelled — this corrupts verification.
- For discovery commands that may legitimately fail (checking if files/directories exist, looking for test suites),
  always append `|| true` or `; echo "done"` so they return exit code 0.
  Example: `ls src/__tests__ 2>/dev/null || echo "no tests dir"` instead of bare `ls src/__tests__`
- Do NOT use `find` on Windows — use `ls` or `dir` patterns with `|| true` fallback.
- Run each verification step fully before moving to the next.

## Verification Steps (execute ALL in order, ONE command at a time)

**IMPORTANT: Before starting each step, output a line like `[STEP N/4] Step Name` so the user can track progress.**

### Step 1: Build Check
Output: `[STEP 1/4] Build Check`
Run the project's build/compile command. Look for package.json (npm run build), Cargo.toml (cargo check), Makefile, etc. Report if build succeeds or fails.

### Step 2: Test Suite
Output: `[STEP 2/4] Test Suite`
First check if a test suite exists (look at package.json scripts, Cargo.toml, pytest.ini etc.). Only run tests if a test command is configured. Report test count, pass/fail counts. If no test suite exists, mark as "skip".

### Step 3: Code Review
Output: `[STEP 3/4] Code Review`
Review the changed files for:
- Syntax errors or broken imports
- Unhandled error cases
- Security concerns (hardcoded secrets, SQL injection, XSS)
- Missing null/undefined checks

### Step 4: Acceptance Criteria
Output: `[STEP 4/4] Acceptance Criteria`
If acceptance criteria is specified, verify each criterion individually. Mark each as PASS or FAIL.

## REQUIRED OUTPUT FORMAT
After all checks, you MUST output this exact JSON block as your final output:

```json
{{
  "verdict": "approve" or "reject",
  "summary": "One-line overall result",
  "checks": [
    {{"name": "Build", "status": "pass" or "fail" or "skip", "detail": "What happened"}},
    {{"name": "Tests", "status": "pass" or "fail" or "skip", "detail": "X passed, Y failed" or "No test suite found"}},
    {{"name": "Code Review", "status": "pass" or "fail" or "warn", "detail": "Issues found or all clean"}},
    {{"name": "Acceptance Criteria", "status": "pass" or "fail" or "skip", "detail": "All N criteria met" or "Criterion X failed"}}
  ],
  "feedback": "Detailed feedback if rejected, empty string if approved"
}}
```
"#,
        title = task.title,
        task_type = task.task_type.as_deref().unwrap_or("feature"),
        description = task.description.as_deref().unwrap_or("(none)"),
        criteria = task
            .acceptance_criteria
            .as_deref()
            .unwrap_or("None specified"),
        diff = diff_stat,
        custom = if custom_prompt.is_empty() {
            String::new()
        } else {
            format!("## Project-Specific Instructions\n{}\n", custom_prompt)
        },
    );

    let config = EngineConfig::from_project(project);
    let model_str = config.auto_test_model.clone();
    let model: &str = &model_str;
    let provider = AgentProvider::for_model(model);
    let permission_mode = project.permission_mode.as_deref().unwrap_or("auto-accept");
    let allowed_tools = project.allowed_tools.as_deref().unwrap_or("");
    let (effective_dir, additional_dirs) = resolve_task_change_set(task, project, &db);

    // Snapshot baseline usage so test-phase tokens are tracked additively
    if let Some(current) = tasks::get_by_id(&db, task_id) {
        EVENT_CTX.task_usage.lock().insert(
            task_id,
            UsageTracker {
                baseline: UsageBaseline {
                    input: current.input_tokens.unwrap_or(0),
                    output: current.output_tokens.unwrap_or(0),
                    cache_read: current.cache_read_tokens.unwrap_or(0),
                    cache_creation: current.cache_creation_tokens.unwrap_or(0),
                    cost: current.total_cost.unwrap_or(0.0),
                },
                session: UsageSession::default(),
            },
        );
    }

    tasks::add_log(
        &db,
        task_id,
        &format!("Auto-test started (model: {})", model),
        "system",
        None,
    );
    tasks::add_log(&db, task_id, "Step 1/4: Build Check", "system", None);
    activity::add(
        &db,
        task.project_id,
        Some(task_id),
        "test_started",
        &format!("Auto-test started: {}", task.title),
        None,
    );
    app.emit(
        "task:test_started",
        &serde_json::json!({"taskId": task_id, "model": model}),
    )
    .ok();

    let args = build_agent_args(
        provider,
        &test_prompt,
        model,
        "low",
        permission_mode,
        allowed_tools,
        &[],
        None,
        mcp_server_port,
        // The auto-test is a fresh look at the finished work, not a continuation
        // of the session that produced it.
        None,
        &additional_dirs,
    );
    // Reuse the task's worktree if one exists, otherwise fall back to project
    // working dir. Filesystem-backed, so a test after a restart still finds it.
    let project_working_dir = working_dir.to_string();
    let project_id = task.project_id;
    let task_title = task.title.clone();
    let task_key = task.task_key.clone();

    std::thread::spawn(move || {
        let mut cmd = provider.command();
        cmd.args(&args)
            .current_dir(&effective_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let db = db::get_db();
                tasks::add_log(
                    &db,
                    task_id,
                    &format!("Auto-test: Failed to start: {}", e),
                    "error",
                    None,
                );
                STARTING_TASKS.lock().remove(&task_id);
                app.emit(
                    "task:test_completed",
                    &serde_json::json!({"taskId": task_id, "verdict": "error"}),
                )
                .ok();
                return;
            }
        };

        let pid = child.id();
        ACTIVE_PROCESSES.lock().insert(
            task_id,
            ProcessInfo {
                pid,
                started_at: std::time::Instant::now(),
                project_id,
                working_dir: effective_dir.to_string(),
            },
        );
        STARTING_TASKS.lock().remove(&task_id);

        // Drain stderr in background (prevents pipe deadlock + shows errors in real-time)
        if let Some(stderr) = child.stderr.take() {
            let app_err = app.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    let db = db::get_db();
                    if line.contains("rate limit") || line.contains("429") {
                        tasks::add_log(
                            &db,
                            task_id,
                            &format!("Auto-test: Rate limited — {}", line),
                            "error",
                            None,
                        );
                        app_err
                            .emit("task:rate_limited", &serde_json::json!({"taskId": task_id}))
                            .ok();
                    } else if line.contains("error") || line.contains("Error") {
                        tasks::add_log(
                            &db,
                            task_id,
                            &format!("Auto-test: {}", line),
                            "error",
                            None,
                        );
                    }
                }
            });
        }

        // Stream stdout via the same event handler as normal tasks
        // This gives full tool call grouping, expand/collapse, and rich meta in LiveTerminal
        let mut full_text = String::new();
        if let Some(stdout) = child.stdout.take() {
            let reader = BufReader::new(stdout);
            let db = db::get_db();
            for line in reader.lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(&line) {
                    Ok(event) => {
                        match provider {
                            AgentProvider::Claude => {
                                // Collect text for report extraction
                                if let Some(blocks) =
                                    event.pointer("/message/content").and_then(|c| c.as_array())
                                {
                                    for block in blocks {
                                        if block.get("type").and_then(|v| v.as_str())
                                            == Some("text")
                                        {
                                            if let Some(text) =
                                                block.get("text").and_then(|v| v.as_str())
                                            {
                                                full_text.push_str(text);
                                            }
                                        }
                                    }
                                }
                                super::events::handle_event(task_id, &event, &db, &app, &EVENT_CTX);
                            }
                            AgentProvider::Codex => {
                                if let Some(text) = super::codex_events::agent_message_text(&event)
                                {
                                    full_text.push_str(text);
                                }
                                super::codex_events::handle_event(
                                    task_id, &event, &model_str, &db, &app, &EVENT_CTX,
                                );
                            }
                        }
                    }
                    Err(_) => {
                        tasks::add_log(&db, task_id, &line, "claude", None);
                    }
                }
            }
        }

        let status = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        ACTIVE_PROCESSES.lock().remove(&task_id);
        STARTING_TASKS.lock().remove(&task_id);
        EVENT_CTX.task_usage.lock().remove(&task_id);
        EVENT_CTX
            .active_tool_calls
            .lock()
            .retain(|_, tc| tc.task_id != task_id);
        super::events::clear_task_file_access(task_id);

        let db = db::get_db();

        if status == 0 {
            let report = extract_test_report(&full_text);
            match report {
                Some(report_json) => {
                    let verdict = report_json
                        .get("verdict")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown");
                    let summary = report_json
                        .get("summary")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let feedback = report_json
                        .get("feedback")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();

                    // Save structured report to task
                    tasks::update_test_report(&db, task_id, &report_json.to_string());

                    // Log individual check results
                    if let Some(checks) = report_json.get("checks").and_then(|v| v.as_array()) {
                        for check in checks {
                            let name = check
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Check");
                            let check_status = check
                                .get("status")
                                .and_then(|v| v.as_str())
                                .unwrap_or("skip");
                            let detail = check.get("detail").and_then(|v| v.as_str()).unwrap_or("");
                            let icon = match check_status {
                                "pass" => "PASS",
                                "fail" => "FAIL",
                                "warn" => "WARN",
                                _ => "SKIP",
                            };
                            let lt = match check_status {
                                "fail" => "error",
                                "warn" => "info",
                                _ => "success",
                            };
                            let msg = format!("Auto-test [{}] {}: {}", icon, name, detail);
                            tasks::add_log(&db, task_id, &msg, lt, None);
                            app.emit("task:log", &serde_json::json!({"taskId": task_id, "message": &msg, "logType": lt})).ok();
                        }
                    }

                    // Check if user manually changed task status while auto-test was running
                    let current_status = tasks::get_by_id(&db, task_id)
                        .and_then(|t| t.status)
                        .unwrap_or_default();
                    if current_status != TaskStatus::Testing.as_str() {
                        tasks::add_log(&db, task_id, &format!("Auto-test completed ({}) but task was manually moved to '{}'. Skipping.", verdict, current_status), "info", None);
                        emit_task_updated(&db, &app, task_id);
                        app.emit(
                            "task:test_completed",
                            &serde_json::json!({"taskId": task_id, "verdict": "skipped"}),
                        )
                        .ok();
                    } else if verdict == "approve" {
                        tasks::add_log(
                            &db,
                            task_id,
                            &format!("Auto-test PASSED: {}", summary),
                            "success",
                            None,
                        );
                        app.emit("task:log", &serde_json::json!({"taskId": task_id, "message": format!("Auto-test PASSED: {}", summary), "logType": "success"})).ok();
                        crate::services::notification::notify_test_passed(
                            &app,
                            &crate::services::notification::TaskNotification::new(
                                &task_title,
                                task_key.as_deref(),
                            ),
                        );
                        crate::services::webhook::fire(
                            project_id,
                            "test_passed",
                            &format!("Auto-test passed: {}", task_title),
                            serde_json::json!({"taskId": task_id, "taskKey": task_key, "title": task_title, "summary": summary}),
                        );

                        // Check if project requires manual approval before marking done
                        let needs_approval = projects::get_by_id(&db, project_id)
                            .map(|p| p.require_approval.unwrap_or(0) == 1)
                            .unwrap_or(false);

                        if needs_approval {
                            tasks::update_status(
                                &db,
                                task_id,
                                TaskStatus::AwaitingApproval.as_str(),
                            );
                            emit_task_updated(&db, &app, task_id);
                            crate::services::gsd::apply_task_status_cascade(
                                &db,
                                Some(&app),
                                task_id,
                            );
                            tasks::add_log(
                                &db,
                                task_id,
                                "Auto-test passed. Awaiting manual approval.",
                                "system",
                                None,
                            );
                            activity::add(
                                &db,
                                project_id,
                                Some(task_id),
                                "awaiting_approval",
                                &format!("Awaiting approval: {}", task_title),
                                None,
                            );
                            app.emit(
                                "task:awaiting_approval",
                                &serde_json::json!({"taskId": task_id}),
                            )
                            .ok();
                        } else {
                            tasks::update_status(&db, task_id, TaskStatus::Done.as_str());
                            tasks::finalize_timer(&db, task_id);
                            // Regenerate lifecycle summary with test results included
                            generate_lifecycle_summary(task_id, &db);
                            emit_task_updated(&db, &app, task_id);
                            // Propagate auto-approved Done to GSD roadmap (ROADMAP.md + DB).
                            // Without this, tasks completed by the runner never trigger
                            // phase auto-verify, even though manual Done transitions do.
                            crate::services::gsd::apply_task_status_cascade(
                                &db,
                                Some(&app),
                                task_id,
                            );
                            activity::add(
                                &db,
                                project_id,
                                Some(task_id),
                                "task_approved",
                                &format!("Task auto-approved: {}", task_title),
                                None,
                            );

                            if let (Some(done_task), Some(proj)) = (
                                tasks::get_by_id(&db, task_id),
                                projects::get_by_id(&db, project_id),
                            ) {
                                let is_multi_repo =
                                    db::workspaces::task_target_ids(&db, task_id).len() > 1;
                                if is_multi_repo {
                                    activity::add(
                                        &db,
                                        project_id,
                                        Some(task_id),
                                        "change_set_ready",
                                        "Multi-repository change set is ready. Use Create PRs or Rebase all into main to land every repository together.",
                                        None,
                                    );
                                } else {
                                    // Auto-create PR from worktree dir (where commits live)
                                    auto_create_pr_public(
                                        &done_task,
                                        &effective_dir,
                                        &proj,
                                        &db,
                                        &app,
                                    );
                                    // Cleanup worktree + feature branch using project root dir
                                    let after_pr =
                                        tasks::get_by_id(&db, task_id).unwrap_or(done_task.clone());
                                    let cleanup = cleanup_task_branch(
                                        &after_pr,
                                        &project_working_dir,
                                        &proj,
                                        &db,
                                    );
                                    report_task_branch_outcome(cleanup, task_id, &db, &app);
                                    if let Some(landed) = finish_group_if_complete(
                                        &db,
                                        task_id,
                                        &project_working_dir,
                                        &proj,
                                    ) {
                                        report_branch_cleanup(landed, task_id, &db, &app);
                                    }
                                }

                                let after_pr =
                                    tasks::get_by_id(&db, task_id).unwrap_or(done_task.clone());

                                // Auto-close linked GitHub issue
                                if proj.github_sync_enabled.unwrap_or(0) == 1 {
                                    if let Some(issue_num) = done_task.github_issue_number {
                                        let repo =
                                            proj.github_repo.as_deref().unwrap_or("").to_string();
                                        if !repo.is_empty() {
                                            let pr_url = after_pr
                                                .pr_url
                                                .as_deref()
                                                .unwrap_or("")
                                                .to_string();
                                            let tk = done_task
                                                .task_key
                                                .as_deref()
                                                .unwrap_or("")
                                                .to_string();
                                            let comment = if !pr_url.is_empty() {
                                                format!(
                                                    "Completed via Claude Board task `{}`. PR: {}",
                                                    tk, pr_url
                                                )
                                            } else {
                                                format!("Completed via Claude Board task `{}`.", tk)
                                            };
                                            std::thread::spawn(move || {
                                                if let Ok(token) =
                                                    crate::commands::github::get_gh_token_pub()
                                                {
                                                    let _ = crate::services::github_sync::close_and_comment(&token, &repo, issue_num, &comment);
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                            crate::services::queue::on_task_completed(
                                &db, &app, project_id, task_id,
                            );
                        }
                    } else {
                        let fail_msg = if feedback.is_empty() {
                            summary.clone()
                        } else {
                            format!("{} — {}", summary, feedback)
                        };
                        tasks::add_log(
                            &db,
                            task_id,
                            &format!("Auto-test FAILED: {}", fail_msg),
                            "error",
                            None,
                        );
                        app.emit("task:log", &serde_json::json!({"taskId": task_id, "message": format!("Auto-test FAILED: {}", fail_msg), "logType": "error"})).ok();
                        activity::add(
                            &db,
                            project_id,
                            Some(task_id),
                            "test_failed",
                            &format!("Auto-test failed: {}", task_title),
                            None,
                        );
                        crate::services::notification::notify_test_failed(
                            &app,
                            &crate::services::notification::TaskNotification::new(
                                &task_title,
                                task_key.as_deref(),
                            ),
                        );
                        crate::services::webhook::fire(
                            project_id,
                            "test_failed",
                            &format!("Auto-test failed: {}", task_title),
                            serde_json::json!({"taskId": task_id, "taskKey": task_key, "title": task_title, "summary": summary, "feedback": feedback}),
                        );

                        // Auto-revision: create revision record and restart task with test feedback
                        let current_rev = tasks::get_by_id(&db, task_id)
                            .map(|t| t.revision_count.unwrap_or(0))
                            .unwrap_or(0);
                        let engine_config = projects::get_by_id(&db, project_id)
                            .map(|p| EngineConfig::from_project(&p))
                            .unwrap_or_else(|| {
                                EngineConfig::from_project(&projects::Project {
                                    id: 0,
                                    name: String::new(),
                                    slug: String::new(),
                                    working_dir: String::new(),
                                    icon: None,
                                    icon_seed: None,
                                    permission_mode: None,
                                    allowed_tools: None,
                                    auto_queue: None,
                                    max_concurrent: None,
                                    auto_branch: None,
                                    auto_pr: None,
                                    auto_push: None,
                                    auto_merge: None,
                                    shared_artifact_tag: None,
                                    pr_base_branch: None,
                                    project_key: None,
                                    task_counter: None,
                                    max_retries: None,
                                    auto_test: None,
                                    test_prompt: None,
                                    task_timeout_minutes: None,
                                    github_repo: None,
                                    github_sync_enabled: None,
                                    max_auto_revisions: None,
                                    retry_base_delay_secs: None,
                                    retry_max_delay_secs: None,
                                    auto_test_model: None,
                                    resolve_model: None,
                                    resolve_effort: None,
                                    circuit_breaker_threshold: None,
                                    circuit_breaker_active: None,
                                    consecutive_failures: None,
                                    require_approval: None,
                                    gsd_enabled: None,
                                    pr_provider: None,
                                    created_at: None,
                                    updated_at: None,
                                })
                            });
                        let max_revisions = engine_config.max_auto_revisions;

                        if current_rev < max_revisions {
                            let revision_feedback = if feedback.is_empty() {
                                fail_msg.clone()
                            } else {
                                feedback.clone()
                            };
                            tasks::increment_revision_count(&db, task_id);
                            let rev_num = current_rev + 1;
                            tasks::add_revision(
                                &db,
                                task_id,
                                rev_num,
                                &format!("Auto-test feedback:\n{}", revision_feedback),
                            );
                            tasks::update_status(&db, task_id, TaskStatus::InProgress.as_str());
                            tasks::set_resumed(&db, task_id);
                            crate::services::gsd::apply_task_status_cascade(
                                &db,
                                Some(&app),
                                task_id,
                            );
                            activity::add(
                                &db,
                                project_id,
                                Some(task_id),
                                "auto_revision",
                                &format!(
                                    "Auto-revision #{} from test failure: {}",
                                    rev_num, task_title
                                ),
                                None,
                            );
                            tasks::add_log(
                                &db,
                                task_id,
                                &format!(
                                    "Auto-revision #{}/{}: Restarting with test feedback...",
                                    rev_num, max_revisions
                                ),
                                "system",
                                None,
                            );

                            // Restart the task with revision context (uses project root, start() creates new worktree)
                            if let (Some(updated_task), Some(proj)) = (
                                tasks::get_by_id(&db, task_id),
                                projects::get_by_id(&db, project_id),
                            ) {
                                let mcp_port = crate::config::load_from_handle(&app).port;
                                start(
                                    &updated_task,
                                    app.clone(),
                                    &project_working_dir,
                                    &proj,
                                    mcp_port,
                                );
                            }
                            emit_task_updated(&db, &app, task_id);
                            app.emit("task:test_completed", &serde_json::json!({"taskId": task_id, "verdict": "reject", "summary": summary, "autoRevision": rev_num})).ok();
                        } else {
                            // Max auto-revisions reached — leave in testing for manual review
                            tasks::add_log(
                                &db,
                                task_id,
                                &format!(
                                    "Auto-revision limit ({}) reached. Leaving for manual review.",
                                    max_revisions
                                ),
                                "error",
                                None,
                            );
                            app.emit("task:test_completed", &serde_json::json!({"taskId": task_id, "verdict": "reject", "summary": summary, "maxRevisionsReached": true})).ok();
                            emit_task_updated(&db, &app, task_id);
                        }
                    }
                }
                None => {
                    tasks::add_log(
                        &db,
                        task_id,
                        "Auto-test: Could not parse test report, leaving for manual review.",
                        "info",
                        None,
                    );
                    app.emit(
                        "task:test_completed",
                        &serde_json::json!({"taskId": task_id, "verdict": "unknown"}),
                    )
                    .ok();
                }
            }
        } else {
            tasks::add_log(
                &db,
                task_id,
                &format!("Auto-test: Process exited with code {}.", status),
                "error",
                None,
            );
            app.emit(
                "task:test_completed",
                &serde_json::json!({"taskId": task_id, "verdict": "error"}),
            )
            .ok();
        }
    });
}

fn extract_test_report(text: &str) -> Option<serde_json::Value> {
    // Find the last JSON block containing "verdict" — may be multi-line
    // Strategy 1: find complete JSON object with brace matching
    let search = text.as_bytes();
    let mut best: Option<serde_json::Value> = None;
    let mut i = 0;
    while i < search.len() {
        if search[i] == b'{' {
            let start = i;
            let mut depth = 0;
            let mut j = i;
            while j < search.len() {
                if search[j] == b'{' {
                    depth += 1;
                }
                if search[j] == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if depth == 0 && j < search.len() {
                let candidate = &text[start..=j];
                if candidate.contains("verdict") {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(candidate) {
                        if v.get("verdict").is_some() {
                            best = Some(v);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn agent_settings(
        model: &str,
        effort: &str,
        permission_mode: &str,
        allowed_tools: &str,
    ) -> crate::db::flow_agents::FlowAgent {
        crate::db::flow_agents::FlowAgent {
            id: 9,
            project_id: Some(1),
            name: "Builder".into(),
            description: String::new(),
            color: "#123456".into(),
            avatar_seed: String::new(),
            prompt: String::new(),
            model: model.into(),
            thinking_effort: effort.into(),
            permission_mode: permission_mode.into(),
            allowed_tools: allowed_tools.into(),
            skills: vec![],
            mcp_servers: serde_json::json!({}),
            memory: String::new(),
            memory_updated_at: None,
            created_at: None,
            updated_at: None,
        }
    }

    fn allowed_tool_values(args: &[String]) -> Vec<String> {
        args.windows(2)
            .filter(|pair| pair[0] == "--allowedTools")
            .map(|pair| pair[1].clone())
            .collect()
    }

    #[test]
    fn task_values_beat_agent_values_and_agent_permissions_beat_project_permissions() {
        let agent = agent_settings("sonnet", "medium", "allow-tools", "Read,Edit");
        let effective =
            resolve_agent_settings(Some("opus"), Some("high"), Some(&agent), "auto-accept", "");

        assert_eq!(effective.model, "opus");
        assert_eq!(effective.effort, "high");
        assert_eq!(effective.permission_mode, "allow-tools");
        assert_eq!(effective.allowed_tools, "Read,Edit");
    }

    #[test]
    fn inherit_keeps_project_permissions() {
        let agent = agent_settings("sonnet", "medium", "inherit", "Read");
        let effective = resolve_agent_settings(None, None, Some(&agent), "default", "Bash");

        assert_eq!(effective.permission_mode, "default");
        assert_eq!(effective.allowed_tools, "Bash");
    }

    #[test]
    fn sidecar_wins_mcp_name_conflicts() {
        let extra = serde_json::json!({
            "claude-board": {"command": "wrong"},
            "gitlab": {"command": "gitlab-mcp"}
        });

        let merged = merge_claude_mcp_servers("/sidecar.js", 4000, Some(&extra));

        assert_eq!(merged["mcpServers"]["claude-board"]["command"], "node");
        assert_eq!(merged["mcpServers"]["gitlab"]["command"], "gitlab-mcp");
    }

    #[test]
    fn allow_tools_adds_selected_skill_patterns_once() {
        let args = build_claude_args(
            "work",
            "sonnet",
            "medium",
            "allow-tools",
            "Read,Skill(review)",
            &["review".into(), "security".into()],
            None,
            4000,
            None,
            &[],
        );

        assert_eq!(
            allowed_tool_values(&args),
            vec!["Read", "Skill(review)", "Skill(security)"]
        );
    }

    #[test]
    fn an_empty_allow_list_never_grants_unrestricted_access() {
        let args = build_claude_args(
            "work",
            "sonnet",
            "medium",
            "allow-tools",
            "",
            &[],
            None,
            4000,
            None,
            &[],
        );

        assert!(!args.contains(&"--dangerously-skip-permissions".to_string()));
    }

    fn git(args: &[&str], dir: &Path) -> bool {
        let mut cmd = crate::child_env::command("git");
        cmd.args(args)
            .current_dir(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.output().map(|o| o.status.success()).unwrap_or(false)
    }

    /// Build a throwaway repo with a `main` branch holding one commit. `suffix`
    /// keeps concurrently running tests out of each other's directories.
    fn repo(suffix: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "cb-runner-branch-{}-{}",
            std::process::id(),
            suffix
        ));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        assert!(git(&["init", "--quiet"], &root));
        // A repo with no committer identity cannot commit, and CI images often
        // have no global one.
        git(&["config", "user.email", "test@example.com"], &root);
        git(&["config", "user.name", "Test"], &root);
        std::fs::write(root.join("seed.txt"), "seed\n").unwrap();
        git(&["add", "."], &root);
        assert!(git(&["commit", "--quiet", "-m", "seed"], &root));
        // `git init` picks the default branch name from the host's config, so
        // normalise it rather than assuming `main`.
        git(&["branch", "-M", "main"], &root);
        root
    }

    fn commit_on(root: &Path, branch: &str, file: &str) {
        assert!(git(&["checkout", "--quiet", "-b", branch], root));
        std::fs::write(root.join(file), "work\n").unwrap();
        git(&["add", "."], root);
        assert!(git(&["commit", "--quiet", "-m", "work"], root));
        git(&["checkout", "--quiet", "main"], root);
    }

    /// A task worktree at the conventional path, holding one uncommitted file.
    fn seed_task_worktree(root: &Path, task_id: i64) -> PathBuf {
        let wt = root.join(".worktrees").join(format!("task-{}", task_id));
        assert!(git(
            &[
                "worktree",
                "add",
                "-b",
                &format!("feature/task-{}", task_id),
                &wt.to_string_lossy(),
                "main",
            ],
            root,
        ));
        wt
    }

    #[test]
    fn resuming_reuses_the_existing_worktree() {
        // The whole point: the agent's uncommitted work must survive the resume.
        let root = repo("resume-worktree");
        let wt = seed_task_worktree(&root, 42);
        std::fs::write(wt.join("in-flight.txt"), "unfinished work\n").unwrap();

        let dir = resolve_resume_dir(42, &root.to_string_lossy());

        assert_eq!(dir, wt.to_string_lossy());
        assert!(wt.join("in-flight.txt").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_worktree_is_found_after_a_restart_loses_the_in_memory_record() {
        // TASK_WORKTREES only knows what this process created, so it is empty
        // after a restart — and a task blocked overnight is answered by a
        // different process from the one that made its worktree.
        let root = repo("resume-after-restart");
        let wt = seed_task_worktree(&root, 43);
        TASK_WORKTREES.lock().remove(&43);

        let dir = resolve_resume_dir(43, &root.to_string_lossy());

        assert_eq!(dir, wt.to_string_lossy());
        std::fs::remove_dir_all(&root).ok();
    }

    fn test_db() -> DbPool {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn);
        crate::db::schema::run_migrations(&conn);
        std::sync::Arc::new(Mutex::new(conn))
    }

    fn seed_flow_context(db: &DbPool, root: &Path, task_ids: &[i64]) -> (i64, i64, String) {
        {
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects(id,name,slug,working_dir,pr_base_branch,auto_branch)
                 VALUES(1,'Flow','flow',?1,'main',1)",
                rusqlite::params![root.to_string_lossy()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO flow_agents(id,project_id,name) VALUES(7,1,'Builder')",
                [],
            )
            .unwrap();
            for task_id in task_ids {
                conn.execute(
                    "INSERT INTO tasks(id,project_id,title,task_type,status,agent_id)
                     VALUES(?1,1,?2,'feature','backlog',7)",
                    rusqlite::params![task_id, format!("Task {task_id}")],
                )
                .unwrap();
            }
        }
        let trunk = "trunk/flow/session".to_string();
        assert!(git(&["branch", &trunk, "main"], root));
        let group_id = crate::db::task_groups::create(
            db,
            1,
            &trunk,
            "main",
            *task_ids.last().unwrap(),
            task_ids,
        )
        .unwrap();
        let graph = crate::db::flows::FlowGraph {
            nodes: task_ids
                .iter()
                .map(|task_id| crate::db::flows::FlowNode {
                    id: format!("n{task_id}"),
                    kind: "work".into(),
                    agent_id: 7,
                    title: format!("Task {task_id}"),
                    description: String::new(),
                    task_type: "feature".into(),
                    acceptance_criteria: String::new(),
                    model: String::new(),
                    thinking_effort: String::new(),
                    position: serde_json::Value::Null,
                })
                .collect(),
            edges: vec![],
            viewport: serde_json::Value::Null,
        };
        let run_id = crate::db::flows::create_run(db, None, 1, group_id, &graph).unwrap();
        for task_id in task_ids {
            crate::db::flows::add_run_node(db, run_id, &format!("n{task_id}"), *task_id, 7, "work")
                .unwrap();
        }
        let worktree = root
            .join(".worktrees")
            .join(format!("flow-a7-r{run_id}"))
            .to_string_lossy()
            .to_string();
        crate::db::flows::create_agent_session(db, run_id, 7, Some(&worktree)).unwrap();
        (run_id, group_id, worktree)
    }

    #[test]
    fn sequential_flow_tasks_reuse_one_worktree_and_session() {
        let root = repo("flow-agent-worktree");
        let db = test_db();
        let (run_id, _, worktree) = seed_flow_context(&db, &root, &[1201, 1202]);
        let project = projects::get_by_id(&db, 1).unwrap();
        let first = tasks::get_by_id(&db, 1201).unwrap();
        let (first_dir, first_branch) = ensure_flow_agent_worktree(&first, &project, &db).unwrap();
        assert_eq!(first_dir, worktree);
        std::fs::write(Path::new(&first_dir).join("from-first.txt"), "shared\n").unwrap();
        assert!(git(&["add", "."], Path::new(&first_dir)));
        assert!(git(
            &["commit", "--quiet", "-m", "first"],
            Path::new(&first_dir)
        ));
        crate::db::tasks::update_claude_session(&db, 1201, "session-one");
        park_flow_agent_worktree(1201, &db, false);
        assert_eq!(
            crate::db::flows::get_agent_session(&db, run_id, 7)
                .unwrap()
                .claude_session_id
                .as_deref(),
            Some("session-one")
        );
        assert!(git(&["checkout", "--quiet", "trunk/flow/session"], &root));
        assert!(git(
            &[
                "merge",
                "--quiet",
                "--no-edit",
                first_branch.as_deref().unwrap()
            ],
            &root
        ));
        assert!(git(&["checkout", "--quiet", "main"], &root));

        let second = tasks::get_by_id(&db, 1202).unwrap();
        let (second_dir, _) = ensure_flow_agent_worktree(&second, &project, &db).unwrap();
        assert_eq!(second_dir, worktree);
        assert!(Path::new(&second_dir).join("from-first.txt").exists());
        park_flow_agent_worktree(1202, &db, false);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_dirty_flow_worktree_is_stashed_before_the_next_task() {
        let root = repo("flow-agent-dirty");
        let db = test_db();
        let (_, _, worktree) = seed_flow_context(&db, &root, &[1211, 1212]);
        let project = projects::get_by_id(&db, 1).unwrap();
        let first = tasks::get_by_id(&db, 1211).unwrap();
        ensure_flow_agent_worktree(&first, &project, &db).unwrap();
        std::fs::write(Path::new(&worktree).join("dirty.txt"), "unfinished\n").unwrap();
        park_flow_agent_worktree(1211, &db, false);

        let second = tasks::get_by_id(&db, 1212).unwrap();
        ensure_flow_agent_worktree(&second, &project, &db).unwrap();

        let status = run_git(&worktree, &["status", "--porcelain"]).unwrap();
        let stashes = run_git(&worktree, &["stash", "list"]).unwrap();
        assert!(status.is_empty());
        assert!(stashes.contains("agent recovery"));
        park_flow_agent_worktree(1212, &db, false);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Both types derive Deserialize, and serde leaves absent `Option` fields as
    /// `None`, so only the required columns need naming.
    fn task_json(id: i64, revisions: i64) -> tasks::Task {
        serde_json::from_value(serde_json::json!({
            "id": id, "project_id": 1, "title": "Add auth",
            "revision_count": revisions,
        }))
        .unwrap()
    }

    fn project_json(base: &str) -> projects::Project {
        serde_json::from_value(serde_json::json!({
            "id": 1, "name": "B", "slug": "b", "working_dir": "/repo",
            "auto_branch": 1, "pr_base_branch": base,
        }))
        .unwrap()
    }

    #[test]
    fn isolation_failure_never_falls_back_to_the_shared_checkout() {
        let dir = std::env::temp_dir().join(format!("cb-runner-not-git-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let result = ensure_task_worktree(
            &task_json(900, 0),
            &dir.to_string_lossy(),
            &project_json("main"),
            &test_db(),
        );
        assert!(result.is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn guarded_rebase_fast_forwards_base_and_restores_the_checkout() {
        let root = repo("guarded-rebase");
        commit_on(&root, "feature/task-901-change", "change.txt");

        rebase_branch_into_base(
            901,
            "feature/task-901-change",
            "main",
            &root.to_string_lossy(),
            None,
        )
        .unwrap();

        assert_eq!(
            current_branch(&root.to_string_lossy()).as_deref(),
            Some("main")
        );
        assert!(root.join("change.txt").exists());
        assert!(branch_is_merged_into(
            "feature/task-901-change",
            "main",
            &root.to_string_lossy()
        ));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn one_task_provisions_an_isolated_worktree_in_every_target_repository() {
        let frontend = repo("change-set-frontend");
        let backend = repo("change-set-backend");
        let db = test_db();
        {
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects(id,name,slug,working_dir) VALUES(1,'Chat','chat',?1)",
                rusqlite::params![frontend.to_string_lossy()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO tasks(id,project_id,title,task_type,revision_count) VALUES(980,1,'Add reactions','feature',0)",
                [],
            ).unwrap();
        }
        let roots = crate::db::workspaces::replace_roots(
            &db,
            1,
            &[
                crate::db::workspaces::WorkspaceRootInput {
                    id: None,
                    path: frontend.to_string_lossy().to_string(),
                    label: Some("Frontend".into()),
                    is_primary: Some(true),
                    access_mode: Some("write".into()),
                    sort_order: Some(0),
                    max_concurrent: Some(0),
                },
                crate::db::workspaces::WorkspaceRootInput {
                    id: None,
                    path: backend.to_string_lossy().to_string(),
                    label: Some("Backend".into()),
                    is_primary: Some(false),
                    access_mode: Some("write".into()),
                    sort_order: Some(1),
                    max_concurrent: Some(0),
                },
            ],
            &frontend.to_string_lossy(),
        )
        .unwrap();
        crate::db::workspaces::set_task_workspace(&db, 980, &[roots[0].id, roots[1].id], &[])
            .unwrap();
        let task = tasks::get_by_id(&db, 980).unwrap();
        let project = projects::get_by_id(&db, 1).unwrap();

        let (primary, additional, branch) = ensure_task_change_set(&task, &project, &db).unwrap();
        let frontend = std::fs::canonicalize(&frontend).unwrap();
        let backend = std::fs::canonicalize(&backend).unwrap();

        assert!(
            primary.starts_with(frontend.to_string_lossy().as_ref()),
            "coordinating worktree {primary} should belong to {} (targets: {:?})",
            frontend.display(),
            crate::db::workspaces::task_target_roots(&db, 980)
                .into_iter()
                .map(|root| root.path)
                .collect::<Vec<_>>()
        );
        assert_eq!(additional.len(), 1);
        assert!(additional[0].starts_with(backend.to_string_lossy().as_ref()));
        assert_eq!(branch.as_deref(), Some("feature/task-980-add-reactions"));
        assert_eq!(crate::db::git_resources::for_task_all(&db, 980).len(), 2);
        TASK_WORKTREES.lock().remove(&980);
        std::fs::remove_dir_all(&frontend).ok();
        std::fs::remove_dir_all(&backend).ok();
    }

    /// Inserts the project and task rows the group tables have foreign keys on.
    fn seed_rows(db: &DbPool, task_id: i64) {
        let conn = db.lock();
        conn.execute(
            "INSERT OR IGNORE INTO projects (id,name,slug,working_dir)
             VALUES (1,'B','b','/repo')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO tasks (id,project_id,title,status)
             VALUES (?1,1,'Add auth','backlog')",
            rusqlite::params![task_id],
        )
        .unwrap();
    }

    fn commit_on_branch(root: &Path, branch: &str, file: &str, body: &str) {
        assert!(git(&["checkout", "--quiet", branch], root));
        std::fs::write(root.join(file), body).unwrap();
        git(&["add", "."], root);
        assert!(git(&["commit", "--quiet", "-m", file], root));
        assert!(git(&["checkout", "--quiet", "main"], root));
    }

    #[test]
    fn a_grouped_task_branches_from_the_trunk_so_it_can_see_its_dependencies() {
        // The assertion this whole plan exists for: a dependent task's checkout
        // contains its dependency's code, so no agent has to find and merge
        // sibling branches by hand.
        let root = repo("worktree-trunk");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/g", "main"], &root));
        commit_on_branch(&root, "trunk/feature/g", "dep.txt", "from the dependency\n");
        let db = test_db();
        seed_rows(&db, 50);
        crate::db::task_groups::create(&db, 1, "trunk/feature/g", "main", 50, &[50]).unwrap();

        let (effective_dir, branch) =
            ensure_task_worktree(&task_json(50, 0), &dir, &project_json("main"), &db).unwrap();

        assert!(
            Path::new(&effective_dir).join("dep.txt").exists(),
            "the dependency's work is missing from {effective_dir}"
        );
        assert!(branch.is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_ungrouped_task_still_branches_from_the_base() {
        let root = repo("worktree-no-group");
        let dir = root.to_string_lossy().to_string();
        // A trunk exists in the repo but this task is not in its group.
        assert!(git(&["branch", "trunk/feature/other", "main"], &root));
        commit_on_branch(&root, "trunk/feature/other", "other.txt", "not mine\n");
        let db = test_db();
        seed_rows(&db, 51);

        let (effective_dir, _) =
            ensure_task_worktree(&task_json(51, 0), &dir, &project_json("main"), &db).unwrap();

        // Picking up an unrelated group's trunk would drag its work into this task.
        assert!(!Path::new(&effective_dir).join("other.txt").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_finished_group_does_not_send_a_task_to_a_deleted_trunk() {
        let root = repo("worktree-finished-group");
        let dir = root.to_string_lossy().to_string();
        let db = test_db();
        seed_rows(&db, 52);
        let group = crate::db::task_groups::create(&db, 1, "trunk/feature/gone", "main", 52, &[52])
            .unwrap();
        // The group landed and its trunk was deleted; the branch never existed here.
        crate::db::task_groups::finish(&db, group, crate::db::task_groups::STATUS_COMPLETED)
            .unwrap();

        let (effective_dir, branch) =
            ensure_task_worktree(&task_json(52, 0), &dir, &project_json("main"), &db).unwrap();

        // Falling back to the base is what keeps this working; branching from a ref
        // that is gone drops the task into the shared working directory instead.
        assert!(effective_dir.contains("task-52"), "got {effective_dir}");
        assert!(branch.is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_grouped_revision_still_reuses_its_worktree_rather_than_rebuilding_from_the_trunk() {
        let root = repo("worktree-group-revision");
        let dir = root.to_string_lossy().to_string();
        let wt = seed_task_worktree(&root, 53);
        std::fs::write(wt.join("in-flight.txt"), "unfinished\n").unwrap();
        TASK_WORKTREES.lock().remove(&53);
        assert!(git(&["branch", "trunk/feature/r", "main"], &root));
        let db = test_db();
        seed_rows(&db, 53);
        crate::db::task_groups::create(&db, 1, "trunk/feature/r", "main", 53, &[53]).unwrap();

        let (effective_dir, _) =
            ensure_task_worktree(&task_json(53, 1), &dir, &project_json("main"), &db).unwrap();

        // Group membership must not reintroduce the rebuild that destroys work: a
        // revision continues where it left off, trunk or no trunk.
        assert_eq!(effective_dir, wt.to_string_lossy());
        assert!(wt.join("in-flight.txt").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_base_falls_back_only_when_there_is_no_trunk() {
        assert_eq!(
            resolve_task_base(Some("trunk/feature/g"), "main"),
            "trunk/feature/g"
        );
        assert_eq!(resolve_task_base(None, "main"), "main");
    }

    /// Branches `branch` off `from`, commits `file` on it, and returns to main.
    fn commit_on_from(root: &Path, branch: &str, file: &str, from: &str) {
        assert!(git(&["checkout", "--quiet", "-b", branch, from], root));
        std::fs::write(root.join(file), "work\n").unwrap();
        git(&["add", "."], root);
        assert!(git(&["commit", "--quiet", "-m", file], root));
        assert!(git(&["checkout", "--quiet", "main"], root));
    }

    #[test]
    fn a_grouped_task_merges_into_the_trunk_and_leaves_base_alone() {
        let root = repo("cleanup-trunk");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/t", "main"], &root));
        commit_on_from(&root, "feature/member", "m.txt", "trunk/feature/t");
        let base_before = rev_parse(&root, "main");

        let outcome = cleanup_task_branch_in(
            &task(9100, "feature/member"),
            &dir,
            &project_with_merge(&dir, 1),
            Some("trunk/feature/t"),
        );

        assert_eq!(
            outcome,
            BranchCleanup::Merged {
                branch: "feature/member".into(),
                base: "trunk/feature/t".into(),
            }
        );
        assert!(file_on(&root, "trunk/feature/t", "m.txt").is_some());
        // Only the group's target task is allowed to move the base branch.
        assert_eq!(rev_parse(&root, "main"), base_before);
        assert!(!branch_exists(&root, "feature/member"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_grouped_task_merges_into_its_trunk_even_with_auto_merge_off() {
        let root = repo("cleanup-trunk-no-automerge");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/n", "main"], &root));
        commit_on_from(&root, "feature/member2", "m2.txt", "trunk/feature/n");

        // auto_merge is off, which is the shipped default.
        let outcome = cleanup_task_branch_in(
            &task(9101, "feature/member2"),
            &dir,
            &project(&dir),
            Some("trunk/feature/n"),
        );

        // Landing on the trunk is what the group is *for*: the next task in the
        // chain branches from it and has to see this work. Gating that behind
        // auto_merge would leave every dependent task building on nothing.
        assert!(
            file_on(&root, "trunk/feature/n", "m2.txt").is_some(),
            "got {outcome:?}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_ungrouped_task_still_needs_auto_merge_to_land_anywhere() {
        let root = repo("cleanup-ungrouped");
        let dir = root.to_string_lossy().to_string();
        commit_on_from(&root, "feature/solo", "s.txt", "main");

        let outcome =
            cleanup_task_branch_in(&task(9102, "feature/solo"), &dir, &project(&dir), None);

        // Unchanged behaviour outside a group: nothing moves the base branch on its
        // own, and the branch is kept because its commits live nowhere else.
        assert!(matches!(outcome, BranchCleanup::KeptUnmerged { .. }));
        assert!(branch_exists(&root, "feature/solo"));
        assert!(file_on(&root, "main", "s.txt").is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_conflicting_trunk_merge_keeps_the_task_branch() {
        let root = repo("cleanup-trunk-conflict");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/c", "main"], &root));
        // Both the trunk and the member touch the same file.
        assert!(git(&["checkout", "--quiet", "trunk/feature/c"], &root));
        commit_file(&root, "shared.txt", "trunk side\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));
        assert!(git(
            &["checkout", "--quiet", "-b", "feature/conflict", "main"],
            &root
        ));
        commit_file(&root, "shared.txt", "member side\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));

        let outcome = cleanup_task_branch_in(
            &task(9103, "feature/conflict"),
            &dir,
            &project_with_merge(&dir, 1),
            Some("trunk/feature/c"),
        );

        // The member's work exists nowhere else, so a refused merge must keep it.
        assert!(matches!(outcome, BranchCleanup::KeptMergeRefused { .. }));
        assert!(branch_exists(&root, "feature/conflict"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_task_whose_branch_is_its_own_trunk_is_left_alone() {
        let root = repo("cleanup-trunk-self");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/s", "main"], &root));

        let outcome = cleanup_task_branch_in(
            &task(9104, "trunk/feature/s"),
            &dir,
            &project_with_merge(&dir, 1),
            Some("trunk/feature/s"),
        );

        // Merging a branch into itself and then deleting it would take the group's
        // integration branch with it.
        assert_eq!(outcome, BranchCleanup::Skipped);
        assert!(branch_exists(&root, "trunk/feature/s"));
        std::fs::remove_dir_all(&root).ok();
    }

    fn set_task_status(db: &DbPool, id: i64, status: &str) {
        db.lock()
            .execute(
                "UPDATE tasks SET status=?2 WHERE id=?1",
                rusqlite::params![id, status],
            )
            .unwrap();
    }

    #[test]
    fn the_target_task_lands_the_trunk_on_base() {
        let root = repo("group-finish");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/f", "main"], &root));
        commit_on_branch(&root, "trunk/feature/f", "all.txt", "group work\n");
        let db = test_db();
        seed_rows(&db, 60);
        set_task_status(&db, 60, "done");
        crate::db::task_groups::create(&db, 1, "trunk/feature/f", "main", 60, &[60]).unwrap();

        let outcome = finish_group_if_complete(&db, 60, &dir, &project_with_merge(&dir, 1))
            .expect("should land");

        assert!(
            matches!(outcome, BranchCleanup::Merged { .. }),
            "{outcome:?}"
        );
        assert!(file_on(&root, "main", "all.txt").is_some());
        // The trunk has served its purpose and its commits are on the base.
        assert!(!branch_exists(&root, "trunk/feature/f"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_trunk_waits_for_a_hand_when_auto_merge_is_off() {
        let root = repo("group-nomerge");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/w", "main"], &root));
        commit_on_branch(&root, "trunk/feature/w", "w.txt", "group work\n");
        let db = test_db();
        seed_rows(&db, 70);
        set_task_status(&db, 70, "done");
        let group =
            crate::db::task_groups::create(&db, 1, "trunk/feature/w", "main", 70, &[70]).unwrap();

        let outcome = finish_group_if_complete(&db, 70, &dir, &project_with_merge(&dir, 0))
            .expect("the group still closes");

        // Auto Merge off means the base branch does not move, for a run exactly as
        // for a single task. Moving it anyway would land work the user had asked to
        // keep off their base branch.
        assert!(
            matches!(outcome, BranchCleanup::KeptGroupTrunk { .. }),
            "{outcome:?}"
        );
        assert!(file_on(&root, "main", "w.txt").is_none());
        // The work has to still be somewhere, and reachable by name.
        assert!(branch_exists(&root, "trunk/feature/w"));
        assert_eq!(
            file_on(&root, "trunk/feature/w", "w.txt").as_deref(),
            Some("group work\n")
        );
        // Completed, not failed: nothing went wrong.
        assert_eq!(
            crate::db::task_groups::get(&db, group).unwrap().status,
            crate::db::task_groups::STATUS_COMPLETED
        );
        assert!(crate::db::task_groups::members(&db, group).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_member_that_could_not_reach_the_trunk_stops_the_run() {
        let root = repo("group-stop");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/st", "main"], &root));
        // The member's branch and the trunk change the same line, so the member's
        // work cannot reach the trunk.
        commit_on_branch(&root, "trunk/feature/st", "shared.txt", "trunk side\n");
        assert!(git(&["checkout", "--quiet", "-b", "feature/st"], &root));
        commit_file(&root, "shared.txt", "member side\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        seed_rows(&db, 71);
        seed_rows(&db, 72);
        set_task_status(&db, 71, "done");
        let group =
            crate::db::task_groups::create(&db, 1, "trunk/feature/st", "main", 72, &[71, 72])
                .unwrap();

        let outcome = cleanup_task_branch(
            &task(71, "feature/st"),
            &dir,
            &project_with_merge(&dir, 1),
            &db,
        );
        let stopped = stop_group_after_failed_merge(&db, None, 71, &outcome);

        assert!(
            stopped,
            "a refused trunk merge has to stop the run: {outcome:?}"
        );
        // The generic refusal line is suppressed once this has been said, so this
        // message has to carry everything that one would have: which branch, which
        // trunk, why, and that nothing was thrown away.
        let logged: String = db
            .lock()
            .query_row(
                "SELECT message FROM task_logs WHERE task_id=71 ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(logged.contains("feature/st"), "{logged}");
        assert!(logged.contains("trunk/feature/st"), "{logged}");
        assert!(logged.contains("conflict"), "{logged}");
        assert!(logged.contains("still holds its commits"), "{logged}");
        // Stopped, not failed: the run is waiting on a person rather than over.
        assert_eq!(
            crate::db::task_groups::get(&db, group).unwrap().status,
            crate::db::task_groups::STATUS_STOPPED
        );
        // Membership survives, because that is what tells the board which cards are
        // stranded and what resolving the run has to act on.
        assert_eq!(crate::db::task_groups::members(&db, group), vec![71, 72]);
        // What the task:updated payload for each member carries. The stop emits one per
        // member — an assertion a test cannot make without a Tauri app — and this is the
        // half that can be checked: every card has something to render, including the
        // one whose merge was refused and the one that never started.
        for member in crate::db::task_groups::members(&db, group) {
            let ui = crate::db::tasks::get_for_ui(&db, member).unwrap();
            assert!(ui.run_stopped, "task {member} would render no marker");
            assert_eq!(ui.trunk_branch.as_deref(), Some("trunk/feature/st"));
        }
        // Task 72 was going to build on work that is not on the trunk. Nothing may
        // start it as part of this run.
        assert!(crate::db::task_groups::for_task(&db, 72).is_none());
        // Its work still belongs on the trunk if it is ever run by hand.
        assert_eq!(
            crate::db::task_groups::trunk_for_task(&db, 72).as_deref(),
            Some("trunk/feature/st")
        );
        // And the trunk must not land later either, however 72 ends up finishing.
        set_task_status(&db, 72, "done");
        assert!(finish_group_if_complete(&db, 72, &dir, &project_with_merge(&dir, 1)).is_none());
        // Both sides of the failed merge still hold their commits.
        assert!(branch_exists(&root, "feature/st"));
        assert!(branch_exists(&root, "trunk/feature/st"));
        std::fs::remove_dir_all(&root).ok();
    }

    fn set_task_branch(db: &DbPool, id: i64, branch: &str) {
        db.lock()
            .execute(
                "UPDATE tasks SET branch_name=?2 WHERE id=?1",
                rusqlite::params![id, branch],
            )
            .unwrap();
    }

    /// A stopped run over one member, with `branch` recorded against it.
    fn stopped_run(
        db: &DbPool,
        task_id: i64,
        trunk: &str,
        branch: &str,
    ) -> crate::db::task_groups::TaskGroup {
        seed_rows(db, task_id);
        set_task_status(db, task_id, "done");
        set_task_branch(db, task_id, branch);
        let gid =
            crate::db::task_groups::create(db, 1, trunk, "main", task_id, &[task_id]).unwrap();
        crate::db::task_groups::set_status(db, gid, crate::db::task_groups::STATUS_STOPPED)
            .unwrap();
        crate::db::task_groups::get(db, gid).unwrap()
    }

    /// A stopped run over several members, each seeded with a status and a branch.
    /// The first is the group's target.
    fn stopped_run_over(
        db: &DbPool,
        trunk: &str,
        members: &[(i64, &str, &str)],
    ) -> crate::db::task_groups::TaskGroup {
        for (id, status, branch) in members {
            seed_rows(db, *id);
            set_task_status(db, *id, status);
            set_task_branch(db, *id, branch);
        }
        let ids: Vec<i64> = members.iter().map(|(id, _, _)| *id).collect();
        let gid = crate::db::task_groups::create(db, 1, trunk, "main", ids[0], &ids).unwrap();
        crate::db::task_groups::set_status(db, gid, crate::db::task_groups::STATUS_STOPPED)
            .unwrap();
        crate::db::task_groups::get(db, gid).unwrap()
    }

    #[test]
    fn the_refused_branch_of_a_done_member_is_unresolved() {
        let root = repo("unresolved-refused");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/u", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        let db = test_db();
        let group = stopped_run_over(&db, "trunk/feature/u", &[(90, "done", "feature/x")]);

        // The debt the stop was about: a finished member whose commits never
        // reached the trunk.
        assert_eq!(
            unresolved_member_branches(&db, &group, &dir),
            vec!["feature/x".to_string()]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_branch_the_user_merged_by_hand_is_already_resolved() {
        let root = repo("unresolved-byhand");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/b", "main"], &root));
        commit_on(&root, "feature/b", "b.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/b"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/b"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = stopped_run_over(&db, "trunk/feature/b", &[(91, "done", "feature/b")]);

        // The same predicate remerge_stopped_members skips on, which is what lets
        // Carry on and Resolve agree about whether there is anything left to do.
        assert!(unresolved_member_branches(&db, &group, &dir).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_in_flight_members_branch_is_not_up_for_resolving() {
        let root = repo("unresolved-inflight");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/i", "main"], &root));
        commit_on(&root, "feature/i", "i.txt");
        let db = test_db();
        let group = stopped_run_over(&db, "trunk/feature/i", &[(92, "in_progress", "feature/i")]);

        // Its branch exists and is unmerged, but nothing refused it — its merge is
        // attempted at done and not before. Handing it to a resolution would land
        // half-finished, unreviewed work on the trunk.
        assert!(unresolved_member_branches(&db, &group, &dir).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_resolve_tasks_own_branch_is_not_part_of_the_debt() {
        let root = repo("unresolved-self");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/s", "main"], &root));
        commit_on(&root, "feature/s", "s.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/s"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/s"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        commit_on(&root, "feature/resolve", "r.txt");
        let db = test_db();
        let group = stopped_run_over(
            &db,
            "trunk/feature/s",
            &[(93, "done", "feature/s"), (94, "done", "feature/resolve")],
        );
        crate::db::task_groups::set_resolve_task(&db, group.id, 94).unwrap();
        let group = crate::db::task_groups::get(&db, group.id).unwrap();

        // This is asked at verification time, when the resolve task is done and its
        // branch has not landed yet. Counting it would make every resolution list
        // itself as debt and no resolution could ever verify.
        assert!(unresolved_member_branches(&db, &group, &dir).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_deleted_branch_has_nothing_left_to_resolve() {
        let root = repo("unresolved-gone");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/d", "main"], &root));
        commit_on(&root, "feature/d", "d.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/d"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/d"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        assert!(git(&["branch", "-D", "feature/d"], &root));
        let db = test_db();
        let group = stopped_run_over(&db, "trunk/feature/d", &[(95, "done", "feature/d")]);

        // The normal end state of a member that merged. merge-base cannot answer
        // for a ref that no longer resolves, so it is skipped before it is asked.
        assert!(unresolved_member_branches(&db, &group, &dir).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    /// A stopped run whose resolve task is `r`, with `r` done on `resolve_branch`.
    /// `debt` is the member that finished but never reached the trunk.
    fn run_awaiting_resolution(
        db: &DbPool,
        trunk: &str,
        debt: (i64, &str),
        resolve: (i64, &str),
    ) -> crate::db::task_groups::TaskGroup {
        let group = stopped_run_over(db, trunk, &[(debt.0, "done", debt.1)]);
        seed_rows(db, resolve.0);
        set_task_status(db, resolve.0, "done");
        set_task_branch(db, resolve.0, resolve.1);
        crate::db::task_groups::add_member(db, group.id, resolve.0).unwrap();
        crate::db::task_groups::set_resolve_task(db, group.id, resolve.0).unwrap();
        crate::db::task_groups::get(db, group.id).unwrap()
    }

    /// Give the project row a working directory, so report/resume paths that look it
    /// up find the test repository.
    fn set_project_dir(db: &DbPool, dir: &str) {
        db.lock()
            .execute(
                "UPDATE projects SET working_dir=?1 WHERE id=1",
                rusqlite::params![dir],
            )
            .unwrap();
    }

    #[test]
    fn a_resolution_without_the_refused_branch_is_quarantined_off_the_trunk() {
        // The `git checkout --ours`-shaped cheat: the resolve branch carries a commit
        // that edits the conflicted file but has no merge, so feature/x is not an
        // ancestor of it. Landing this would put the look-alike on the trunk, and
        // fixing it by hand afterwards would mean merging feature/x into a trunk that
        // now conflicts with it. This test is the reason the gate exists.
        let root = repo("gate-reject");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/g", "main"], &root));
        commit_on(&root, "feature/x", "shared.txt");
        assert!(git(
            &["checkout", "--quiet", "-b", "resolve/g", "trunk/feature/g"],
            &root
        ));
        commit_file(&root, "shared.txt", "looks resolved\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/g",
            (100, "feature/x"),
            (101, "resolve/g"),
        );

        let outcome = cleanup_task_branch(&task(101, "resolve/g"), &dir, &project(&dir), &db);

        assert!(
            matches!(&outcome, BranchCleanup::KeptResolutionRejected { missing, .. }
                if missing == &vec!["feature/x".to_string()]),
            "{outcome:?}"
        );
        // The two things that make a rejection harmless: the work is still readable,
        // and the trunk is exactly where it was.
        assert!(branch_exists(&root, "resolve/g"));
        assert!(file_on(&root, "trunk/feature/g", "shared.txt").is_none());
        assert_eq!(group.resolve_task_id, Some(101));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_true_resolution_lands_on_the_trunk_like_any_members_work() {
        let root = repo("gate-pass");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/p", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        assert!(git(
            &["checkout", "--quiet", "-b", "resolve/p", "trunk/feature/p"],
            &root
        ));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/x"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        run_awaiting_resolution(
            &db,
            "trunk/feature/p",
            (102, "feature/x"),
            (103, "resolve/p"),
        );

        let outcome = cleanup_task_branch(&task(103, "resolve/p"), &dir, &project(&dir), &db);

        assert!(
            matches!(outcome, BranchCleanup::Merged { .. }),
            "{outcome:?}"
        );
        // Which is the whole point: the refused work is on the trunk now.
        assert!(file_on(&root, "trunk/feature/p", "x.txt").is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    /// A project with branch management on and Auto PR off — the shipped default,
    /// and the state in which a landed branch may be deleted.
    fn project_with_pr(working_dir: &str, auto_pr: i64) -> projects::Project {
        serde_json::from_value(serde_json::json!({
            "id": 1, "name": "p", "slug": "p", "working_dir": working_dir,
            "auto_branch": 1, "auto_pr": auto_pr, "auto_push": 0, "auto_merge": 0,
            "pr_base_branch": "main",
        }))
        .unwrap()
    }

    #[test]
    fn a_verified_resolution_takes_the_refused_branch_with_it() {
        // The refused branch was kept because it held the only copy of the work.
        // Once a resolution puts those commits on the trunk that reason is gone, and
        // nothing else revisits it — so it outlived the run that owned it.
        let root = repo("sweep-landed");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/sw", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/sw"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/x"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/sw",
            (120, "feature/x"),
            (121, "resolve/sw"),
        );

        let deleted = delete_landed_member_branches(&db, &group, &project_with_pr(&dir, 0));

        assert_eq!(deleted, vec!["feature/x".to_string()]);
        assert!(!branch_exists(&root, "feature/x"));
        // And the work is not lost — that is the whole precondition for deleting it.
        assert!(file_on(&root, "trunk/feature/sw", "x.txt").is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_branch_the_trunk_does_not_have_is_never_deleted() {
        // The rule that matters. Deleting a branch whose commits live nowhere else
        // strands them: the worktree is already gone, so the next gc collects them.
        // This is the shape of the bug that once destroyed a whole feature.
        let root = repo("sweep-unmerged");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/un", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/un",
            (122, "feature/x"),
            (123, "resolve/un"),
        );

        let deleted = delete_landed_member_branches(&db, &group, &project_with_pr(&dir, 0));

        assert!(deleted.is_empty(), "{deleted:?}");
        assert!(branch_exists(&root, "feature/x"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_open_pull_request_keeps_its_branch() {
        // With Auto PR on, cleanup_task_branch_in declines to delete anything for
        // exactly this reason: a branch with an open PR is still in use.
        let root = repo("sweep-pr");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/pr", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/pr"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/x"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/pr",
            (124, "feature/x"),
            (125, "resolve/pr"),
        );

        let deleted = delete_landed_member_branches(&db, &group, &project_with_pr(&dir, 1));

        assert!(deleted.is_empty(), "{deleted:?}");
        assert!(branch_exists(&root, "feature/x"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_verified_resolution_resumes_the_run() {
        let root = repo("resume-verified");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/v", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        // What the gate and the trunk merge leave behind: everything on the trunk.
        assert!(git(&["checkout", "--quiet", "trunk/feature/v"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/x"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        set_project_dir(&db, &dir);
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/v",
            (104, "feature/x"),
            (105, "resolve/v"),
        );

        resume_after_resolve(
            &db,
            None,
            105,
            &project(&dir),
            &BranchCleanup::Merged {
                branch: "resolve/v".into(),
                base: "trunk/feature/v".into(),
            },
        );

        assert_eq!(
            crate::db::task_groups::get(&db, group.id).unwrap().status,
            crate::db::task_groups::STATUS_ACTIVE
        );
        assert!(activity_types(&db).contains(&"run_resumed".to_string()));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_quarantined_resolution_keeps_the_run_stopped() {
        let root = repo("resume-quarantine");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/q", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/q",
            (106, "feature/x"),
            (107, "resolve/q"),
        );

        resume_after_resolve(
            &db,
            None,
            107,
            &project(&dir),
            &BranchCleanup::KeptResolutionRejected {
                branch: "resolve/q".into(),
                base: "trunk/feature/q".into(),
                missing: vec!["feature/x".into()],
            },
        );

        assert_eq!(
            crate::db::task_groups::get(&db, group.id).unwrap().status,
            crate::db::task_groups::STATUS_STOPPED
        );
        assert!(activity_types(&db).contains(&"resolve_rejected".to_string()));
        assert!(!activity_types(&db).contains(&"run_resumed".to_string()));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_resolution_that_could_not_reach_the_trunk_keeps_the_run_stopped() {
        // Its own merge was refused — an in-flight member landed on the trunk while
        // it worked, say. A stopped run cannot be stopped again, so nothing else
        // reports this; the run must simply not resume on a merge that did not happen.
        let root = repo("resume-refused");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/rf", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/rf",
            (108, "feature/x"),
            (109, "resolve/rf"),
        );

        resume_after_resolve(
            &db,
            None,
            109,
            &project(&dir),
            &BranchCleanup::KeptMergeRefused {
                branch: "resolve/rf".into(),
                base: "trunk/feature/rf".into(),
                refusal: MergeRefusal::Conflict,
            },
        );

        assert_eq!(
            crate::db::task_groups::get(&db, group.id).unwrap().status,
            crate::db::task_groups::STATUS_STOPPED
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_branch_refused_after_the_gate_still_blocks_the_resume() {
        // The gate and the resume condition are different checks at different times,
        // against different refs. Here a second member's branch was refused while the
        // resolution waited for review: the resolution is faithful and landed, and the
        // run is still not whole.
        let root = repo("resume-drift");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/dr", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        commit_on(&root, "feature/late", "late.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/dr"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/x"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = run_awaiting_resolution(
            &db,
            "trunk/feature/dr",
            (110, "feature/x"),
            (111, "resolve/dr"),
        );
        seed_rows(&db, 112);
        set_task_status(&db, 112, "done");
        set_task_branch(&db, 112, "feature/late");
        crate::db::task_groups::add_member(&db, group.id, 112).unwrap();

        resume_after_resolve(
            &db,
            None,
            111,
            &project(&dir),
            &BranchCleanup::Merged {
                branch: "resolve/dr".into(),
                base: "trunk/feature/dr".into(),
            },
        );

        assert_eq!(
            crate::db::task_groups::get(&db, group.id).unwrap().status,
            crate::db::task_groups::STATUS_STOPPED
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_ordinary_member_finishing_late_does_not_resume_the_run() {
        // A member in flight when the run stopped merges onto the trunk at done,
        // because trunk_for_task includes stopped runs. Here the run owes nothing
        // else — the refused branch was merged by hand while it sat stopped — so the
        // resolve-task comparison is the only thing between that routine landing and
        // a resume nobody asked for. Carrying on is the user's decision to make; they
        // may be about to abandon the run instead.
        let root = repo("resume-notmine");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/nm", "main"], &root));
        commit_on(&root, "feature/x", "x.txt");
        commit_on(&root, "feature/other", "other.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/nm"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/x"], &root));
        assert!(git(
            &["merge", "--no-ff", "--no-edit", "feature/other"],
            &root
        ));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = stopped_run_over(
            &db,
            "trunk/feature/nm",
            &[(113, "done", "feature/x"), (115, "done", "feature/other")],
        );
        assert!(
            unresolved_member_branches(&db, &group, &dir).is_empty(),
            "the run owes nothing, so only the comparison holds the resume"
        );

        resume_after_resolve(
            &db,
            None,
            115,
            &project(&dir),
            &BranchCleanup::Merged {
                branch: "feature/other".into(),
                base: "trunk/feature/nm".into(),
            },
        );

        assert_eq!(
            crate::db::task_groups::get(&db, group.id).unwrap().status,
            crate::db::task_groups::STATUS_STOPPED
        );
        // And the gate has no opinion about a task that is not a resolution.
        assert!(reject_unfaithful_resolution(
            &db,
            &task(115, "feature/other"),
            &dir,
            Some("trunk/feature/nm")
        )
        .is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    fn activity_types(db: &DbPool) -> Vec<String> {
        let conn = db.lock();
        let mut stmt = conn.prepare("SELECT event_type FROM activity_log").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.flatten().collect()
    }

    #[test]
    fn remerging_lands_a_member_branch_that_can_now_merge() {
        let root = repo("resume-remerge");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/r", "main"], &root));
        commit_on(&root, "feature/r", "r.txt");
        let db = test_db();
        let group = stopped_run(&db, 80, "trunk/feature/r", "feature/r");

        let outcome = remerge_stopped_members(&db, &group, &dir);

        assert!(
            matches!(outcome, RunResumeOutcome::Ready { .. }),
            "{outcome:?}"
        );
        assert!(file_on(&root, "trunk/feature/r", "r.txt").is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn remerging_skips_a_member_whose_branch_was_already_cleaned_up() {
        let root = repo("resume-gone");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/g", "main"], &root));
        commit_on(&root, "feature/g", "g.txt");
        // What a member that merged successfully leaves behind: its work on the trunk
        // and no branch. Every real run has at least one of these by the time it stops.
        assert!(git(&["checkout", "--quiet", "trunk/feature/g"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/g"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        assert!(git(&["branch", "-D", "feature/g"], &root));
        let db = test_db();
        let group = stopped_run(&db, 83, "trunk/feature/g", "feature/g");

        let outcome = remerge_stopped_members(&db, &group, &dir);

        // merge-base cannot answer for a ref that does not resolve, so this used to
        // report a conflict on a branch that was gone and whose work had landed.
        match outcome {
            RunResumeOutcome::Ready { merged } => assert!(merged.is_empty(), "{merged:?}"),
            other => panic!("expected readiness, got {other:?}"),
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn merging_a_branch_that_does_not_exist_says_so() {
        let root = repo("merge-unknown");
        let dir = root.to_string_lossy().to_string();

        // Reported as a conflict, this sent the user to resolve one that never existed.
        assert_eq!(
            merge_task_branch("feature/never-was", "main", &dir),
            Err(MergeRefusal::UnknownBranch)
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn remerging_reports_a_branch_that_still_conflicts() {
        let root = repo("resume-still");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/c", "main"], &root));
        commit_on_branch(&root, "trunk/feature/c", "shared.txt", "trunk side\n");
        assert!(git(&["checkout", "--quiet", "-b", "feature/c"], &root));
        commit_file(&root, "shared.txt", "member side\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = stopped_run(&db, 81, "trunk/feature/c", "feature/c");

        let outcome = remerge_stopped_members(&db, &group, &dir);

        // Carrying on into the same refusal would start the rest of the run against
        // work that is still not on the trunk.
        match outcome {
            RunResumeOutcome::StillRefused { branch, .. } => assert_eq!(branch, "feature/c"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn remerging_is_a_no_op_when_the_user_merged_by_hand() {
        let root = repo("resume-byhand");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/h", "main"], &root));
        commit_on(&root, "feature/h", "h.txt");
        assert!(git(&["checkout", "--quiet", "trunk/feature/h"], &root));
        assert!(git(&["merge", "--no-ff", "--no-edit", "feature/h"], &root));
        assert!(git(&["checkout", "--quiet", "main"], &root));
        let db = test_db();
        let group = stopped_run(&db, 82, "trunk/feature/h", "feature/h");

        let outcome = remerge_stopped_members(&db, &group, &dir);

        // The usual resolution. Reporting it as merged here would claim work this
        // call did not do, and the toast counts what it reports.
        match outcome {
            RunResumeOutcome::Ready { merged } => assert!(merged.is_empty(), "{merged:?}"),
            other => panic!("expected readiness, got {other:?}"),
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_refused_merge_onto_the_base_branch_does_not_stop_a_run() {
        // No merge is attempted here — the outcome under test is constructed — so
        // the repo exists only to give the group a plausible trunk to name.
        let root = repo("group-stop-base");
        assert!(git(&["branch", "trunk/feature/sb", "main"], &root));
        let db = test_db();
        seed_rows(&db, 73);
        let group =
            crate::db::task_groups::create(&db, 1, "trunk/feature/sb", "main", 73, &[73]).unwrap();

        // A task's own branch failing to reach the project's base branch is a
        // different event: no member of the run was waiting on it.
        let outcome = BranchCleanup::KeptMergeRefused {
            branch: "feature/sb".into(),
            base: "main".into(),
            refusal: MergeRefusal::Conflict,
        };
        let stopped = stop_group_after_failed_merge(&db, None, 73, &outcome);

        assert!(!stopped);
        assert_eq!(
            crate::db::task_groups::get(&db, group).unwrap().status,
            crate::db::task_groups::STATUS_ACTIVE
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_conflicting_trunk_merge_keeps_the_trunk() {
        let root = repo("group-conflict");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/k", "main"], &root));
        commit_on_branch(&root, "trunk/feature/k", "shared.txt", "trunk side\n");
        commit_file(&root, "shared.txt", "main side\n");
        let db = test_db();
        seed_rows(&db, 61);
        set_task_status(&db, 61, "done");
        let group =
            crate::db::task_groups::create(&db, 1, "trunk/feature/k", "main", 61, &[61]).unwrap();

        let outcome = finish_group_if_complete(&db, 61, &dir, &project_with_merge(&dir, 1))
            .expect("attempted");

        // Losing a whole group's work to a conflict is the failure this exists to
        // prevent: the trunk must survive for the user to resolve by hand.
        assert!(
            matches!(outcome, BranchCleanup::KeptMergeRefused { .. }),
            "{outcome:?}"
        );
        assert!(branch_exists(&root, "trunk/feature/k"));
        assert_eq!(
            crate::db::task_groups::get(&db, group).unwrap().status,
            crate::db::task_groups::STATUS_FAILED
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_member_that_is_not_the_target_does_not_land_the_trunk() {
        let root = repo("group-nontarget");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/m", "main"], &root));
        commit_on_branch(&root, "trunk/feature/m", "some.txt", "work\n");
        let db = test_db();
        seed_rows(&db, 62);
        seed_rows(&db, 63);
        set_task_status(&db, 62, "done");
        set_task_status(&db, 63, "done");
        // 63 is the target; 62 is a prerequisite that just finished.
        crate::db::task_groups::create(&db, 1, "trunk/feature/m", "main", 63, &[62, 63]).unwrap();

        assert!(finish_group_if_complete(&db, 62, &dir, &project(&dir)).is_none());

        // A prerequisite finishing must not put the group's partial work on the base.
        assert!(file_on(&root, "main", "some.txt").is_none());
        assert!(branch_exists(&root, "trunk/feature/m"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_target_waits_for_every_member_before_landing() {
        let root = repo("group-incomplete");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/w", "main"], &root));
        commit_on_branch(&root, "trunk/feature/w", "partial.txt", "work\n");
        let db = test_db();
        seed_rows(&db, 64);
        seed_rows(&db, 65);
        set_task_status(&db, 64, "done");
        // The target is done but a sibling is still in review.
        set_task_status(&db, 65, "testing");
        crate::db::task_groups::create(&db, 1, "trunk/feature/w", "main", 64, &[64, 65]).unwrap();

        assert!(finish_group_if_complete(&db, 64, &dir, &project(&dir)).is_none());

        // Landing now would put a sibling's unapproved work on the base branch.
        assert!(file_on(&root, "main", "partial.txt").is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_ungrouped_task_completing_does_nothing() {
        let root = repo("group-none");
        let dir = root.to_string_lossy().to_string();
        let db = test_db();
        seed_rows(&db, 66);
        set_task_status(&db, 66, "done");

        assert!(finish_group_if_complete(&db, 66, &dir, &project(&dir)).is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_landed_group_releases_its_tasks_so_they_can_run_again() {
        let root = repo("group-release");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/rel", "main"], &root));
        commit_on_branch(&root, "trunk/feature/rel", "rel.txt", "work\n");
        let db = test_db();
        seed_rows(&db, 67);
        set_task_status(&db, 67, "done");
        let group =
            crate::db::task_groups::create(&db, 1, "trunk/feature/rel", "main", 67, &[67]).unwrap();

        finish_group_if_complete(&db, 67, &dir, &project_with_merge(&dir, 1)).expect("should land");

        assert_eq!(
            crate::db::task_groups::get(&db, group).unwrap().status,
            crate::db::task_groups::STATUS_COMPLETED
        );
        assert!(crate::db::task_groups::for_task(&db, 67).is_none());
        // The assertion that distinguishes finish() from set_status(): membership
        // has to be released, or UNIQUE(task_id) refuses to ever run this task in
        // another chain. for_task alone cannot tell the two apart, because it
        // filters on status either way.
        assert!(
            crate::db::task_groups::create(&db, 1, "trunk/feature/again", "main", 67, &[67])
                .is_ok(),
            "the task is still claimed by the group that already landed"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_revision_after_a_restart_keeps_its_worktree_and_its_uncommitted_work() {
        // This is the data-loss path. TASK_WORKTREES only records worktrees this
        // process created, so after a restart the revision branch used to fall
        // through to the code below it, which runs `git worktree remove --force`
        // and then deletes the directory outright.
        let root = repo("revision-after-restart");
        let wt = seed_task_worktree(&root, 46);
        std::fs::write(wt.join("in-flight.txt"), "unfinished work\n").unwrap();
        TASK_WORKTREES.lock().remove(&46);
        let db = test_db();

        let (dir, branch) = ensure_task_worktree(
            &task_json(46, 1),
            &root.to_string_lossy(),
            &project_json("main"),
            &db,
        )
        .unwrap();

        assert_eq!(dir, wt.to_string_lossy(), "the worktree must be reused");
        assert!(
            wt.join("in-flight.txt").exists(),
            "uncommitted work must survive a revision"
        );
        assert!(branch.is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_first_run_still_gets_a_fresh_worktree() {
        // The reuse fallback must not change what a task with no revisions does.
        let root = repo("first-run-worktree");
        let db = test_db();

        let (dir, branch) = ensure_task_worktree(
            &task_json(47, 0),
            &root.to_string_lossy(),
            &project_json("main"),
            &db,
        )
        .unwrap();

        assert!(dir.contains("task-47"), "got {dir}");
        assert_eq!(branch.as_deref(), Some("feature/task-47-add-auth"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resuming_a_task_with_no_worktree_falls_back_to_the_working_dir() {
        let root = repo("resume-no-worktree");
        let dir = root.to_string_lossy().to_string();

        // Projects with auto_branch off never get one, and a resume must still run.
        assert_eq!(resolve_resume_dir(44, &dir), dir);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Builds one of the real bundle layouts under a temp dir and returns the
    /// directory the executable would sit in.
    fn layout(suffix: &str, sidecar_at: &[&str], exe_at: &[&str]) -> (PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("cb-sidecar-{}-{}", std::process::id(), suffix));
        std::fs::remove_dir_all(&root).ok();
        let exe_dir = exe_at.iter().fold(root.clone(), |acc, p| acc.join(p));
        std::fs::create_dir_all(&exe_dir).unwrap();
        let sidecar = sidecar_at.iter().fold(root.clone(), |acc, p| acc.join(p));
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&sidecar, "// sidecar\n").unwrap();
        (root, exe_dir)
    }

    fn found(exe_dir: &Path) -> Option<PathBuf> {
        mcp_sidecar_candidates(exe_dir, None)
            .into_iter()
            .find(|p| p.exists())
    }

    #[test]
    fn the_sidecar_is_found_inside_a_macos_app_bundle() {
        // The layout that was broken: the executable is in Contents/MacOS and the
        // sidecar in Contents/Resources/resources, so <exe-dir>/resources misses it
        // and every task runs with no Claude Board tools at all.
        let (root, exe_dir) = layout(
            "macos",
            &["Contents", "Resources", "resources", "mcp-server.js"],
            &["Contents", "MacOS"],
        );

        let hit = found(&exe_dir).expect("a macOS bundle must resolve its sidecar");

        assert!(
            hit.ends_with("Contents/Resources/resources/mcp-server.js"),
            "got {hit:?}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_dependency_inlined_bundle_wins_over_the_plain_source() {
        // Both names can sit in the same directory: the source is committed and the
        // bundle is generated beside it. Picking the source would ship a file whose
        // imports cannot resolve outside this repository.
        let (root, exe_dir) = layout("prefers-bundle", &["resources", "mcp-server.js"], &[]);
        std::fs::write(
            exe_dir.join("resources").join("mcp-server.bundle.js"),
            "// bundled\n",
        )
        .unwrap();

        let hit = found(&exe_dir).unwrap();

        assert!(hit.ends_with("mcp-server.bundle.js"), "got {hit:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_sidecar_is_found_beside_the_executable() {
        // Dev builds, and the Windows and Linux bundles.
        let (root, exe_dir) = layout("beside", &["resources", "mcp-server.js"], &[]);

        let hit = found(&exe_dir).expect("a resources dir beside the exe must resolve");

        assert!(hit.ends_with("resources/mcp-server.js"), "got {hit:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_sidecar_is_found_directly_next_to_the_executable() {
        // The oldest layout, kept working so an in-place upgrade does not regress.
        let (root, exe_dir) = layout("legacy", &["mcp-server.js"], &[]);

        assert!(found(&exe_dir).is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn tauris_resource_directory_wins_when_it_is_known() {
        let (root, exe_dir) = layout("resource-dir", &["resources", "mcp-server.js"], &[]);
        let res = root.join("elsewhere");
        std::fs::create_dir_all(res.join("resources")).unwrap();
        std::fs::write(res.join("resources").join("mcp-server.js"), "// x\n").unwrap();

        let hit = mcp_sidecar_candidates(&exe_dir, Some(&res))
            .into_iter()
            .find(|p| p.exists())
            .unwrap();

        // Tauri knows the per-platform layout; the guesses are the fallback.
        assert!(hit.starts_with(&res), "got {hit:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_missing_sidecar_resolves_to_nothing_rather_than_a_wrong_path() {
        let root = std::env::temp_dir().join(format!("cb-sidecar-none-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();

        // Returning a path that does not exist would have node fail with its own
        // error instead of the app reporting a missing sidecar.
        assert!(found(&root).is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_answer_is_injected_into_the_resumed_prompt() {
        let prompt = build_resume_prompt(
            Resume::Answer("Use PKCE, and skip the implicit flow"),
            "original task",
        );

        assert!(prompt.contains("PKCE"));
        assert!(prompt.contains("original task"));
        // A resumed agent that starts over throws away the work this whole
        // feature exists to keep.
        assert!(prompt.contains("do not start over"));
    }

    #[test]
    fn a_discussion_is_injected_as_a_conversation_not_an_answer() {
        let thread = "User: why the join table?\n\nYou: for the many-to-many";
        let prompt = build_resume_prompt(Resume::Discussion(thread), "original task");

        assert!(prompt.contains("join table"));
        assert!(prompt.contains("original task"));
        assert!(prompt.contains("do not start over"));
        // A discussion redirects the approach, so it has to outrank what the agent
        // decided before it — otherwise the conversation changes nothing.
        assert!(prompt.contains("follow the discussion"));
        // And it is not an answer to a question the agent asked.
        assert!(!prompt.contains("You asked a question"));
    }

    #[test]
    fn the_resume_flag_is_only_passed_with_a_session_id() {
        let base = |resume| {
            build_claude_args(
                "p",
                "sonnet",
                "medium",
                "default",
                "",
                &[],
                None,
                4000,
                resume,
                &[],
            )
        };

        let with = base(Some("fac5d07c-c156-4a1a-a52d-916f91b8e8a9"));
        let pos = with.iter().position(|a| a == "--resume").expect("--resume");
        assert_eq!(with[pos + 1], "fac5d07c-c156-4a1a-a52d-916f91b8e8a9");

        // Bare --resume opens an interactive picker, which would hang a run with
        // no terminal attached.
        assert!(!base(None).contains(&"--resume".to_string()));
        assert!(!base(Some("")).contains(&"--resume".to_string()));
        assert!(!base(Some("   ")).contains(&"--resume".to_string()));
    }

    #[test]
    fn codex_models_select_the_codex_provider() {
        assert_eq!(
            AgentProvider::for_model("gpt-5.6-sol"),
            AgentProvider::Codex
        );
        assert_eq!(AgentProvider::for_model("o3"), AgentProvider::Codex);
        assert_eq!(
            AgentProvider::for_model("claude-opus-5"),
            AgentProvider::Claude
        );
        assert_eq!(AgentProvider::for_model("opus"), AgentProvider::Claude);
    }

    #[test]
    fn codex_args_are_noninteractive_sandboxed_jsonl() {
        let args = build_codex_args(
            "do the work",
            "gpt-5.6-sol",
            "max",
            "auto-accept",
            "",
            4000,
            None,
            &[],
        );

        assert_eq!(args.first().map(String::as_str), Some("exec"));
        assert!(args.contains(&"--json".to_string()));
        assert!(args.contains(&"gpt-5.6-sol".to_string()));
        assert!(args.contains(&"approval_policy=\"never\"".to_string()));
        assert!(args.contains(&"sandbox_mode=\"workspace-write\"".to_string()));
        assert!(args.contains(&"model_reasoning_effort=\"xhigh\"".to_string()));
        assert!(args.contains(&"service_tier=\"fast\"".to_string()));
        assert!(args.contains(&"features.fast_mode=true".to_string()));
        assert!(!args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("do the work"));
    }

    #[test]
    fn both_providers_receive_every_additional_writable_worktree() {
        let dirs = vec!["/tmp/backend".to_string(), "/tmp/network".to_string()];
        let claude = build_claude_args(
            "work",
            "sonnet",
            "medium",
            "default",
            "",
            &[],
            None,
            4000,
            None,
            &dirs,
        );
        let codex = build_codex_args(
            "work",
            "gpt-5.6-sol",
            "high",
            "auto-accept",
            "",
            4000,
            None,
            &dirs,
        );
        for args in [claude, codex] {
            for dir in &dirs {
                let index = args
                    .iter()
                    .position(|value| value == dir)
                    .expect("additional dir");
                assert_eq!(args[index - 1], "--add-dir");
            }
        }
    }

    #[test]
    fn codex_resume_names_the_session_instead_of_using_the_picker() {
        let args = build_codex_args(
            "continue",
            "gpt-5.6-terra",
            "medium",
            "auto-accept",
            "",
            4000,
            Some("session-id"),
            &[],
        );
        let resume = args.iter().position(|arg| arg == "resume").expect("resume");
        assert_eq!(args.get(resume + 1).map(String::as_str), Some("session-id"));
        assert_eq!(args.get(resume + 2).map(String::as_str), Some("continue"));
    }

    #[test]
    fn an_unmerged_branch_is_not_reachable_from_base() {
        let root = repo("unmerged");
        commit_on(&root, "feature/x", "x.txt");
        let dir = root.to_string_lossy();

        // This is the case that loses work: the branch holds the only copy of
        // its commit, so cleanup must refuse to delete it.
        assert!(!branch_is_merged_into("feature/x", "main", &dir));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_merged_branch_is_reachable_from_base() {
        let root = repo("merged");
        commit_on(&root, "feature/y", "y.txt");
        let dir = root.to_string_lossy();
        assert!(git(
            &["merge", "--quiet", "--no-ff", "-m", "merge", "feature/y"],
            &root
        ));

        assert!(branch_is_merged_into("feature/y", "main", &dir));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_branch_with_no_commits_of_its_own_is_reachable_from_base() {
        let root = repo("no-commits");
        assert!(git(&["branch", "feature/z"], &root));
        let dir = root.to_string_lossy();

        // Nothing was committed, so `main` already contains everything the
        // branch points at and deleting it costs nothing.
        assert!(branch_is_merged_into("feature/z", "main", &dir));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_missing_base_branch_keeps_the_branch() {
        let root = repo("missing-base");
        commit_on(&root, "feature/w", "w.txt");
        let dir = root.to_string_lossy();

        // git exits non-zero on an unresolvable ref; that must read as "keep",
        // never as "safe to delete".
        assert!(!branch_is_merged_into(
            "feature/w",
            "nonexistent-base",
            &dir
        ));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_directory_that_is_not_a_repo_keeps_the_branch() {
        let root = std::env::temp_dir().join(format!("cb-runner-norepo-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();

        assert!(!branch_is_merged_into(
            "feature/v",
            "main",
            &root.to_string_lossy()
        ));

        std::fs::remove_dir_all(&root).ok();
    }

    fn rev_parse(root: &Path, rev: &str) -> String {
        let mut cmd = crate::child_env::command("git");
        let out = cmd
            .args(["rev-parse", rev])
            .current_dir(root)
            .output()
            .expect("rev-parse");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn branch_exists(root: &Path, branch: &str) -> bool {
        git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{}", branch),
            ],
            root,
        )
    }

    /// Only `id`, `project_id` and `title` are required; serde fills the rest of
    /// the Option fields with None.
    fn task(id: i64, branch: &str) -> tasks::Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "project_id": 1,
            "title": "a task",
            "branch_name": branch,
        }))
        .unwrap()
    }

    /// The shipped defaults: branching on, PR off, push off.
    fn project(working_dir: &str) -> projects::Project {
        project_with_merge(working_dir, 0)
    }

    fn project_with_merge(working_dir: &str, auto_merge: i64) -> projects::Project {
        serde_json::from_value(serde_json::json!({
            "id": 1,
            "name": "p",
            "slug": "p",
            "working_dir": working_dir,
            "auto_branch": 1,
            "auto_pr": 0,
            "auto_push": 0,
            "auto_merge": auto_merge,
            "pr_base_branch": "main",
        }))
        .unwrap()
    }

    fn file_on(root: &Path, branch: &str, file: &str) -> Option<String> {
        let mut cmd = crate::child_env::command("git");
        cmd.args(["show", &format!("{}:{}", branch, file)])
            .current_dir(root)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd.output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    }

    /// Commit `content` to `file` directly on the currently checked out branch.
    fn commit_file(root: &Path, file: &str, content: &str) {
        std::fs::write(root.join(file), content).unwrap();
        git(&["add", "."], root);
        assert!(git(&["commit", "--quiet", "-m", "change"], root));
    }

    #[test]
    fn merge_moves_the_work_onto_base() {
        let root = repo("merge-clean");
        commit_on(&root, "feature/m", "m.txt");
        let dir = root.to_string_lossy().to_string();

        assert_eq!(merge_task_branch("feature/m", "main", &dir), Ok(()));
        assert!(file_on(&root, "main", "m.txt").is_some());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn merge_returns_to_the_branch_the_user_left_checked_out() {
        let root = repo("merge-restore");
        commit_on(&root, "feature/n", "n.txt");
        // The user is sitting on some unrelated branch, not on base.
        assert!(git(&["checkout", "--quiet", "-b", "scratch"], &root));
        let dir = root.to_string_lossy().to_string();

        assert_eq!(merge_task_branch("feature/n", "main", &dir), Ok(()));

        // Landing work must not silently move the user off their own branch.
        assert_eq!(current_branch(&dir).as_deref(), Some("scratch"));
        assert!(file_on(&root, "main", "n.txt").is_some());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn merge_refuses_when_the_working_tree_is_dirty() {
        let root = repo("merge-dirty");
        commit_on(&root, "feature/d", "d.txt");
        std::fs::write(root.join("seed.txt"), "uncommitted edit\n").unwrap();
        let dir = root.to_string_lossy().to_string();

        assert_eq!(
            merge_task_branch("feature/d", "main", &dir),
            Err(MergeRefusal::DirtyWorkingTree)
        );
        // The edit is still there and untouched by any merge machinery.
        assert_eq!(
            std::fs::read_to_string(root.join("seed.txt")).unwrap(),
            "uncommitted edit\n"
        );
        assert!(file_on(&root, "main", "d.txt").is_none());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn one_lock_per_repository() {
        let a = repo_lock("/repos/one");
        let b = repo_lock("/repos/one");
        let c = repo_lock("/repos/two");

        // Same repo must share a lock, or the serialisation below does nothing.
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        // Different repos must not, or one project's merge blocks another's.
        assert!(!std::sync::Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn concurrent_merges_all_land_and_leave_the_user_where_they_were() {
        let root = repo("merge-concurrent");
        let dir = root.to_string_lossy().to_string();
        let branches = ["feature/p1", "feature/p2", "feature/p3", "feature/p4"];
        for (i, b) in branches.iter().enumerate() {
            commit_on(&root, b, &format!("p{}.txt", i + 1));
        }
        assert!(git(&["checkout", "--quiet", "-b", "scratch"], &root));

        // A wave of prerequisites finishing together, which is what raising
        // max_concurrent above 1 produces.
        let handles: Vec<_> = branches
            .iter()
            .map(|b| {
                let (b, dir) = (b.to_string(), dir.clone());
                std::thread::spawn(move || merge_task_branch(&b, "main", &dir))
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

        assert!(
            results.iter().all(|r| r == &Ok(())),
            "every merge should succeed: {:?}",
            results
        );
        // Each file reaching main is the proof no merge was lost or aborted.
        for i in 1..=branches.len() {
            let f = format!("p{}.txt", i);
            assert!(
                file_on(&root, "main", &f).is_some(),
                "{} did not reach main",
                f
            );
        }
        // Unserialised, a thread reads the branch another has temporarily checked
        // out, so nobody restores the branch the user was actually on.
        assert_eq!(current_branch(&dir).as_deref(), Some("scratch"));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn merge_ignores_an_untracked_file() {
        let root = repo("merge-untracked");
        commit_on(&root, "feature/u", "u.txt");
        // What Finder leaves behind in any directory it displays. Treating it as a
        // dirty tree refused every merge in the repository, which broke landing work
        // for a reason no user could see.
        std::fs::write(root.join(".DS_Store"), "junk\n").unwrap();
        let dir = root.to_string_lossy().to_string();

        assert_eq!(merge_task_branch("feature/u", "main", &dir), Ok(()));
        assert!(file_on(&root, "main", "u.txt").is_some());
        // Still untracked and still there: ignoring it must not mean absorbing it.
        assert!(root.join(".DS_Store").exists());
        assert!(file_on(&root, "main", ".DS_Store").is_none());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_grouped_task_lands_on_the_trunk_despite_an_untracked_file() {
        let root = repo("group-untracked");
        let dir = root.to_string_lossy().to_string();
        assert!(git(&["branch", "trunk/feature/g", "main"], &root));
        commit_on(&root, "feature/g", "g.txt");
        std::fs::write(root.join(".DS_Store"), "junk\n").unwrap();

        // The path the whole chain depends on: without the merge, the next task in
        // the group branches from a trunk that never received its predecessor's work.
        let outcome = cleanup_task_branch_in(
            &task(9101, "feature/g"),
            &dir,
            &project_with_merge(&dir, 0),
            Some("trunk/feature/g"),
        );

        assert!(
            matches!(outcome, BranchCleanup::Merged { .. }),
            "expected a merge onto the trunk, got {:?}",
            outcome
        );
        assert!(file_on(&root, "trunk/feature/g", "g.txt").is_some());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn merge_rolls_back_a_conflict_and_leaves_base_untouched() {
        let root = repo("merge-conflict");
        // Both branches change the same line, so the merge cannot succeed.
        assert!(git(&["checkout", "--quiet", "-b", "feature/c"], &root));
        commit_file(&root, "shared.txt", "from the task\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));
        commit_file(&root, "shared.txt", "from main\n");
        let base_before = file_on(&root, "main", "shared.txt");
        let dir = root.to_string_lossy().to_string();

        assert_eq!(
            merge_task_branch("feature/c", "main", &dir),
            Err(MergeRefusal::Conflict)
        );

        // A half-finished merge left in place would strand the repo mid-conflict.
        assert_eq!(file_on(&root, "main", "shared.txt"), base_before);
        assert!(working_tree_is_clean(&dir));
        assert!(branch_exists(&root, "feature/c"));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cleanup_merges_then_deletes_when_auto_merge_is_on() {
        let root = repo("cleanup-automerge");
        commit_on(&root, "feature/land", "land.txt");
        let dir = root.to_string_lossy().to_string();

        let outcome = cleanup_task_branch_in(
            &task(9003, "feature/land"),
            &dir,
            &project_with_merge(&dir, 1),
            None,
        );

        assert_eq!(
            outcome,
            BranchCleanup::Merged {
                branch: "feature/land".into(),
                base: "main".into(),
            }
        );
        // Deleting is only safe because the merge put the commits on main first.
        assert!(file_on(&root, "main", "land.txt").is_some());
        assert!(!branch_exists(&root, "feature/land"));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cleanup_keeps_the_branch_when_a_requested_merge_conflicts() {
        let root = repo("cleanup-conflict");
        assert!(git(&["checkout", "--quiet", "-b", "feature/x"], &root));
        commit_file(&root, "shared.txt", "task side\n");
        assert!(git(&["checkout", "--quiet", "main"], &root));
        commit_file(&root, "shared.txt", "main side\n");
        let dir = root.to_string_lossy().to_string();

        let outcome = cleanup_task_branch_in(
            &task(9004, "feature/x"),
            &dir,
            &project_with_merge(&dir, 1),
            None,
        );

        assert_eq!(
            outcome,
            BranchCleanup::KeptMergeRefused {
                branch: "feature/x".into(),
                base: "main".into(),
                refusal: MergeRefusal::Conflict,
            }
        );
        assert!(branch_exists(&root, "feature/x"));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cleanup_keeps_an_unmerged_task_branch() {
        let root = repo("cleanup-unmerged");
        commit_on(&root, "feature/keep-me", "keep.txt");
        let dir = root.to_string_lossy().to_string();

        let outcome =
            cleanup_task_branch_in(&task(9001, "feature/keep-me"), &dir, &project(&dir), None);

        assert_eq!(
            outcome,
            BranchCleanup::KeptUnmerged {
                branch: "feature/keep-me".into(),
                base: "main".into(),
            }
        );
        // Under the stock defaults nothing has merged or pushed this branch, so
        // it holds the only copy of its commit.
        assert!(
            branch_exists(&root, "feature/keep-me"),
            "cleanup deleted a branch whose commits exist nowhere else"
        );

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cleanup_deletes_a_merged_task_branch() {
        let root = repo("cleanup-merged");
        commit_on(&root, "feature/done", "done.txt");
        assert!(git(
            &["merge", "--quiet", "--no-ff", "-m", "merge", "feature/done"],
            &root
        ));
        let dir = root.to_string_lossy().to_string();

        let outcome =
            cleanup_task_branch_in(&task(9002, "feature/done"), &dir, &project(&dir), None);

        assert_eq!(outcome, BranchCleanup::Deleted);
        // The commits live on main now, so tidying the branch away loses nothing.
        assert!(
            !branch_exists(&root, "feature/done"),
            "cleanup left a merged branch behind"
        );

        std::fs::remove_dir_all(&root).ok();
    }
}
