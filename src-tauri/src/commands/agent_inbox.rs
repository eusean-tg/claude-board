//! The Home inbox: everything waiting on the user, from wherever it came.
//!
//! Three sources feed it.
//!
//! * A **blocker** is a question from a task this app is running, answered by
//!   picking from options the agent offered.
//! * A **request** is a question from an agent outside this app, answered by
//!   talking to it.
//! * An **agent** item is a watched agent that is broken or stuck. It is not a
//!   question and has no reply — an agent whose preflight fails every run has
//!   nothing to ask, it is simply not working — but it is the most common reason
//!   the user is needed, so leaving it out made the page dishonest about being
//!   "everything waiting on you". Colouring the card on the Agents tab only helps
//!   someone already looking at that tab.
//!
//! Agent items are derived from live status rather than stored. That makes them
//! self-clearing: the row disappears when the next cycle succeeds, with no state
//! to reconcile and nothing for the user to dismiss. It also means a source that
//! flaps cannot accumulate rows.
//!
//! Blockers and requests stay separate tables — see `db::agent_requests` for why —
//! and all three are merged here, because "what needs me right now" is one
//! question and should not be three lists to check.
//!
//! The merge is a flat struct with a `kind` discriminant rather than a tagged
//! enum. The view sorts the merged list by urgency and renders a common card for
//! every row, so a shape that is uniform until the detail pane is what the client
//! actually wants.

use crate::db::{self, agent_requests, blockers, ext_agents};
use crate::services::agent_inbox as inbox_service;
use crate::services::agent_watch;
use serde::Serialize;
use std::collections::HashSet;
use tauri::{AppHandle, Emitter};

pub const KIND_BLOCKER: &str = "blocker";
pub const KIND_REQUEST: &str = "request";
pub const KIND_AGENT: &str = "agent";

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
    /// Request-only: `question` (reply to it) or `action` (go and do it).
    pub request_kind: Option<String>,
    /// Where to go for an action. Empty otherwise.
    pub link: Option<String>,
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
    /// Agent-only: the watcher status behind the row. Sent instead of a rendered
    /// label so the view can localise it through the same table the Agents tab
    /// uses, rather than this module inventing English the rest of the app
    /// translates.
    pub agent_status: Option<String>,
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
    let items = collect();
    if include_answered.unwrap_or(true) {
        items
    } else {
        items.into_iter().filter(|i| is_open(i)).collect()
    }
}

/// Whether an item is still waiting on the user.
///
/// One predicate shared by the list, the sort and the count, so the badge can
/// never disagree with the page it is a badge for.
fn is_open(item: &InboxItem) -> bool {
    item.status == agent_requests::STATUS_OPEN
}

/// Everything, from all three sources, sorted.
fn collect() -> Vec<InboxItem> {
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
            request_kind: None,
            link: None,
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
            agent_status: None,
        });
    }

    // Agents waiting on the user are represented by the question they asked, which
    // is richer than a status line and can be replied to; without this the same
    // stuck agent would appear twice.
    //
    // Only threads waiting on the *user*. A thread the user started is waiting on
    // the agent, and it says nothing about whether the agent is broken — suppressing
    // the status row for one of those would make an agent's own failure vanish from
    // the page the moment you asked it a question.
    let mut asked: HashSet<i64> = HashSet::new();

    for req in agent_requests::list(&db, false) {
        // Only questions. An action is something the agent handed over and moved
        // on from — it says nothing about whether the agent itself is healthy.
        if req.status == agent_requests::STATUS_OPEN && req.kind == agent_requests::KIND_QUESTION {
            if let Some(agent_id) = req.agent_id {
                asked.insert(agent_id);
            }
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
            request_kind: Some(req.kind.clone()),
            link: Some(req.link.clone()),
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
            agent_status: None,
        });
    }

    for agent in ext_agents::list(&db) {
        // A paused agent is not news: it is off because the user turned it off.
        if !agent.enabled || asked.contains(&agent.id) {
            continue;
        }
        // Same predicate the watcher uses to decide when to tell this page to
        // re-read, so the two cannot disagree about what counts as needing you.
        if !agent_watch::needs_user(&agent.status) {
            continue;
        }
        items.push(InboxItem {
            kind: KIND_AGENT.into(),
            id: agent.id,
            who: agent.name.clone(),
            // Empty: the view renders the localised status instead.
            title: String::new(),
            // The last line is the whole diagnosis for a failing agent, so it is the
            // preview rather than a generic "something went wrong".
            preview: agent.last_line.clone(),
            status: agent_requests::STATUS_OPEN.into(),
            // Nothing is parked on an answer, because there is no question.
            waiting: false,
            request_kind: None,
            link: None,
            // Sorted by when it went wrong, which is the only time that matters here.
            created_at: agent.last_seen_at.clone(),
            last_activity_at: agent.last_seen_at.clone(),
            task_id: None,
            task_key: None,
            project_id: None,
            project_name: None,
            answer_kind: None,
            context: None,
            options: vec![],
            agent_id: Some(agent.id),
            agent_status: Some(agent.status.clone()),
        });
    }

    items.sort_by(|a, b| {
        // Unanswered before answered, then oldest first within each group: these
        // block someone, so the longest wait is the most expensive.
        is_open(b)
            .cmp(&is_open(a))
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
    items
}

/// How many things are waiting on the user. Drives the Home tab badge.
///
/// Counted from the same collection the page renders rather than from its own
/// queries. Two counts drifting apart is the classic version of this bug — a badge
/// promising three things over a list showing two — and agent items in particular
/// cannot be counted with a `WHERE`, because whether one exists depends on whether
/// that agent already has an open question.
#[tauri::command]
pub fn inbox_count() -> i64 {
    collect().iter().filter(|i| is_open(i)).count() as i64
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
    app.emit(
        "inbox:changed",
        serde_json::json!({ "requestId": request_id }),
    )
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
    app.emit(
        "inbox:changed",
        serde_json::json!({ "requestId": request_id }),
    )
    .ok();
    Ok(())
}

#[tauri::command]
pub fn delete_agent_request(app: AppHandle, request_id: i64) -> Result<(), String> {
    let db = db::get_db();
    agent_requests::delete(&db, request_id).map_err(|e| e.to_string())?;
    // A deleted request reads as closed to a parked agent, so release it too.
    inbox_service::notify_replied(request_id);
    app.emit(
        "inbox:changed",
        serde_json::json!({ "requestId": request_id }),
    )
    .ok();
    Ok(())
}

/// Asks an agent something, rather than waiting for it to ask.
///
/// The first turn is the user's, so the thread is waiting on the agent and does not
/// count towards the Home badge — the user is not blocked on their own question.
/// The agent collects it from `GET /api/agents/pending` on its next cycle.
#[tauri::command]
pub fn create_agent_request(
    app: AppHandle,
    agent_id: Option<i64>,
    agent_name: String,
    title: String,
    body: String,
) -> Result<agent_requests::AgentRequest, String> {
    let db = db::get_db();
    let id = agent_requests::open_from_user(&db, agent_id, &agent_name, &title, &body)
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

    /// Mirrors the agent half of `collect`, which reads the process-global pool.
    fn agent_items(db: &db::DbPool) -> Vec<String> {
        let asked: HashSet<i64> = agent_requests::list(db, false)
            .into_iter()
            .filter(|r| {
                r.status == agent_requests::STATUS_OPEN && r.kind == agent_requests::KIND_QUESTION
            })
            .filter_map(|r| r.agent_id)
            .collect();
        ext_agents::list(db)
            .into_iter()
            .filter(|a| a.enabled && !asked.contains(&a.id) && agent_watch::needs_user(&a.status))
            .map(|a| a.name)
            .collect()
    }

    fn add_agent(db: &db::DbPool, name: &str, status: &str, enabled: bool) -> i64 {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO ext_agents (name, source_kind, source, status, enabled, last_line)
             VALUES (?1,'file','/tmp/x',?2,?3,'the last thing it said')",
            rusqlite::params![name, status, if enabled { 1 } else { 0 }],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn a_broken_agent_reaches_the_inbox_even_though_it_asked_nothing() {
        let db = pool();
        add_agent(&db, "perf-sentinel", agent_watch::ERROR, true);
        add_agent(&db, "stuck", agent_watch::NEEDS_HELP, true);
        // Not news: doing fine, or off because the user turned it off.
        add_agent(&db, "healthy", agent_watch::DONE, true);
        add_agent(&db, "busy", agent_watch::WORKING, true);
        add_agent(&db, "quiet", agent_watch::IDLE, true);
        add_agent(&db, "paused-and-broken", agent_watch::ERROR, false);

        let mut names = agent_items(&db);
        names.sort();
        assert_eq!(names, vec!["perf-sentinel", "stuck"]);
    }

    #[test]
    fn an_agent_that_already_asked_appears_once_as_its_question() {
        let db = pool();
        let id = add_agent(&db, "canary", agent_watch::NEEDS_HELP, true);
        agent_requests::open(&db, Some(id), "canary", "Needs your input", "which one?").unwrap();

        // The question is richer than a status line and can be replied to, so the
        // bare agent row is suppressed rather than shown alongside it.
        assert!(agent_items(&db).is_empty());

        // Once the exchange is closed the agent is still broken, so it comes back
        // as a status row.
        let req = agent_requests::live_for_agent(&db, id).unwrap();
        agent_requests::close(&db, req.id).unwrap();
        assert_eq!(agent_items(&db), vec!["canary"]);
    }

    #[test]
    fn an_agent_item_clears_itself_when_the_agent_recovers() {
        let db = pool();
        let id = add_agent(&db, "canary", agent_watch::ERROR, true);
        assert_eq!(agent_items(&db), vec!["canary"]);

        // Derived from live status, so a successful next cycle removes the row with
        // nothing for the user to dismiss.
        ext_agents::set_status(&db, id, agent_watch::DONE, "");
        assert!(agent_items(&db).is_empty());
    }

    #[test]
    fn asking_an_agent_something_does_not_hide_that_it_is_broken() {
        let db = pool();
        let id = add_agent(&db, "perf-sentinel", agent_watch::ERROR, true);

        // A thread the user started waits on the agent and says nothing about
        // whether the agent works, so the failure stays on the page.
        agent_requests::open_from_user(&db, Some(id), "perf-sentinel", "Ask", "why are you down?")
            .unwrap();

        assert_eq!(agent_items(&db), vec!["perf-sentinel"]);
        // And it is not something waiting on the user, so it must not be counted.
        assert_eq!(agent_requests::open_count(&db), 0);
    }

    #[test]
    fn a_user_started_thread_waits_on_the_agent_and_is_collectable_by_name() {
        let db = pool();
        agent_requests::open_from_user(&db, None, "canary", "Ask", "please re-run the canary")
            .unwrap();

        let pending = agent_requests::pending_for_agent(&db, "canary");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].status, agent_requests::STATUS_ANSWERED);
        assert_eq!(
            pending[0].messages.last().unwrap().role,
            agent_requests::ROLE_USER
        );

        // Once the agent answers, it is no longer pending for the agent — it is the
        // user's move again.
        agent_requests::add_message(&db, pending[0].id, agent_requests::ROLE_AGENT, "done")
            .unwrap();
        assert!(agent_requests::pending_for_agent(&db, "canary").is_empty());
        assert_eq!(agent_requests::open_count(&db), 1);
    }

    #[test]
    fn an_agents_own_question_is_never_pending_for_itself() {
        let db = pool();
        // The agent spoke last, so there is nothing for it to collect.
        agent_requests::open(&db, None, "canary", "Needs input", "which fix?").unwrap();
        assert!(agent_requests::pending_for_agent(&db, "canary").is_empty());
    }

    #[test]
    fn the_same_merge_request_is_raised_once_however_often_it_is_mentioned() {
        let db = pool();
        let id = add_agent(&db, "canary", agent_watch::DONE, true);
        let link = "https://git.kiyotaka.dev/x/-/merge_requests/24";

        let first =
            agent_requests::open_action(&db, Some(id), "canary", "Ready", "line", link).unwrap();
        assert!(first.is_some());

        // Later cycles mention it again; one row per mention would bury the ones
        // still unhandled.
        let again =
            agent_requests::open_action(&db, Some(id), "canary", "Ready", "line", link).unwrap();
        assert!(again.is_none());

        // A different merge request is a different thing to do.
        let other = agent_requests::open_action(
            &db,
            Some(id),
            "canary",
            "Ready",
            "line",
            "https://git.kiyotaka.dev/x/-/merge_requests/25",
        )
        .unwrap();
        assert!(other.is_some());
        assert_eq!(agent_requests::open_count(&db), 2);
    }

    #[test]
    fn a_handled_merge_request_can_be_raised_again_if_it_comes_back() {
        let db = pool();
        let link = "https://git.kiyotaka.dev/x/-/merge_requests/24";
        let id = agent_requests::open_action(&db, None, "canary", "Ready", "line", link)
            .unwrap()
            .unwrap();

        agent_requests::close(&db, id).unwrap();

        // Dedup is against unfinished actions only: once the user has dealt with
        // one, a fresh mention is a fresh thing to look at.
        assert!(
            agent_requests::open_action(&db, None, "canary", "Ready", "line", link)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn an_action_does_not_hide_that_its_agent_is_broken() {
        let db = pool();
        let id = add_agent(&db, "canary", agent_watch::ERROR, true);
        agent_requests::open_action(
            &db,
            Some(id),
            "canary",
            "Ready",
            "line",
            "https://example.com/mr/1",
        )
        .unwrap();

        // An action is work the agent handed over and moved on from; it says
        // nothing about whether the agent itself is healthy.
        assert_eq!(agent_items(&db), vec!["canary"]);
    }

    #[test]
    fn an_action_is_not_something_the_agent_collects() {
        let db = pool();
        agent_requests::open_action(
            &db,
            None,
            "canary",
            "Ready",
            "line",
            "https://example.com/1",
        )
        .unwrap();
        // The agent produced it; handing it back would be a loop.
        assert!(agent_requests::pending_for_agent(&db, "canary").is_empty());
    }

    #[test]
    fn the_watcher_and_the_inbox_agree_on_what_needs_you() {
        // One predicate, so the badge cannot be told to refresh for a state the
        // page then declines to show, or vice versa.
        assert!(agent_watch::needs_user(agent_watch::ERROR));
        assert!(agent_watch::needs_user(agent_watch::NEEDS_HELP));
        for quiet in [
            agent_watch::WORKING,
            agent_watch::IDLE,
            agent_watch::DONE,
            agent_watch::OFFLINE,
            agent_watch::PAUSED,
        ] {
            assert!(
                !agent_watch::needs_user(quiet),
                "{quiet} should not page you"
            );
        }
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
        agent_requests::open(
            &db,
            None,
            "canary",
            "Needs your input",
            "Retry or roll back?",
        )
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
