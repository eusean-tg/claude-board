//! Agents running outside this app, and the output the board tails from them.
//!
//! The rows here describe a *watch*, not a run: a name, where to read output
//! from, and the last thing that was seen. Everything about liveness — whether a
//! tail is currently attached — lives in `services::agent_watch`, because it is
//! process state and does not survive a restart.
//!
//! Serialisation is camelCase throughout, unlike most entities in this module.
//! The same structs go out as both command return values and Tauri event
//! payloads, and the payloads elsewhere in the app are hand-built camelCase
//! (`claude::events`), so one convention across both is worth the local
//! inconsistency.

use super::DbPool;
use crate::error::AppError;
use rusqlite::{params, Row};
use serde::{Deserialize, Serialize};

/// Longest line the board will store. Anything past this is truncated with an
/// ellipsis: a source that emits a megabyte on one line is a source that would
/// otherwise put a megabyte in every event payload.
const MAX_LINE_LEN: usize = 4000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtAgent {
    pub id: i64,
    pub name: String,
    pub avatar_variant: String,
    pub avatar_seed: String,
    pub source_kind: String,
    pub source: String,
    pub enabled: bool,
    pub idle_after_secs: i64,
    pub working_pattern: String,
    pub error_pattern: String,
    pub help_pattern: String,
    pub done_pattern: String,
    /// Matches a line announcing something the user must act on. Unlike the
    /// others it does not change `status`.
    pub action_pattern: String,
    pub status: String,
    pub last_line: String,
    pub last_seen_at: Option<String>,
    pub max_lines: i64,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtAgentLog {
    pub id: i64,
    pub agent_id: i64,
    pub line: String,
    pub kind: String,
    pub created_at: Option<String>,
}

/// The writable half of an agent row. One struct for create and update so the
/// two cannot disagree about which fields exist.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInput {
    pub name: String,
    #[serde(default)]
    pub avatar_variant: Option<String>,
    #[serde(default)]
    pub avatar_seed: Option<String>,
    pub source_kind: String,
    pub source: String,
    #[serde(default)]
    pub idle_after_secs: Option<i64>,
    #[serde(default)]
    pub working_pattern: Option<String>,
    #[serde(default)]
    pub error_pattern: Option<String>,
    #[serde(default)]
    pub help_pattern: Option<String>,
    #[serde(default)]
    pub done_pattern: Option<String>,
    #[serde(default)]
    pub action_pattern: Option<String>,
    #[serde(default)]
    pub max_lines: Option<i64>,
}

fn row_to(row: &Row) -> rusqlite::Result<ExtAgent> {
    Ok(ExtAgent {
        id: row.get("id")?,
        name: row.get("name")?,
        avatar_variant: row
            .get::<_, Option<String>>("avatar_variant")?
            .unwrap_or_else(|| "beam".into()),
        avatar_seed: row
            .get::<_, Option<String>>("avatar_seed")?
            .unwrap_or_default(),
        source_kind: row.get("source_kind")?,
        source: row.get("source")?,
        enabled: row.get::<_, Option<i64>>("enabled")?.unwrap_or(1) != 0,
        idle_after_secs: row.get::<_, Option<i64>>("idle_after_secs")?.unwrap_or(45),
        working_pattern: row
            .get::<_, Option<String>>("working_pattern")?
            .unwrap_or_default(),
        error_pattern: row
            .get::<_, Option<String>>("error_pattern")?
            .unwrap_or_default(),
        help_pattern: row
            .get::<_, Option<String>>("help_pattern")?
            .unwrap_or_default(),
        done_pattern: row
            .get::<_, Option<String>>("done_pattern")?
            .unwrap_or_default(),
        action_pattern: row
            .get::<_, Option<String>>("action_pattern")?
            .unwrap_or_default(),
        status: row
            .get::<_, Option<String>>("status")?
            .unwrap_or_else(|| "offline".into()),
        last_line: row
            .get::<_, Option<String>>("last_line")?
            .unwrap_or_default(),
        last_seen_at: row.get("last_seen_at")?,
        max_lines: row.get::<_, Option<i64>>("max_lines")?.unwrap_or(5000),
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn log_row_to(row: &Row) -> rusqlite::Result<ExtAgentLog> {
    Ok(ExtAgentLog {
        id: row.get("id")?,
        agent_id: row.get("agent_id")?,
        line: row.get("line")?,
        kind: row.get("kind")?,
        created_at: row.get("created_at")?,
    })
}

/// Clamps a line to [`MAX_LINE_LEN`], respecting char boundaries.
fn clamp_line(line: &str) -> String {
    if line.len() <= MAX_LINE_LEN {
        return line.to_string();
    }
    let cut = line
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|i| *i <= MAX_LINE_LEN)
        .last()
        .unwrap_or(0);
    format!("{}…", &line[..cut])
}

pub fn list(db: &DbPool) -> Vec<ExtAgent> {
    let conn = db.lock();
    let mut stmt = match conn.prepare("SELECT * FROM ext_agents ORDER BY name COLLATE NOCASE") {
        Ok(s) => s,
        Err(e) => {
            log::error!("ext_agents::list: {}", e);
            return vec![];
        }
    };
    let result = match stmt.query_map([], row_to) {
        Ok(rows) => rows.flatten().collect(),
        Err(e) => {
            log::error!("ext_agents::list: {}", e);
            vec![]
        }
    };
    result
}

pub fn list_enabled(db: &DbPool) -> Vec<ExtAgent> {
    list(db).into_iter().filter(|a| a.enabled).collect()
}

pub fn get(db: &DbPool, id: i64) -> Option<ExtAgent> {
    let conn = db.lock();
    conn.query_row("SELECT * FROM ext_agents WHERE id=?1", params![id], row_to)
        .ok()
}

pub fn create(db: &DbPool, input: &AgentInput) -> Result<i64, AppError> {
    let conn = db.lock();
    conn.execute(
        "INSERT INTO ext_agents
            (name, avatar_variant, avatar_seed, source_kind, source, idle_after_secs,
             working_pattern, error_pattern, help_pattern, done_pattern, action_pattern,
             max_lines)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![
            input.name.trim(),
            input.avatar_variant.as_deref().unwrap_or("beam"),
            input.avatar_seed.as_deref().unwrap_or(""),
            input.source_kind,
            input.source.trim(),
            input.idle_after_secs.unwrap_or(45),
            input.working_pattern.as_deref().unwrap_or(""),
            input.error_pattern.as_deref().unwrap_or(""),
            input.help_pattern.as_deref().unwrap_or(""),
            input.done_pattern.as_deref().unwrap_or(""),
            input.action_pattern.as_deref().unwrap_or(""),
            input.max_lines.unwrap_or(5000),
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn update(db: &DbPool, id: i64, input: &AgentInput) -> Result<(), AppError> {
    let conn = db.lock();
    let changed = conn.execute(
        "UPDATE ext_agents SET
            name=?2, avatar_variant=?3, avatar_seed=?4, source_kind=?5, source=?6,
            idle_after_secs=?7, working_pattern=?8, error_pattern=?9,
            help_pattern=?10, done_pattern=?11, action_pattern=?12, max_lines=?13,
            updated_at=datetime('now','localtime')
         WHERE id=?1",
        params![
            id,
            input.name.trim(),
            input.avatar_variant.as_deref().unwrap_or("beam"),
            input.avatar_seed.as_deref().unwrap_or(""),
            input.source_kind,
            input.source.trim(),
            input.idle_after_secs.unwrap_or(45),
            input.working_pattern.as_deref().unwrap_or(""),
            input.error_pattern.as_deref().unwrap_or(""),
            input.help_pattern.as_deref().unwrap_or(""),
            input.done_pattern.as_deref().unwrap_or(""),
            input.action_pattern.as_deref().unwrap_or(""),
            input.max_lines.unwrap_or(5000),
        ],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("Agent {} not found", id)));
    }
    Ok(())
}

pub fn set_enabled(db: &DbPool, id: i64, enabled: bool) -> Result<(), AppError> {
    let conn = db.lock();
    conn.execute(
        "UPDATE ext_agents SET enabled=?2, updated_at=datetime('now','localtime') WHERE id=?1",
        params![id, if enabled { 1 } else { 0 }],
    )?;
    Ok(())
}

pub fn delete(db: &DbPool, id: i64) -> Result<(), AppError> {
    let conn = db.lock();
    conn.execute("DELETE FROM ext_agents WHERE id=?1", params![id])?;
    Ok(())
}

/// Records a status change and the history row that marks it in the console.
///
/// Both writes happen under one lock so a reader cannot observe a status that has
/// no transition row, which would leave a gap in the console narrative.
pub fn set_status(db: &DbPool, id: i64, status: &str, note: &str) {
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE ext_agents SET status=?2, updated_at=datetime('now','localtime') WHERE id=?1",
        params![id, status],
    ) {
        log::error!("ext_agents::set_status: {}", e);
        return;
    }
    let line = if note.is_empty() {
        status.to_string()
    } else {
        format!("{status} · {note}")
    };
    if let Err(e) = conn.execute(
        "INSERT INTO ext_agent_logs (agent_id, line, kind) VALUES (?1, ?2, 'status')",
        params![id, clamp_line(&line)],
    ) {
        log::error!("ext_agents::set_status log: {}", e);
    }
}

/// Appends a batch of output lines in one transaction.
///
/// Batched because the alternative — a transaction per line — takes the app-wide
/// connection mutex once per line, and a `kubectl logs -f` on a busy deployment
/// would then starve every other writer in the process.
pub fn insert_lines(db: &DbPool, id: i64, lines: &[String]) -> Result<(), AppError> {
    if lines.is_empty() {
        return Ok(());
    }
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    {
        let mut stmt = tx
            .prepare("INSERT INTO ext_agent_logs (agent_id, line, kind) VALUES (?1, ?2, 'line')")?;
        for line in lines {
            stmt.execute(params![id, clamp_line(line)])?;
        }
    }
    if let Some(last) = lines.last() {
        tx.execute(
            "UPDATE ext_agents
                SET last_line=?2, last_seen_at=datetime('now','localtime')
              WHERE id=?1",
            params![id, clamp_line(last)],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Newest-last page of an agent's console, oldest bounded by `before_id` when
/// paging backwards.
pub fn logs(db: &DbPool, id: i64, limit: i64, before_id: Option<i64>) -> Vec<ExtAgentLog> {
    let conn = db.lock();
    // Selected newest-first so LIMIT keeps the newest rows, then reversed for
    // display. Ordering ascending with a LIMIT would return the oldest page.
    let mut stmt = match conn.prepare(
        "SELECT * FROM ext_agent_logs
          WHERE agent_id=?1 AND (?2 IS NULL OR id < ?2)
          ORDER BY id DESC LIMIT ?3",
    ) {
        Ok(s) => s,
        Err(e) => {
            log::error!("ext_agents::logs: {}", e);
            return vec![];
        }
    };
    let mut rows: Vec<ExtAgentLog> = match stmt.query_map(params![id, before_id, limit], log_row_to)
    {
        Ok(r) => r.flatten().collect(),
        Err(e) => {
            log::error!("ext_agents::logs: {}", e);
            return vec![];
        }
    };
    rows.reverse();
    rows
}

/// Drops all but the newest `max_lines` rows for one agent.
pub fn prune(db: &DbPool, id: i64, max_lines: i64) {
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "DELETE FROM ext_agent_logs
          WHERE agent_id=?1
            AND id <= COALESCE(
                (SELECT id FROM ext_agent_logs
                  WHERE agent_id=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2),
                -1)",
        params![id, max_lines],
    ) {
        log::error!("ext_agents::prune: {}", e);
    }
}

/// Remembers which process is tailing this agent, so a crash can be cleaned up
/// after. `None` clears it, which is what a watch that ended properly does.
pub fn set_watch_pid(db: &DbPool, id: i64, pid: Option<i64>) {
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE ext_agents SET watch_pid=?2 WHERE id=?1",
        params![id, pid],
    ) {
        log::error!("ext_agents::set_watch_pid: {}", e);
    }
}

/// Every agent that has a tail process recorded against it.
///
/// Read once at boot. A row here means the previous run did not get to clear it —
/// it was killed, or it crashed — so the process it names may still be running with
/// nothing left to write to.
pub fn recorded_watch_pids(db: &DbPool) -> Vec<(i64, i64)> {
    let conn = db.lock();
    let mut stmt =
        match conn.prepare("SELECT id, watch_pid FROM ext_agents WHERE watch_pid IS NOT NULL") {
            Ok(s) => s,
            Err(e) => {
                log::error!("ext_agents::recorded_watch_pids: {}", e);
                return vec![];
            }
        };
    let result = match stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))) {
        Ok(rows) => rows.flatten().collect(),
        Err(e) => {
            log::error!("ext_agents::recorded_watch_pids: {}", e);
            vec![]
        }
    };
    result
}

/// Flips agents left `working` by a crash or a force quit back to `idle`.
///
/// Called once at boot, before any watcher starts. Without it the board opens
/// claiming work is in progress that died with the previous process — the one
/// reading it is looking for exactly that signal, so a stale one is worse than
/// none.
///
/// Only `working`. Resting states (`error`, `needs_help`, `done`) are conclusions
/// the user still needs to see, and `offline` is left alone because it is already
/// true until a watch says otherwise — rewriting it to `idle` would show a
/// permanently broken source as healthy for the first few seconds of every launch.
pub fn clear_stale_working(db: &DbPool) {
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE ext_agents SET status='idle' WHERE status='working' AND enabled=1",
        [],
    ) {
        log::error!("ext_agents::clear_stale_working: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema;
    use parking_lot::Mutex;
    use std::sync::Arc;

    fn pool() -> DbPool {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        schema::create_tables(&conn);
        schema::run_migrations(&conn);
        Arc::new(Mutex::new(conn))
    }

    fn input(name: &str) -> AgentInput {
        AgentInput {
            name: name.into(),
            avatar_variant: None,
            avatar_seed: None,
            source_kind: "file".into(),
            source: "/tmp/x.log".into(),
            idle_after_secs: None,
            working_pattern: None,
            error_pattern: None,
            help_pattern: None,
            done_pattern: None,
            action_pattern: None,
            max_lines: None,
        }
    }

    #[test]
    fn create_then_read_round_trips() {
        let db = pool();
        let id = create(&db, &input("canary")).unwrap();
        let agent = get(&db, id).unwrap();
        assert_eq!(agent.name, "canary");
        assert!(agent.enabled);
        assert_eq!(agent.status, "offline");
        assert_eq!(agent.idle_after_secs, 45);
    }

    #[test]
    fn logs_return_oldest_first_but_keep_the_newest_page() {
        let db = pool();
        let id = create(&db, &input("a")).unwrap();
        let lines: Vec<String> = (1..=5).map(|n| format!("line {n}")).collect();
        insert_lines(&db, id, &lines).unwrap();

        // A limit smaller than the history must keep the *newest* rows, still in
        // reading order.
        let page = logs(&db, id, 3, None);
        assert_eq!(
            page.iter().map(|l| l.line.as_str()).collect::<Vec<_>>(),
            vec!["line 3", "line 4", "line 5"]
        );
    }

    #[test]
    fn insert_lines_tracks_the_last_line() {
        let db = pool();
        let id = create(&db, &input("a")).unwrap();
        insert_lines(&db, id, &["first".into(), "second".into()]).unwrap();
        let agent = get(&db, id).unwrap();
        assert_eq!(agent.last_line, "second");
        assert!(agent.last_seen_at.is_some());
    }

    #[test]
    fn prune_keeps_only_the_newest_rows() {
        let db = pool();
        let id = create(&db, &input("a")).unwrap();
        let lines: Vec<String> = (1..=10).map(|n| format!("line {n}")).collect();
        insert_lines(&db, id, &lines).unwrap();

        prune(&db, id, 4);

        let kept = logs(&db, id, 100, None);
        assert_eq!(kept.len(), 4);
        assert_eq!(kept.first().unwrap().line, "line 7");
        assert_eq!(kept.last().unwrap().line, "line 10");
    }

    #[test]
    fn status_change_writes_a_console_transition() {
        let db = pool();
        let id = create(&db, &input("a")).unwrap();
        set_status(&db, id, "needs_help", "waiting on you");

        assert_eq!(get(&db, id).unwrap().status, "needs_help");
        let rows = logs(&db, id, 10, None);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "status");
        assert!(rows[0].line.contains("needs_help"));
    }

    #[test]
    fn overlong_lines_are_truncated_not_rejected() {
        let db = pool();
        let id = create(&db, &input("a")).unwrap();
        insert_lines(&db, id, &["x".repeat(MAX_LINE_LEN + 500)]).unwrap();
        let stored = &logs(&db, id, 1, None)[0].line;
        assert!(stored.len() <= MAX_LINE_LEN + 4, "got {}", stored.len());
        assert!(stored.ends_with('…'));
    }

    #[test]
    fn clear_stale_working_spares_states_the_user_has_not_seen() {
        let db = pool();
        let working = create(&db, &input("working")).unwrap();
        let helping = create(&db, &input("helping")).unwrap();
        let broken = create(&db, &input("broken")).unwrap();
        set_status(&db, working, "working", "");
        set_status(&db, helping, "needs_help", "");
        set_status(&db, broken, "offline", "");

        clear_stale_working(&db);

        assert_eq!(get(&db, working).unwrap().status, "idle");
        assert_eq!(get(&db, helping).unwrap().status, "needs_help");
        // Already true, and rewriting it would show a permanently broken source as
        // healthy for the first seconds of every launch.
        assert_eq!(get(&db, broken).unwrap().status, "offline");
    }

    #[test]
    fn deleting_an_agent_takes_its_logs() {
        let db = pool();
        let id = create(&db, &input("a")).unwrap();
        insert_lines(&db, id, &["one".into()]).unwrap();
        delete(&db, id).unwrap();
        assert!(logs(&db, id, 10, None).is_empty());
    }
}
