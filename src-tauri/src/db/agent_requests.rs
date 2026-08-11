//! Things an agent needs the user for, and the conversations that settle them.
//!
//! Distinct from `db::blockers`, which models the same idea for a task the board
//! itself is running: that table requires a `task_id` and offers a fixed set of
//! answer shapes. The callers here have no task — a launchd job, a headless
//! `claude -p` run, a watched deployment — and what they need is a conversation,
//! because an answer often prompts a follow-up. The two feed one inbox at the
//! command layer rather than being forced into one table.
//!
//! A request is multi-turn on purpose. `status` tracks whose move it is:
//! `open` means the user has not replied since the agent last spoke, `answered`
//! means they have and the agent may not have read it yet, `closed` means the
//! agent is finished with the exchange.

use super::DbPool;
use crate::error::AppError;
use rusqlite::{params, Row};
use serde::{Deserialize, Serialize};

pub const STATUS_OPEN: &str = "open";
pub const STATUS_ANSWERED: &str = "answered";
pub const STATUS_CLOSED: &str = "closed";

pub const ROLE_AGENT: &str = "agent";
pub const ROLE_USER: &str = "user";

/// Expects a reply.
pub const KIND_QUESTION: &str = "question";
/// Expects the user to go and do something; there is nothing to answer.
pub const KIND_ACTION: &str = "action";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentRequest {
    pub id: i64,
    pub agent_id: Option<i64>,
    pub agent_name: String,
    pub title: String,
    /// `question` or `action`.
    pub kind: String,
    /// Where the thing to act on lives. Empty for a question.
    pub link: String,
    pub status: String,
    pub last_activity_at: Option<String>,
    pub created_at: Option<String>,
    /// Filled by [`get`] and [`list`]; the newest message, for inbox previews.
    #[serde(default)]
    pub messages: Vec<RequestMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestMessage {
    pub id: i64,
    pub request_id: i64,
    pub role: String,
    pub body: String,
    pub created_at: Option<String>,
}

fn row_to(row: &Row) -> rusqlite::Result<AgentRequest> {
    Ok(AgentRequest {
        id: row.get("id")?,
        agent_id: row.get("agent_id")?,
        agent_name: row.get("agent_name")?,
        title: row.get("title")?,
        kind: row
            .get::<_, Option<String>>("kind")?
            .unwrap_or_else(|| KIND_QUESTION.into()),
        link: row.get::<_, Option<String>>("link")?.unwrap_or_default(),
        status: row.get("status")?,
        last_activity_at: row.get("last_activity_at")?,
        created_at: row.get("created_at")?,
        messages: vec![],
    })
}

fn msg_row_to(row: &Row) -> rusqlite::Result<RequestMessage> {
    Ok(RequestMessage {
        id: row.get("id")?,
        request_id: row.get("request_id")?,
        role: row.get("role")?,
        body: row.get("body")?,
        created_at: row.get("created_at")?,
    })
}

/// Opens a request with the agent's first message.
///
/// The row and its first message are written together: a request with no message
/// would render in the inbox as a question with no question.
pub fn open(
    db: &DbPool,
    agent_id: Option<i64>,
    agent_name: &str,
    title: &str,
    body: &str,
) -> Result<i64, AppError> {
    open_with_role(db, agent_id, agent_name, title, body, ROLE_AGENT)
}

/// Opens a request whose first turn is the user's.
///
/// The other direction: the user asks the agent something rather than answering
/// it. Same table and same conversation, because a thread started from either end
/// settles the same way — and the status rule already covers it, since a user turn
/// means the request is not waiting on the user.
pub fn open_from_user(
    db: &DbPool,
    agent_id: Option<i64>,
    agent_name: &str,
    title: &str,
    body: &str,
) -> Result<i64, AppError> {
    open_with_role(db, agent_id, agent_name, title, body, ROLE_USER)
}

fn open_with_role(
    db: &DbPool,
    agent_id: Option<i64>,
    agent_name: &str,
    title: &str,
    body: &str,
    role: &str,
) -> Result<i64, AppError> {
    if body.trim().is_empty() {
        return Err(AppError::Validation("Question cannot be empty".into()));
    }
    // Whose move it is follows from who spoke, exactly as in `add_message`: an
    // agent's opening question waits on the user, a user's waits on the agent.
    let status = if role == ROLE_AGENT {
        STATUS_OPEN
    } else {
        STATUS_ANSWERED
    };
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO agent_requests (agent_id, agent_name, title, status)
         VALUES (?1, ?2, ?3, ?4)",
        params![agent_id, agent_name.trim(), title.trim(), status],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO agent_request_messages (request_id, role, body) VALUES (?1, ?2, ?3)",
        params![id, role, body.trim()],
    )?;
    tx.commit()?;
    Ok(id)
}

/// Records something the agent produced for the user to go and deal with.
///
/// An action rather than a question: there is nothing to reply to a merge request,
/// so the inbox offers a link and a way to mark it handled instead of a chat.
///
/// Returns `None` when this link is already sitting in the inbox. The agent that
/// made the merge request will mention it again on later cycles, and one row per
/// mention would bury the ones the user has not dealt with.
pub fn open_action(
    db: &DbPool,
    agent_id: Option<i64>,
    agent_name: &str,
    title: &str,
    body: &str,
    link: &str,
) -> Result<Option<i64>, AppError> {
    let link = link.trim();
    if !link.is_empty() && live_action_for_link(db, link).is_some() {
        return Ok(None);
    }
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO agent_requests (agent_id, agent_name, title, kind, link, status)
         VALUES (?1, ?2, ?3, 'action', ?4, 'open')",
        params![agent_id, agent_name.trim(), title.trim(), link],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO agent_request_messages (request_id, role, body) VALUES (?1, 'agent', ?2)",
        params![id, body.trim()],
    )?;
    tx.commit()?;
    Ok(Some(id))
}

/// An unfinished action already pointing at this link, if there is one.
pub fn live_action_for_link(db: &DbPool, link: &str) -> Option<AgentRequest> {
    let conn = db.lock();
    conn.query_row(
        "SELECT * FROM agent_requests
          WHERE kind='action' AND link=?1 AND status != 'closed'
          ORDER BY id DESC LIMIT 1",
        params![link.trim()],
        row_to,
    )
    .ok()
}

/// Threads where the user spoke last, for an agent coming to collect its messages.
///
/// Matched on name rather than id so a caller only has to know what it is called.
/// An agent that has not been registered in the board still works: it is the same
/// free-text name it puts on its own questions.
pub fn pending_for_agent(db: &DbPool, agent_name: &str) -> Vec<AgentRequest> {
    let mut requests: Vec<AgentRequest> = {
        let conn = db.lock();
        let mut stmt = match conn.prepare(
            "SELECT r.* FROM agent_requests r
              WHERE r.agent_name = ?1
                AND r.status != 'closed'
                AND (SELECT role FROM agent_request_messages
                      WHERE request_id = r.id ORDER BY id DESC LIMIT 1) = 'user'
              ORDER BY r.id",
        ) {
            Ok(s) => s,
            Err(e) => {
                log::error!("agent_requests::pending_for_agent: {}", e);
                return vec![];
            }
        };
        let result = match stmt.query_map(params![agent_name.trim()], row_to) {
            Ok(rows) => rows.flatten().collect(),
            Err(e) => {
                log::error!("agent_requests::pending_for_agent: {}", e);
                return vec![];
            }
        };
        result
    };
    for req in requests.iter_mut() {
        req.messages = messages(db, req.id);
    }
    requests
}

/// Appends a turn and moves the request to whoever's move it now is.
///
/// The status follows from the speaker, so a caller cannot append a user reply
/// and leave the request looking unanswered: an agent turn re-opens the request
/// (it asked something new), a user turn answers it.
pub fn add_message(db: &DbPool, request_id: i64, role: &str, body: &str) -> Result<i64, AppError> {
    if body.trim().is_empty() {
        return Err(AppError::Validation("Message cannot be empty".into()));
    }
    if role != ROLE_AGENT && role != ROLE_USER {
        return Err(AppError::Validation(format!("Unknown role: {role}")));
    }
    let next_status = if role == ROLE_AGENT {
        STATUS_OPEN
    } else {
        STATUS_ANSWERED
    };

    let mut conn = db.lock();
    let tx = conn.transaction()?;
    let exists: i64 = tx.query_row(
        "SELECT COUNT(*) FROM agent_requests WHERE id=?1",
        params![request_id],
        |r| r.get(0),
    )?;
    if exists == 0 {
        return Err(AppError::NotFound(format!(
            "Request {request_id} not found"
        )));
    }
    tx.execute(
        "INSERT INTO agent_request_messages (request_id, role, body) VALUES (?1, ?2, ?3)",
        params![request_id, role, body.trim()],
    )?;
    let msg_id = tx.last_insert_rowid();
    // A closed request stays closed: a late user note on a finished exchange is
    // worth keeping, but must not put it back in the inbox as something to do.
    tx.execute(
        "UPDATE agent_requests
            SET status = CASE WHEN status='closed' THEN 'closed' ELSE ?2 END,
                last_activity_at = datetime('now','localtime')
          WHERE id=?1",
        params![request_id, next_status],
    )?;
    tx.commit()?;
    Ok(msg_id)
}

pub fn get(db: &DbPool, id: i64) -> Option<AgentRequest> {
    let mut req = {
        let conn = db.lock();
        conn.query_row(
            "SELECT * FROM agent_requests WHERE id=?1",
            params![id],
            row_to,
        )
        .ok()?
    };
    req.messages = messages(db, id);
    Some(req)
}

pub fn messages(db: &DbPool, request_id: i64) -> Vec<RequestMessage> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT * FROM agent_request_messages WHERE request_id=?1 ORDER BY id",
    ) {
        Ok(s) => s,
        Err(e) => {
            log::error!("agent_requests::messages: {}", e);
            return vec![];
        }
    };
    let result = match stmt.query_map(params![request_id], msg_row_to) {
        Ok(rows) => rows.flatten().collect(),
        Err(e) => {
            log::error!("agent_requests::messages: {}", e);
            vec![]
        }
    };
    result
}

/// Requests for the inbox, most recently active first.
///
/// `include_closed` exists so the inbox can offer history without a second query
/// shape. Each row carries only its newest message: the inbox renders a preview,
/// and loading every turn of every conversation to show one line each is the kind
/// of query that gets slow quietly.
pub fn list(db: &DbPool, include_closed: bool) -> Vec<AgentRequest> {
    let mut requests: Vec<AgentRequest> = {
        let conn = db.lock();
        let sql = if include_closed {
            "SELECT * FROM agent_requests ORDER BY last_activity_at DESC, id DESC LIMIT 200"
        } else {
            "SELECT * FROM agent_requests WHERE status != 'closed'
             ORDER BY last_activity_at DESC, id DESC LIMIT 200"
        };
        let mut stmt = match conn.prepare(sql) {
            Ok(s) => s,
            Err(e) => {
                log::error!("agent_requests::list: {}", e);
                return vec![];
            }
        };
        let result = match stmt.query_map([], row_to) {
            Ok(rows) => rows.flatten().collect(),
            Err(e) => {
                log::error!("agent_requests::list: {}", e);
                return vec![];
            }
        };
        result
    };

    for req in requests.iter_mut() {
        let conn = db.lock();
        if let Ok(msg) = conn.query_row(
            "SELECT * FROM agent_request_messages WHERE request_id=?1 ORDER BY id DESC LIMIT 1",
            params![req.id],
            msg_row_to,
        ) {
            req.messages = vec![msg];
        }
    }
    requests
}

/// The live request for one watched agent, if it has one.
///
/// Used to keep a noisy source from filling the inbox: an agent whose log prints
/// "needs input" on every retry should raise the question once and then add to
/// it, not open a new row each time.
pub fn live_for_agent(db: &DbPool, agent_id: i64) -> Option<AgentRequest> {
    let conn = db.lock();
    conn.query_row(
        "SELECT * FROM agent_requests
          WHERE agent_id=?1 AND status != 'closed'
          ORDER BY id DESC LIMIT 1",
        params![agent_id],
        row_to,
    )
    .ok()
}

/// How many requests are waiting on the user. Drives the Home badge.
pub fn open_count(db: &DbPool) -> i64 {
    let conn = db.lock();
    conn.query_row(
        "SELECT COUNT(*) FROM agent_requests WHERE status='open'",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

pub fn close(db: &DbPool, id: i64) -> Result<(), AppError> {
    let conn = db.lock();
    conn.execute(
        "UPDATE agent_requests
            SET status='closed', last_activity_at=datetime('now','localtime')
          WHERE id=?1",
        params![id],
    )?;
    Ok(())
}

pub fn delete(db: &DbPool, id: i64) -> Result<(), AppError> {
    let conn = db.lock();
    conn.execute("DELETE FROM agent_requests WHERE id=?1", params![id])?;
    Ok(())
}

/// The user turns on a request newer than `after_id`.
///
/// This is the read behind the agent's long poll: it asked a question, it is
/// parked, and it wants only what the user has said since. Returning the turns
/// rather than a flag means the agent gets the reply in the same round trip that
/// tells it one exists.
pub fn user_replies_after(db: &DbPool, request_id: i64, after_id: i64) -> Vec<RequestMessage> {
    let conn = db.lock();
    let mut stmt = match conn.prepare(
        "SELECT * FROM agent_request_messages
          WHERE request_id=?1 AND role='user' AND id > ?2
          ORDER BY id",
    ) {
        Ok(s) => s,
        Err(e) => {
            log::error!("agent_requests::user_replies_after: {}", e);
            return vec![];
        }
    };
    let result = match stmt.query_map(params![request_id, after_id], msg_row_to) {
        Ok(rows) => rows.flatten().collect(),
        Err(e) => {
            log::error!("agent_requests::user_replies_after: {}", e);
            vec![]
        }
    };
    result
}

/// Whether the exchange is over, so a parked agent stops waiting for an answer
/// that is not coming.
pub fn is_closed(db: &DbPool, request_id: i64) -> bool {
    let conn = db.lock();
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM agent_requests WHERE id=?1",
            params![request_id],
            |r| r.get(0),
        )
        .ok();
    // A deleted request counts as closed: there is nobody left to answer.
    status.map(|s| s == STATUS_CLOSED).unwrap_or(true)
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

    #[test]
    fn opening_a_request_stores_the_question_as_the_first_turn() {
        let db = pool();
        let id = open(&db, None, "canary", "Which fix?", "Two options, both work.").unwrap();
        let req = get(&db, id).unwrap();
        assert_eq!(req.status, STATUS_OPEN);
        assert_eq!(req.agent_name, "canary");
        assert_eq!(req.messages.len(), 1);
        assert_eq!(req.messages[0].role, ROLE_AGENT);
        assert_eq!(req.messages[0].body, "Two options, both work.");
    }

    #[test]
    fn a_user_reply_answers_and_an_agent_follow_up_reopens() {
        let db = pool();
        let id = open(&db, None, "a", "t", "first question").unwrap();

        add_message(&db, id, ROLE_USER, "do the second one").unwrap();
        assert_eq!(get(&db, id).unwrap().status, STATUS_ANSWERED);
        assert_eq!(open_count(&db), 0);

        add_message(&db, id, ROLE_AGENT, "it conflicts, now what?").unwrap();
        assert_eq!(get(&db, id).unwrap().status, STATUS_OPEN);
        assert_eq!(open_count(&db), 1);
    }

    #[test]
    fn closed_requests_stay_closed_when_someone_adds_a_note() {
        let db = pool();
        let id = open(&db, None, "a", "t", "q").unwrap();
        close(&db, id).unwrap();

        add_message(&db, id, ROLE_AGENT, "late thought").unwrap();

        assert_eq!(get(&db, id).unwrap().status, STATUS_CLOSED);
        assert_eq!(open_count(&db), 0);
    }

    #[test]
    fn long_poll_read_returns_only_newer_user_turns() {
        let db = pool();
        let id = open(&db, None, "a", "t", "q").unwrap();
        let first = add_message(&db, id, ROLE_USER, "one").unwrap();
        add_message(&db, id, ROLE_USER, "two").unwrap();

        let fresh = user_replies_after(&db, id, first);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].body, "two");
        // Agent turns are never returned: the agent wrote them.
        add_message(&db, id, ROLE_AGENT, "mine").unwrap();
        assert_eq!(user_replies_after(&db, id, first).len(), 1);
    }

    #[test]
    fn list_previews_the_newest_turn_and_hides_closed_by_default() {
        let db = pool();
        let a = open(&db, None, "a", "first", "q1").unwrap();
        let b = open(&db, None, "b", "second", "q2").unwrap();
        add_message(&db, a, ROLE_USER, "newest thing said").unwrap();
        close(&db, b).unwrap();

        let open_only = list(&db, false);
        assert_eq!(open_only.len(), 1);
        assert_eq!(open_only[0].id, a);
        assert_eq!(open_only[0].messages[0].body, "newest thing said");

        assert_eq!(list(&db, true).len(), 2);
    }

    #[test]
    fn empty_bodies_and_unknown_roles_are_refused() {
        let db = pool();
        assert!(open(&db, None, "a", "t", "   ").is_err());
        let id = open(&db, None, "a", "t", "q").unwrap();
        assert!(add_message(&db, id, ROLE_USER, "").is_err());
        assert!(add_message(&db, id, "robot", "hi").is_err());
        assert!(add_message(&db, 9999, ROLE_USER, "hi").is_err());
    }

    #[test]
    fn is_closed_reports_true_for_a_request_that_is_gone() {
        let db = pool();
        let id = open(&db, None, "a", "t", "q").unwrap();
        assert!(!is_closed(&db, id));
        delete(&db, id).unwrap();
        assert!(is_closed(&db, id));
    }

    #[test]
    fn deleting_a_watched_agent_keeps_its_question() {
        let db = pool();
        let agent_id = {
            let conn = db.lock();
            conn.execute(
                "INSERT INTO ext_agents (name, source_kind, source) VALUES ('a','file','/tmp/a')",
                [],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let req = open(&db, Some(agent_id), "a", "t", "q").unwrap();

        db.lock()
            .execute("DELETE FROM ext_agents WHERE id=?1", params![agent_id])
            .unwrap();

        let still_there = get(&db, req).expect("request outlives the agent");
        assert_eq!(still_there.agent_id, None);
        assert_eq!(still_there.agent_name, "a");
    }
}
