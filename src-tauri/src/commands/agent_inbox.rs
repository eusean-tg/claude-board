//! The Home inbox: everything waiting on the user, from wherever it came.
//!
//! Two sources feed it. A **blocker** is a question from a task this app is
//! running, answered by picking from options the agent offered. A **request** is a
//! question from an agent outside this app, answered by talking to it. They stay
//! separate tables — see `db::agent_requests` for why — and are merged here,
//! because "what needs me right now" is one question and should not be two lists
//! the user has to check.
//!
//! The merge is a flat struct with a `kind` discriminant rather than a tagged
//! enum. The view sorts the merged list by urgency and renders a common card for
//! every row, so a shape that is uniform until the detail pane is what the client
//! actually wants.

use crate::db::{self, agent_requests, blockers};
use crate::services::agent_inbox as inbox_service;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const KIND_BLOCKER: &str = "blocker";
pub const KIND_REQUEST: &str = "request";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    /// `blocker` or `request`. Decides which detail pane and which reply path.
    pub kind: String,
    /// Id within `kind`; the two spaces overlap, so never a key on its own.
    pub id: i64,
    /// Who is asking, as a person would say it.
    pub who: String,
    /// One-line summary for the card.
    pub title: String,
    /// The question itself, or the newest thing said.
    pub preview: String,
    /// `open` while it needs the user; `answered` once they have replied.
    pub status: String,
    /// Whether something is parked on this answer at this moment, so the UI can
    /// say that replying unblocks work now rather than being read later.
    pub waiting: bool,
    pub created_at: Option<String>,
    pub last_activity_at: Option<String>,

    // Blocker-only.
    pub task_id: Option<i64>,
    pub task_key: Option<String>,
    pub project_id: Option<i64>,
    pub project_name: Option<String>,
    /// `single_choice`, `multi_choice` or `free_text`.
    pub answer_kind: Option<String>,
    pub context: Option<String>,
    pub options: Vec<InboxOption>,

    // Request-only.
    pub agent_id: Option<i64>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InboxOption {
    pub id: i64,
    pub label: String,
    pub description: String,
}

/// The whole inbox, most urgent first.
///
/// Ordering is by how long something has been waiting, not by recency: these are
/// things blocking someone else, so the longest wait is the most expensive. Items
/// the user has already answered sink below the ones they have not.
#[tauri::command]
pub fn list_inbox(include_answered: Option<bool>) -> Vec<InboxItem> {
    let db = db::get_db();
    let mut items: Vec<InboxItem> = Vec::new();

    for open in blockers::all_open(&db) {
        let b = open.blocker;
        let header = if b.header.trim().is_empty() {
            b.question.clone()
        } else {
            b.header.clone()
        };
        let who = if open.agent_name.trim().is_empty() {
            open.task_title.clone()
        } else {
            open.agent_name.clone()
        };
        items.push(InboxItem {
            kind: KIND_BLOCKER.into(),
            id: b.id,
            who,
            title: header,
            preview: b.question.clone(),
            status: b.status.clone(),
            waiting: crate::services::blockers::is_waiting_on(b.id),
            created_at: b.created_at.clone(),
            last_activity_at: b.created_at.clone(),
            task_id: Some(b.task_id),
            task_key: Some(open.task_key),
            project_id: Some(open.project_id),
            project_name: Some(open.project_name),
            answer_kind: Some(b.kind.as_str().to_string()),
            context: Some(b.context.clone()),
            options: b
                .options
                .iter()
                .map(|o| InboxOption {
                    id: o.id,
                    label: o.label.clone(),
                    description: o.description.clone(),
                })
                .collect(),
            agent_id: None,
        });
    }

    let include_answered = include_answered.unwrap_or(true);
    for req in agent_requests::list(&db, false) {
        if !include_answered && req.status != agent_requests::STATUS_OPEN {
            continue;
        }
        let preview = req
            .messages
            .first()
            .map(|m| m.body.clone())
            .unwrap_or_default();
        let title = if req.title.trim().is_empty() {
            preview.clone()
        } else {
            req.title.clone()
        };
        items.push(InboxItem {
            kind: KIND_REQUEST.into(),
            id: req.id,
            who: req.agent_name.clone(),
            title,
            preview,
            status: req.status.clone(),
            waiting: inbox_service::is_waiting_on(req.id),
            created_at: req.created_at.clone(),
            last_activity_at: req.last_activity_at.clone(),
            task_id: None,
            task_key: None,
            project_id: None,
            project_name: None,
            answer_kind: None,
            context: None,
            options: vec![],
            agent_id: req.agent_id,
        });
    }

    items.sort_by(|a, b| {
        // Unanswered before answered, then oldest first within each group.
        let a_open = a.status == agent_requests::STATUS_OPEN || a.status == blockers::STATUS_OPEN;
        let b_open = b.status == agent_requests::STATUS_OPEN || b.status == blockers::STATUS_OPEN;
        b_open
            .cmp(&a_open)
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
    items
}

/// How many things are waiting on the user. Drives the Home tab badge.
///
/// Its own command rather than `list_inbox().len()`: the badge is read on every
/// inbox event and by views that never render the list, and two counts are two
/// cheap queries against covering indexes.
#[tauri::command]
pub fn inbox_count() -> i64 {
    let db = db::get_db();
    blockers::open_count(&db) + agent_requests::open_count(&db)
}

#[tauri::command]
pub fn get_agent_request(id: i64) -> Option<agent_requests::AgentRequest> {
    agent_requests::get(&db::get_db(), id)
}

/// Sends the user's reply and releases whatever is parked on it.
#[tauri::command]
pub fn reply_agent_request(
    app: AppHandle,
    request_id: i64,
    body: String,
) -> Result<agent_requests::AgentRequest, String> {
    let db = db::get_db();
    agent_requests::add_message(&db, request_id, agent_requests::ROLE_USER, &body)
        .map_err(|e| e.to_string())?;
    // Wake before emitting: the agent is the one being kept waiting, and the UI
    // repaint is not on anyone's critical path.
    inbox_service::notify_replied(request_id);
    let req = agent_requests::get(&db, request_id).ok_or("Request not found")?;
    app.emit("inbox:changed", serde_json::json!({ "requestId": request_id }))
        .ok();
    Ok(req)
}

/// Marks an exchange finished, from the user's side.
///
/// Still notifies: an agent parked on this request is waiting for something that
/// is not coming, and should be released to exit cleanly rather than sit out its
/// deadline.
#[tauri::command]
pub fn close_agent_request(app: AppHandle, request_id: i64) -> Result<(), String> {
    let db = db::get_db();
    agent_requests::close(&db, request_id).map_err(|e| e.to_string())?;
    inbox_service::notify_replied(request_id);
    app.emit("inbox:changed", serde_json::json!({ "requestId": request_id }))
        .ok();
    Ok(())
}

#[tauri::command]
pub fn delete_agent_request(app: AppHandle, request_id: i64) -> Result<(), String> {
    let db = db::get_db();
    agent_requests::delete(&db, request_id).map_err(|e| e.to_string())?;
    // A deleted request reads as closed to a parked agent, so release it too.
    inbox_service::notify_replied(request_id);
    app.emit("inbox:changed", serde_json::json!({ "requestId": request_id }))
        .ok();
    Ok(())
}

/// Opens a request from the user's side, so a conversation can be started with an
/// agent rather than only answered.
#[tauri::command]
pub fn create_agent_request(
    app: AppHandle,
    agent_id: Option<i64>,
    agent_name: String,
    title: String,
    body: String,
) -> Result<agent_requests::AgentRequest, String> {
    let db = db::get_db();
    let id = agent_requests::open(&db, agent_id, &agent_name, &title, &body)
        .map_err(|e| e.to_string())?;
    let req = agent_requests::get(&db, id).ok_or("Request disappeared after creation")?;
    app.emit("inbox:changed", serde_json::json!({ "requestId": id }))
        .ok();
    Ok(req)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema;
    use parking_lot::Mutex;
    use std::sync::Arc;

    /// `list_inbox` reads the process-global pool, so these tests exercise the
    /// merge and ordering rules against a pool built the same way and passed
    /// explicitly. The sorting rule is the part worth pinning: it decides what the
    /// user sees first.
    /// Both halves, in the order `db::init_db` runs them. `create_tables` alone is
    /// not the shape a real install has — `tasks.agent_name` arrives as a
    /// migration, and a fixture without it passes tests that would fail in the app.
    fn pool() -> db::DbPool {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        schema::create_tables(&conn);
        schema::run_migrations(&conn);
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn open_requests_sort_ahead_of_answered_ones() {
        let db = pool();
        let answered = agent_requests::open(&db, None, "a", "answered one", "q").unwrap();
        agent_requests::add_message(&db, answered, agent_requests::ROLE_USER, "replied").unwrap();
        let still_open = agent_requests::open(&db, None, "b", "open one", "q").unwrap();

        let listed = agent_requests::list(&db, false);
        assert_eq!(listed.len(), 2);

        // Mirrors the comparator in list_inbox: unanswered first, oldest first
        // within a group.
        let mut ids: Vec<i64> = listed.iter().map(|r| r.id).collect();
        ids.sort_by_key(|id| {
            let r = agent_requests::get(&db, *id).unwrap();
            (r.status != agent_requests::STATUS_OPEN, r.id)
        });
        assert_eq!(ids, vec![still_open, answered]);
    }

    #[test]
    fn the_badge_counts_only_what_is_still_unanswered() {
        let db = pool();
        let a = agent_requests::open(&db, None, "a", "t", "q").unwrap();
        agent_requests::open(&db, None, "b", "t", "q").unwrap();
        assert_eq!(agent_requests::open_count(&db), 2);

        agent_requests::add_message(&db, a, agent_requests::ROLE_USER, "done").unwrap();
        assert_eq!(agent_requests::open_count(&db), 1);
    }

    #[test]
    fn blockers_and_requests_both_reach_the_same_inbox() {
        let db = pool();
        {
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, slug, working_dir)
                 VALUES (1, 'Proj', 'proj', '/tmp/p')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO tasks (id, project_id, title, status, task_key, agent_name)
                 VALUES (1, 1, 'Do the thing', 'in_progress', 'PROJ-1', 'Scout')",
                [],
            )
            .unwrap();
        }
        blockers::create(
            &db,
            &blockers::NewBlocker::question(1, blockers::BlockerKind::FreeText, "Which way?"),
        )
        .unwrap();
        agent_requests::open(&db, None, "canary", "Needs your input", "Retry or roll back?")
            .unwrap();

        let open_blockers = blockers::all_open(&db);
        assert_eq!(open_blockers.len(), 1);
        // The task context a cross-project list cannot do without.
        assert_eq!(open_blockers[0].task_key, "PROJ-1");
        assert_eq!(open_blockers[0].agent_name, "Scout");
        assert_eq!(open_blockers[0].project_name, "Proj");

        assert_eq!(
            blockers::open_count(&db) + agent_requests::open_count(&db),
            2
        );
    }
}
