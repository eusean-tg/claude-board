//! Tailing agents that run outside this app.
//!
//! The board does not launch these agents and cannot ask them anything; it reads
//! their output and infers what they are doing. A watch is one child process per
//! agent — `tail -F` for a file, the user's own command for anything else — whose
//! lines are batched into the database and broadcast to the UI.
//!
//! Three things make this a service rather than a few lines in a command handler:
//!
//! * **A watch has to survive its source.** Files get rotated, `kubectl logs -f`
//!   drops when a pod restarts, a launchd job's log does not exist until the job
//!   first runs. Every one of those is normal, so a dead child is retried with
//!   backoff rather than reported as a failure.
//! * **Status is derived from silence as much as from output.** "Idle" is the
//!   absence of lines for a while, which nothing can tell you — it has to be
//!   noticed by a timer.
//! * **The registry is process state.** Which watches are attached right now
//!   cannot be read from the database, so it lives here and is rebuilt at boot.
//!
//! Tokio tasks, not threads: each watch waits on four things at once — a line, a
//! flush deadline, an idle deadline, a stop signal — and `select!` says that
//! directly. The blocking-thread shape used for task runs in `claude::runner`
//! cannot wake for a timer without a second thread per stream.

use crate::db::{self, agent_requests, ext_agents, ext_agents::ExtAgent, DbPool};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex_lite::Regex;
use serde_json::json;
use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;
use tauri::Emitter;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// Statuses an agent can be in. Not a database constraint on purpose — see the
/// `ext_agents.status` comment in `db::schema`.
pub const WORKING: &str = "working";
pub const IDLE: &str = "idle";
pub const NEEDS_HELP: &str = "needs_help";
pub const ERROR: &str = "error";
pub const DONE: &str = "done";
pub const OFFLINE: &str = "offline";
pub const PAUSED: &str = "paused";

/// How long lines accumulate before being written and broadcast.
///
/// The unit of work is a batch, not a line: each flush takes the app-wide
/// connection mutex once and produces one event. At 250ms the console still feels
/// live, and a source emitting thousands of lines a second costs four writes a
/// second instead of thousands.
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

/// Lines that force a flush before the interval is up, so a burst does not sit in
/// memory waiting for a timer.
const FLUSH_AT_LINES: usize = 50;

/// Ceiling on one flush. Past this the batch is truncated and the drop is
/// recorded in the console, because silently showing 500 of 50,000 lines reads as
/// "that is all there was".
const MAX_LINES_PER_FLUSH: usize = 500;

/// Flushes between retention passes. Pruning on every flush would double the
/// write cost for a bound that only has to hold roughly.
const PRUNE_EVERY_FLUSHES: u32 = 40;

const INITIAL_BACKOFF: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// A spawn that lasted this long counts as healthy, so the next failure starts
/// its backoff from the bottom again. Without this a source that reconnects fine
/// every few minutes would creep up to the maximum delay and stay there.
const HEALTHY_RUN: Duration = Duration::from_secs(60);

struct WatcherHandle {
    stop_tx: watch::Sender<bool>,
    /// Distinguishes this watch from a later one for the same agent. A stopped
    /// task can outlive the call that replaced it — it may be mid-flush — and
    /// without a generation its cleanup would remove the new watch's handle.
    generation: u64,
}

static WATCHERS: Lazy<Mutex<HashMap<i64, WatcherHandle>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static GENERATION: Lazy<Mutex<u64>> = Lazy::new(|| Mutex::new(0));

fn next_generation() -> u64 {
    let mut g = GENERATION.lock();
    *g += 1;
    *g
}

/// Line patterns that sharpen a status, compiled once per attached watch.
///
/// An unset pattern is `None` rather than an empty regex: an empty pattern
/// matches every line, which would mark every agent as needing help.
struct Patterns {
    working: Option<Regex>,
    error: Option<Regex>,
    help: Option<Regex>,
    done: Option<Regex>,
    action: Option<Regex>,
}

impl Patterns {
    fn compile(agent: &ExtAgent) -> Self {
        Self {
            working: compile_opt(&agent.working_pattern),
            error: compile_opt(&agent.error_pattern),
            help: compile_opt(&agent.help_pattern),
            done: compile_opt(&agent.done_pattern),
            action: compile_opt(&agent.action_pattern),
        }
    }

    /// Whether this line announces something the user has to go and do.
    ///
    /// Asked separately from [`classify`], and not part of that decision, because
    /// producing a merge request is not a state an agent is in — it keeps working
    /// afterwards. The line is both, and both things should happen.
    fn is_action(&self, line: &str) -> bool {
        matches(&self.action, line)
    }

    /// What a line says about the agent, if anything.
    ///
    /// Checked most-urgent first: a line that matches both "needs input" and a
    /// generic working pattern is a request for help, not progress.
    fn classify(&self, line: &str) -> Option<&'static str> {
        if matches(&self.help, line) {
            return Some(NEEDS_HELP);
        }
        if matches(&self.error, line) {
            return Some(ERROR);
        }
        if matches(&self.done, line) {
            return Some(DONE);
        }
        match &self.working {
            // With no working pattern, any output is evidence of work.
            None => Some(WORKING),
            Some(re) => {
                if re.is_match(line) {
                    Some(WORKING)
                } else {
                    None
                }
            }
        }
    }
}

fn compile_opt(pattern: &str) -> Option<Regex> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return None;
    }
    match Regex::new(trimmed) {
        Ok(re) => Some(re),
        Err(e) => {
            // Validated at create/update, so this only fires for a row written by
            // an older build or edited by hand. Dropping the pattern degrades the
            // status to "any output is work" rather than killing the watch.
            log::warn!("agent_watch: ignoring invalid pattern {:?}: {}", pattern, e);
            None
        }
    }
}

fn matches(re: &Option<Regex>, line: &str) -> bool {
    re.as_ref().map(|r| r.is_match(line)).unwrap_or(false)
}

/// The first URL in a line, if it has one.
///
/// Agents announce what they produced by logging its address — a merge request, a
/// report — so this is what turns "something happened" into something the user can
/// click. Trailing punctuation is trimmed because the URL is usually inside JSON
/// or a sentence, and `"…/24"` would otherwise carry the closing quote.
fn first_url(line: &str) -> Option<String> {
    static URL: once_cell::sync::Lazy<Regex> =
        once_cell::sync::Lazy::new(|| Regex::new(r#"https?://[^\s"'<>\\]+"#).unwrap());
    URL.find(line).map(|m| {
        m.as_str()
            .trim_end_matches(|c| matches!(c, '.' | ',' | ')' | ']' | '}' | ';' | ':'))
            .to_string()
    })
}

/// Validates a source the way the watcher will read it, without spawning it.
///
/// Called by the create and update commands so a typo is a form error the user
/// can fix, rather than an agent that sits at `offline` with the reason buried in
/// a log file.
pub fn validate_source(source_kind: &str, source: &str) -> Result<(), String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("Source cannot be empty".into());
    }
    match source_kind {
        "file" => Ok(()),
        "command" => match shell_words::split(trimmed) {
            Ok(argv) if argv.is_empty() => Err("Command cannot be empty".into()),
            Ok(_) => Ok(()),
            Err(e) => Err(format!("Could not parse command: {e}")),
        },
        other => Err(format!("Unknown source kind: {other}")),
    }
}

/// Checks a user-supplied pattern compiles, naming the field in the error.
pub fn validate_pattern(field: &str, pattern: &Option<String>) -> Result<(), String> {
    let Some(p) = pattern.as_deref().map(str::trim) else {
        return Ok(());
    };
    if p.is_empty() {
        return Ok(());
    }
    Regex::new(p)
        .map(|_| ())
        .map_err(|e| format!("{field}: {e}"))
}

/// Expands a leading `~`, which is a shell courtesy the spawned process does not
/// get. Paths are stored as typed so the UI can show what the user wrote.
fn expand_tilde(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed == "~" {
        return home().unwrap_or_else(|| trimmed.into());
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(h) = home() {
            return format!("{}/{}", h.trim_end_matches('/'), rest);
        }
    }
    trimmed.to_string()
}

fn home() -> Option<String> {
    std::env::var("HOME").ok().filter(|h| !h.is_empty())
}

/// The argv a watch runs.
///
/// A file source becomes `tail -F`, which follows the path rather than the handle
/// and so survives rotation and a file that does not exist yet. `-n 50` seeds the
/// console with recent history instead of only what happens from now on.
fn build_argv(agent: &ExtAgent) -> Result<Vec<String>, String> {
    match agent.source_kind.as_str() {
        "file" => Ok(vec![
            "/usr/bin/tail".into(),
            "-F".into(),
            "-n".into(),
            "50".into(),
            expand_tilde(&agent.source),
        ]),
        "command" => {
            let argv =
                shell_words::split(agent.source.trim()).map_err(|e| format!("bad command: {e}"))?;
            if argv.is_empty() {
                return Err("empty command".into());
            }
            Ok(argv)
        }
        other => Err(format!("unknown source kind: {other}")),
    }
}

fn emit(event: &str, payload: serde_json::Value) {
    if let Some(app) = crate::app_handle() {
        app.emit(event, payload).ok();
    }
}

/// Whether a status is one the user has to do something about.
///
/// The inbox shows exactly these, so this predicate decides both what appears on
/// the Home page and when its count has to be re-read.
pub fn needs_user(status: &str) -> bool {
    status == ERROR || status == NEEDS_HELP
}

/// Publishes a status change: database first, then the UI.
///
/// Same order as `claude::events::add_log` for the same reason — a client that
/// reloads after seeing the event must find the state the event described.
fn publish_status(db: &DbPool, agent_id: i64, from: &str, to: &str, note: &str) {
    ext_agents::set_status(db, agent_id, to, note);
    emit(
        "agent:status",
        json!({
            "agentId": agent_id,
            "status": to,
            "prevStatus": from,
            "note": note,
        }),
    );
    // Only when the agent crosses into or out of needing attention. A working/idle
    // flip changes the card but not the inbox, and a chatty source produces those
    // all day — telling the Home page to re-read on every one of them would be a
    // steady stream of pointless queries.
    if needs_user(from) != needs_user(to) {
        emit("inbox:changed", json!({ "agentId": agent_id }));
    }
}

/// Puts something the agent produced into the inbox as an action.
///
/// An action, not a question: there is nothing to say back to a merge request. The
/// user opens it, deals with it, and marks it done. Deduplicated by link inside
/// `open_action`, because an agent mentions what it made on later cycles too.
fn raise_action(db: &DbPool, agent: &ExtAgent, line: &str) {
    let link = first_url(line).unwrap_or_default();
    let title = if link.is_empty() {
        "Produced something for you".to_string()
    } else {
        "Ready for you to merge".to_string()
    };
    match agent_requests::open_action(db, Some(agent.id), &agent.name, &title, line, &link) {
        // None means this exact link is already waiting; nothing to announce.
        Ok(None) => {}
        Ok(Some(request_id)) => {
            emit("inbox:changed", json!({ "requestId": request_id }));
            if let Some(app) = crate::app_handle() {
                crate::services::notification::notify_agent_needs_help(
                    &app,
                    &agent.name,
                    if link.is_empty() { line } else { &link },
                );
            }
        }
        Err(e) => log::error!("agent_watch: could not raise action: {}", e),
    }
}

/// Raises the agent's question in the inbox, or adds to the one already there.
///
/// The point of the help state is that the user finds out without watching the
/// console, and the inbox is where they look.
///
/// Called only when the status *changes* to `needs_help`, so a source that repeats
/// "waiting for input" on every retry raises one question rather than one per
/// line. The append branch is for an agent that recovers and then gets stuck
/// again while its first question is still unanswered: that is a second thing to
/// say about the same open matter, not a second matter.
fn raise_help_request(db: &DbPool, agent: &ExtAgent, line: &str) {
    let existing = agent_requests::live_for_agent(db, agent.id);
    let result = match existing {
        Some(req) => agent_requests::add_message(db, req.id, agent_requests::ROLE_AGENT, line)
            .map(|_| req.id),
        None => agent_requests::open(db, Some(agent.id), &agent.name, "Needs your input", line),
    };
    match result {
        Ok(request_id) => {
            emit("inbox:changed", json!({ "requestId": request_id }));
            if let Some(app) = crate::app_handle() {
                crate::services::notification::notify_agent_needs_help(&app, &agent.name, line);
            }
        }
        Err(e) => log::error!("agent_watch: could not raise help request: {}", e),
    }
}

/// The command line of a running process, as the system reports it.
///
/// `None` when the process is gone. Shelling out to `ps` rather than reading
/// `/proc`, which macOS does not have.
#[cfg(not(target_os = "windows"))]
fn command_of(pid: i64) -> Option<String> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if line.is_empty() {
        None
    } else {
        Some(line)
    }
}

/// Windows has no `ps` and reports command lines differently, so identity cannot be
/// confirmed the same way. Reaping is skipped there rather than killing a pid on
/// weaker evidence: an unverified kill is worse than a leaked tail.
#[cfg(target_os = "windows")]
fn command_of(_pid: i64) -> Option<String> {
    None
}

/// Kills tails left behind by a previous run of this app.
///
/// `kill_on_drop` and the exit hook cover a clean shutdown, but neither runs if the
/// process is killed outright or crashes — and a `tail -F` reparented to init never
/// exits on its own, so every such exit leaks one process per agent, permanently.
///
/// The recorded pid alone is not enough to act on: pids are recycled, and killing
/// whatever now holds one would be far worse than the leak. So a process is only
/// killed when its command line is still exactly the argv this agent's watch would
/// spawn. A mismatch — a recycled pid, an edited source, a path with spaces — means
/// leaving it alone.
fn reap_stale_watchers(db: &DbPool) {
    for (agent_id, pid) in ext_agents::recorded_watch_pids(db) {
        // Clear first: whatever happens below, this record is from a run that is
        // over and must not be acted on twice.
        ext_agents::set_watch_pid(db, agent_id, None);

        let Some(agent) = ext_agents::get(db, agent_id) else {
            continue;
        };
        let Ok(argv) = build_argv(&agent) else {
            continue;
        };
        let Some(running) = command_of(pid) else {
            continue; // already gone
        };
        if running != argv.join(" ") {
            log::warn!(
                "agent_watch: pid {} is not our tail any more, leaving it ({})",
                pid,
                running
            );
            continue;
        }
        log::info!("agent_watch: reaping tail {} left by a previous run", pid);
        crate::claude::runner::kill_process(pid as u32);
    }
}

/// Starts watches for every enabled agent. Called once, at boot.
pub fn start_all() {
    let db = db::get_db();
    // Before anything else: the previous run's tails are still reading the same
    // files, and starting new ones without clearing them doubles up every launch.
    reap_stale_watchers(&db);
    // Anything left `working` died with the previous process; saying so is worse
    // than saying nothing, because "working" is the signal being looked for.
    ext_agents::clear_stale_working(&db);
    for agent in ext_agents::list_enabled(&db) {
        ext_agents::prune(&db, agent.id, agent.max_lines);
        start(agent.id);
    }
}

/// Attaches a watch, replacing any existing one for the agent.
pub fn start(agent_id: i64) {
    stop(agent_id);
    let generation = next_generation();
    let (stop_tx, stop_rx) = watch::channel(false);
    WATCHERS.lock().insert(
        agent_id,
        WatcherHandle {
            stop_tx,
            generation,
        },
    );
    tauri::async_runtime::spawn(async move {
        run_watch(agent_id, generation, stop_rx).await;
    });
}

/// Detaches the watch for an agent, if it has one.
pub fn stop(agent_id: i64) {
    let handle = WATCHERS.lock().remove(&agent_id);
    if let Some(h) = handle {
        let _ = h.stop_tx.send(true);
    }
}

pub fn restart(agent_id: i64) {
    start(agent_id);
}

/// Whether a watch is currently attached. The database records the last status,
/// which is not the same question.
pub fn is_watching(agent_id: i64) -> bool {
    WATCHERS.lock().contains_key(&agent_id)
}

/// Signals every watch to stop. Called from the app's exit hook so tailed
/// children do not outlive the window that started them.
pub fn shutdown_all() {
    let handles: Vec<WatcherHandle> = WATCHERS.lock().drain().map(|(_, h)| h).collect();
    for h in handles {
        let _ = h.stop_tx.send(true);
    }
}

/// Which stream a line came from. Both are shown; stderr is where `tail` reports
/// a missing file and where most agents put their errors.
#[derive(Clone, Copy)]
enum Stream {
    Out,
    Err,
}

/// One watch, for the life of the agent being enabled.
///
/// The outer loop owns reconnection, the inner loop owns one child process.
async fn run_watch(agent_id: i64, generation: u64, mut stop_rx: watch::Receiver<bool>) {
    let db = db::get_db();
    let mut backoff = INITIAL_BACKOFF;

    loop {
        if *stop_rx.borrow() {
            break;
        }
        // Re-read the row every attempt: an edit restarts the watch, and this is
        // where the new source and patterns are picked up.
        let Some(agent) = ext_agents::get(&db, agent_id) else {
            break; // deleted
        };
        if !agent.enabled {
            break;
        }

        let argv = match build_argv(&agent) {
            Ok(a) => a,
            Err(e) => {
                publish_status(&db, agent_id, &agent.status, OFFLINE, &e);
                if !sleep_or_stop(backoff, &mut stop_rx).await {
                    break;
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };

        let spawned = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            // The last line of defence against an orphan: if this task is dropped
            // without running its cleanup, the child still goes.
            .kill_on_drop(true)
            .spawn();

        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                let note = format!("could not start: {e}");
                publish_status(&db, agent_id, &agent.status, OFFLINE, &note);
                if !sleep_or_stop(backoff, &mut stop_rx).await {
                    break;
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };

        // Recorded before the first line is read, so a crash one millisecond later
        // still leaves something to clean up at the next launch.
        if let Some(pid) = child.id() {
            ext_agents::set_watch_pid(&db, agent_id, Some(pid as i64));
        }

        let run_started = Instant::now();
        let stopped = follow_child(&db, &agent, &mut child, &mut stop_rx).await;

        // Kill before reaping: the child is usually a `tail -F` that never ends on
        // its own, so waiting first would hang here forever.
        let _ = child.start_kill();
        let _ = child.wait().await;
        // This one is accounted for; only an unrecorded death needs cleaning up.
        ext_agents::set_watch_pid(&db, agent_id, None);

        if stopped {
            break;
        }

        // A child that ran a long time and then died is a reconnect, not a broken
        // configuration, so its next attempt should be prompt.
        if run_started.elapsed() >= HEALTHY_RUN {
            backoff = INITIAL_BACKOFF;
        }
        publish_status(&db, agent_id, WORKING, OFFLINE, "source ended");
        if !sleep_or_stop(backoff, &mut stop_rx).await {
            break;
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }

    // Only clear the registry entry if it is still ours. A newer start() may have
    // replaced it while this task was finishing.
    let mut watchers = WATCHERS.lock();
    if watchers.get(&agent_id).map(|h| h.generation) == Some(generation) {
        watchers.remove(&agent_id);
    }
}

/// Waits `dur`, or returns false as soon as the watch is asked to stop.
async fn sleep_or_stop(dur: Duration, stop_rx: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(dur) => true,
        _ = stop_rx.changed() => false,
    }
}

/// Reads one child to exhaustion. Returns true when it ended because the watch
/// was stopped, false when the child itself ended.
///
/// Both pipes are drained by their own forwarding tasks into one channel. Reading
/// them inline would mean two `next_line()` futures in the `select!` whose
/// cancellation safety has to be reasoned about on every tokio upgrade; an
/// `mpsc::Receiver` is documented cancel-safe, and the forwarders are trivially
/// correct. It also matches `claude::runner`, which drains stderr separately to
/// avoid the pipe-buffer deadlock.
async fn follow_child(
    db: &DbPool,
    agent: &ExtAgent,
    child: &mut tokio::process::Child,
    stop_rx: &mut watch::Receiver<bool>,
) -> bool {
    let patterns = Patterns::compile(agent);
    let idle_after = Duration::from_secs(agent.idle_after_secs.max(1) as u64);

    let (tx, mut rx) = mpsc::channel::<(Stream, String)>(1024);
    if let Some(out) = child.stdout.take() {
        spawn_forwarder(out, Stream::Out, tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        spawn_forwarder(err, Stream::Err, tx.clone());
    }
    // The forwarders hold the only senders that matter; dropping this one is what
    // lets `recv()` return None when both pipes close.
    drop(tx);

    let mut status = agent.status.clone();
    let mut pending: Vec<String> = Vec::new();
    let mut dropped: usize = 0;
    let mut flush_at: Option<Instant> = None;
    let mut idle_at: Option<Instant> = None;
    let mut flushes: u32 = 0;

    loop {
        tokio::select! {
            // Biased so a stop signal is honoured even while a source is
            // saturating the channel; the default random order would let a
            // firehose starve the stop branch.
            biased;

            _ = stop_rx.changed() => {
                flush(db, agent, &mut pending, &mut dropped, &mut flushes);
                return true;
            }

            received = rx.recv() => {
                match received {
                    None => {
                        flush(db, agent, &mut pending, &mut dropped, &mut flushes);
                        return false;
                    }
                    Some((_stream, line)) => {
                        if pending.len() < MAX_LINES_PER_FLUSH {
                            pending.push(line.clone());
                        } else {
                            dropped += 1;
                        }
                        if flush_at.is_none() {
                            flush_at = Some(Instant::now() + FLUSH_INTERVAL);
                        }
                        if pending.len() >= FLUSH_AT_LINES {
                            flush(db, agent, &mut pending, &mut dropped, &mut flushes);
                            flush_at = None;
                        }

                        // Checked before the status rules and independently of
                        // them: the same line both announces a merge request and
                        // shows the agent is working, and a status that did not
                        // change must not swallow the action.
                        if patterns.is_action(&line) {
                            raise_action(db, agent, &line);
                        }

                        if let Some(next) = patterns.classify(&line) {
                            if next != status {
                                publish_status(db, agent.id, &status, next, "");
                                status = next.to_string();
                                if next == NEEDS_HELP {
                                    raise_help_request(db, agent, &line);
                                }
                            }
                        }
                        // Any line refreshes the idle countdown, including one that
                        // did not change the status: the agent is demonstrably
                        // alive. Only `working` is allowed to decay — `error`,
                        // `needs_help` and `done` are conclusions the user has to
                        // see, and a timer must not quietly retire them.
                        idle_at = if status == WORKING {
                            Some(Instant::now() + idle_after)
                        } else {
                            None
                        };
                    }
                }
            }

            _ = tokio::time::sleep_until(flush_at.unwrap_or_else(Instant::now)),
                if flush_at.is_some() => {
                flush(db, agent, &mut pending, &mut dropped, &mut flushes);
                flush_at = None;
            }

            _ = tokio::time::sleep_until(idle_at.unwrap_or_else(Instant::now)),
                if idle_at.is_some() => {
                idle_at = None;
                if status == WORKING {
                    publish_status(db, agent.id, &status, IDLE, "");
                    status = IDLE.to_string();
                }
            }
        }
    }
}

fn spawn_forwarder<R>(reader: R, stream: Stream, tx: mpsc::Sender<(Stream, String)>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tauri::async_runtime::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            // A full channel means the consumer is behind; blocking here applies
            // backpressure to the pipe instead of growing memory without bound.
            if tx.send((stream, line)).await.is_err() {
                break; // watch gone
            }
        }
    });
}

/// Writes the batch and broadcasts it as one event.
fn flush(
    db: &DbPool,
    agent: &ExtAgent,
    pending: &mut Vec<String>,
    dropped: &mut usize,
    flushes: &mut u32,
) {
    if *dropped > 0 {
        pending.push(format!(
            "[claude-board] dropped {} line(s) — source is faster than the board can store",
            dropped
        ));
        *dropped = 0;
    }
    if pending.is_empty() {
        return;
    }
    let batch = std::mem::take(pending);
    if let Err(e) = ext_agents::insert_lines(db, agent.id, &batch) {
        log::error!("agent_watch: could not store lines: {}", e);
        return;
    }

    *flushes = flushes.wrapping_add(1);
    if *flushes % PRUNE_EVERY_FLUSHES == 0 {
        ext_agents::prune(db, agent.id, agent.max_lines);
    }

    emit(
        "agent:log",
        json!({
            "agentId": agent.id,
            "lines": batch.iter().map(|l| json!({ "line": l, "kind": "line" })).collect::<Vec<_>>(),
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(kind: &str, source: &str) -> ExtAgent {
        ExtAgent {
            id: 1,
            name: "a".into(),
            avatar_variant: "beam".into(),
            avatar_seed: String::new(),
            source_kind: kind.into(),
            source: source.into(),
            enabled: true,
            idle_after_secs: 45,
            working_pattern: String::new(),
            error_pattern: String::new(),
            help_pattern: String::new(),
            done_pattern: String::new(),
            action_pattern: String::new(),
            status: OFFLINE.into(),
            last_line: String::new(),
            last_seen_at: None,
            max_lines: 5000,
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn a_file_source_becomes_a_following_tail() {
        let argv = build_argv(&agent("file", "/tmp/x.log")).unwrap();
        assert_eq!(argv, vec!["/usr/bin/tail", "-F", "-n", "50", "/tmp/x.log"]);
    }

    #[test]
    fn a_command_source_is_split_without_a_shell() {
        let argv = build_argv(&agent("command", "kubectl logs -f deploy/x -n ns")).unwrap();
        // No `sh -c`: the first element is the program the watcher will kill.
        assert_eq!(argv[0], "kubectl");
        assert_eq!(argv.len(), 6);
    }

    #[test]
    fn quoted_arguments_survive_splitting() {
        let argv = build_argv(&agent("command", r#"my-agent --label "two words""#)).unwrap();
        assert_eq!(argv, vec!["my-agent", "--label", "two words"]);
    }

    #[test]
    fn tilde_in_a_file_source_is_expanded() {
        std::env::set_var("HOME", "/Users/test");
        let argv = build_argv(&agent("file", "~/logs/a.log")).unwrap();
        assert_eq!(argv[4], "/Users/test/logs/a.log");
    }

    #[test]
    fn validation_rejects_what_the_watcher_could_not_run() {
        assert!(validate_source("file", "  ").is_err());
        assert!(validate_source("command", "'unbalanced").is_err());
        assert!(validate_source("elsewhere", "x").is_err());
        assert!(validate_source("command", "kubectl logs -f x").is_ok());
        assert!(validate_source("file", "~/a.log").is_ok());
    }

    #[test]
    fn pattern_validation_names_the_field_it_rejected() {
        let err = validate_pattern("errorPattern", &Some("(unclosed".into())).unwrap_err();
        assert!(err.starts_with("errorPattern:"), "got {err}");
        assert!(validate_pattern("x", &Some(String::new())).is_ok());
        assert!(validate_pattern("x", &None).is_ok());
    }

    #[test]
    fn with_no_patterns_any_line_counts_as_working() {
        let p = Patterns::compile(&agent("file", "/tmp/x"));
        assert_eq!(p.classify("anything at all"), Some(WORKING));
    }

    #[test]
    fn help_outranks_error_and_work() {
        let mut a = agent("file", "/tmp/x");
        a.help_pattern = "(?i)needs input".into();
        a.error_pattern = "(?i)error".into();
        let p = Patterns::compile(&a);
        // A line that trips both must be read as a request for help: the user can
        // act on that, whereas an error is only news.
        assert_eq!(
            p.classify("ERROR: needs input to continue"),
            Some(NEEDS_HELP)
        );
        assert_eq!(p.classify("ERROR: exploded"), Some(ERROR));
    }

    #[test]
    fn a_working_pattern_makes_unmatched_lines_say_nothing() {
        let mut a = agent("file", "/tmp/x");
        a.working_pattern = "(?i)remediat".into();
        let p = Patterns::compile(&a);
        assert_eq!(p.classify("remediating canary"), Some(WORKING));
        // Not evidence of work, so the status is left as it was rather than being
        // forced to `working` by unrelated chatter.
        assert_eq!(p.classify("listening on port 8080"), None);
    }

    #[test]
    fn done_is_recognised_before_the_default_working_verdict() {
        let mut a = agent("file", "/tmp/x");
        a.done_pattern = "(?i)review complete".into();
        let p = Patterns::compile(&a);
        assert_eq!(p.classify("Review complete"), Some(DONE));
    }

    #[test]
    fn a_recorded_pid_is_only_reaped_when_it_is_still_our_tail() {
        // The identity check is the whole safety of reaping: pids get recycled, and
        // killing whatever now holds one is far worse than leaking a tail.
        let a = agent("file", "/tmp/x.log");
        let expected = build_argv(&a).unwrap().join(" ");

        // Exactly what we would have spawned: ours, and safe to kill.
        assert_eq!(expected, "/usr/bin/tail -F -n 50 /tmp/x.log");
        // Anything else is left alone, including a tail of a different file.
        assert_ne!(expected, "/usr/bin/tail -F -n 50 /tmp/other.log");
        assert_ne!(expected, "/usr/bin/vim");
    }

    #[test]
    fn an_edited_source_no_longer_matches_its_old_tail() {
        // An agent edited between runs would otherwise have its new argv compared
        // against the old process and, on a match, kill something arbitrary.
        let before = build_argv(&agent("file", "/tmp/before.log"))
            .unwrap()
            .join(" ");
        let after = build_argv(&agent("file", "/tmp/after.log"))
            .unwrap()
            .join(" ");
        assert_ne!(before, after);
    }

    #[test]
    fn command_of_reports_nothing_for_a_pid_that_does_not_exist() {
        // Reaping treats "gone" and "not ours" the same way: do nothing.
        assert!(command_of(999_999_999).is_none());
    }

    #[test]
    fn command_of_can_see_this_very_process() {
        let me = std::process::id() as i64;
        assert!(command_of(me).is_some(), "should see its own command line");
    }

    #[test]
    fn an_action_line_is_recognised_without_changing_the_status() {
        let mut a = agent("file", "/tmp/x");
        a.action_pattern = r#""status":"draft_mr_created""#.into();
        let p = Patterns::compile(&a);
        let line = r#"{"repository":"kscript-alerts-canary","status":"draft_mr_created","url":"https://git.kiyotaka.dev/x/-/merge_requests/24"}"#;

        assert!(p.is_action(line));
        // Producing a merge request is not a state the agent is in — it carries on
        // working — so the same line still reads as work.
        assert_eq!(p.classify(line), Some(WORKING));
    }

    #[test]
    fn the_link_is_lifted_out_of_the_line() {
        let line = r#"{"status":"draft_mr_created","url":"https://git.kiyotaka.dev/home/kiyotaka/js-backend/kscript-alerts-canary/-/merge_requests/24"}"#;
        assert_eq!(
            first_url(line).as_deref(),
            Some("https://git.kiyotaka.dev/home/kiyotaka/js-backend/kscript-alerts-canary/-/merge_requests/24")
        );
    }

    #[test]
    fn trailing_punctuation_is_not_part_of_the_link() {
        // The URL is usually inside JSON or a sentence.
        assert_eq!(
            first_url("opened https://example.com/mr/7.").as_deref(),
            Some("https://example.com/mr/7")
        );
        assert_eq!(
            first_url("see (https://example.com/mr/7)").as_deref(),
            Some("https://example.com/mr/7")
        );
        assert_eq!(first_url("no link here"), None);
    }

    #[test]
    fn an_agent_with_no_action_pattern_never_raises_one() {
        let p = Patterns::compile(&agent("file", "/tmp/x"));
        assert!(!p.is_action(r#"{"status":"draft_mr_created"}"#));
    }

    #[test]
    fn an_invalid_stored_pattern_degrades_instead_of_killing_the_watch() {
        let mut a = agent("file", "/tmp/x");
        a.help_pattern = "(unclosed".into();
        let p = Patterns::compile(&a);
        assert!(p.help.is_none());
        // Still classifies, just without the broken rule.
        assert_eq!(p.classify("needs input"), Some(WORKING));
    }
}
