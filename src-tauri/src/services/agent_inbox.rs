//! Parking an agent's question until the user replies to it.
//!
//! The same job `services::blockers` does for a task the board is running, for
//! callers that have no task: a launchd job, a headless `claude -p` run, anything
//! that can make an HTTP request to loopback. It POSTs a question and the request
//! does not return until the user answers or the deadline passes, which is what
//! makes the exchange a conversation rather than a fire-and-forget alert.
//!
//! Kept separate from `services::blockers` deliberately. That module's waiters are
//! keyed by blocker id and its settled-check reads `task_blockers`; sharing the
//! registry would mean one id space for two tables and a check that has to ask
//! which kind it is holding. The synchronisation is fifteen lines — the coupling
//! would cost more than the duplication.

use crate::db::agent_requests::{self, RequestMessage};
use crate::db::DbPool;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Longest a parked request goes without re-reading the database.
///
/// A safety net, not the mechanism: a reply normally arrives through
/// [`notify_replied`] in milliseconds. This bounds the damage if a notification is
/// ever missed, which would otherwise hang the caller until its deadline with the
/// answer already stored.
const WAKE_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// Default and maximum time an agent may park.
///
/// The default is generous because the user is not expected to be watching; the
/// maximum stops one caller from holding a connection open indefinitely. An agent
/// that times out has lost nothing: the question stays in the inbox, and it can
/// poll again later or simply exit and read the answer on its next run.
pub const DEFAULT_WAIT_SECONDS: u64 = 900;
pub const MAX_WAIT_SECONDS: u64 = 3600;

static WAITERS: Lazy<Mutex<HashMap<i64, Arc<Notify>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// Wakes anything parked on this request.
///
/// Safe for a request nobody is waiting on: it only notifies an existing
/// registration, so the map cannot grow through this path.
pub fn notify_replied(request_id: i64) {
    let waiter = WAITERS.lock().get(&request_id).cloned();
    if let Some(n) = waiter {
        // notify_waiters wakes those already parked; notify_one leaves a permit for
        // one that has not parked yet, so a reply landing between the POST and the
        // park is not lost. A spurious wake costs one read, because every wake
        // re-checks.
        n.notify_waiters();
        n.notify_one();
    }
}

/// Parks until the user replies past `after_id`, or until `deadline` elapses.
///
/// Returns the new user turns, or `None` on timeout or on a request that has been
/// closed or deleted — in both of those cases no answer is coming and waiting
/// longer achieves nothing.
pub async fn wait_for_reply(
    db: &DbPool,
    request_id: i64,
    after_id: i64,
    deadline: Duration,
) -> Option<Vec<RequestMessage>> {
    let notify = register(request_id);
    let started = Instant::now();

    let outcome = loop {
        let Some(remaining) = deadline.checked_sub(started.elapsed()) else {
            break None;
        };
        if remaining.is_zero() {
            break None;
        }
        let wake = notify.notified();

        // Read before awaiting, every time round. This covers the reply that lands
        // before the wait starts — the user may already have had the inbox open —
        // and the one that lands between a read and the next await. Parking first
        // would sit out the whole deadline with the answer already stored.
        let replies = agent_requests::user_replies_after(db, request_id, after_id);
        if !replies.is_empty() {
            break Some(replies);
        }
        if agent_requests::is_closed(db, request_id) {
            break None;
        }

        let _ = tokio::time::timeout(remaining.min(WAKE_CHECK_INTERVAL), wake).await;
    };

    unregister(request_id);
    outcome
}

/// Whether an agent is currently parked on this request.
///
/// Scoped to one id rather than reporting the map size, which is process-global
/// and would count every other caller's waiters. The UI uses it to show that
/// answering will unblock something right now, as opposed to being read later.
pub fn is_waiting_on(request_id: i64) -> bool {
    WAITERS.lock().contains_key(&request_id)
}

/// Clamps a caller-supplied wait to something the server is willing to hold.
pub fn wait_duration(requested: Option<u64>) -> Duration {
    let secs = requested
        .unwrap_or(DEFAULT_WAIT_SECONDS)
        .min(MAX_WAIT_SECONDS);
    Duration::from_secs(secs)
}

fn register(request_id: i64) -> Arc<Notify> {
    WAITERS
        .lock()
        .entry(request_id)
        .or_insert_with(|| Arc::new(Notify::new()))
        .clone()
}

fn unregister(request_id: i64) {
    WAITERS.lock().remove(&request_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema;
    use parking_lot::Mutex as PlMutex;

    /// A pool whose first request gets id `base + 1`.
    ///
    /// [`WAITERS`] is process-global — correct for the app, which has one database
    /// — but every in-memory test pool starts its ids at 1. Tests run in parallel
    /// in one process, so without distinct id spaces they register, notify and
    /// unregister each other's waiters, and the failures land on whichever test
    /// happened to be parked. Each test below claims its own base.
    fn pool_from(base: i64) -> DbPool {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        schema::create_tables(&conn);
        schema::run_migrations(&conn);
        conn.execute(
            "INSERT INTO agent_requests (id, agent_name, title, status)
             VALUES (?1, 'id-space seed', '', 'closed')",
            [base],
        )
        .unwrap();
        Arc::new(PlMutex::new(conn))
    }

    #[test]
    fn requested_waits_are_clamped_to_the_maximum() {
        assert_eq!(wait_duration(None).as_secs(), DEFAULT_WAIT_SECONDS);
        assert_eq!(wait_duration(Some(30)).as_secs(), 30);
        assert_eq!(wait_duration(Some(999_999)).as_secs(), MAX_WAIT_SECONDS);
    }

    #[tokio::test]
    async fn a_reply_already_stored_returns_without_parking() {
        let db = pool_from(1000);
        let id = agent_requests::open(&db, None, "a", "t", "q").unwrap();
        agent_requests::add_message(&db, id, agent_requests::ROLE_USER, "answered already")
            .unwrap();

        // The deadline is irrelevant if the read-first rule holds; a wait that
        // parked before reading would hang here for the full second.
        let got = wait_for_reply(&db, id, 0, Duration::from_secs(1))
            .await
            .expect("should see the stored reply");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].body, "answered already");
    }

    #[tokio::test]
    async fn a_reply_arriving_while_parked_wakes_the_waiter() {
        let db = pool_from(2000);
        let id = agent_requests::open(&db, None, "a", "t", "q").unwrap();

        let writer_db = db.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            agent_requests::add_message(&writer_db, id, agent_requests::ROLE_USER, "late reply")
                .unwrap();
            notify_replied(id);
        });

        let got = wait_for_reply(&db, id, 0, Duration::from_secs(5))
            .await
            .expect("should be woken by the reply");
        assert_eq!(got[0].body, "late reply");
        // The registration must not outlive the wait, or the map leaks an entry
        // per question ever asked.
        assert!(!is_waiting_on(id));
    }

    #[tokio::test]
    async fn closing_a_request_releases_the_waiter_with_no_answer() {
        let db = pool_from(3000);
        let id = agent_requests::open(&db, None, "a", "t", "q").unwrap();

        let writer_db = db.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            agent_requests::close(&writer_db, id).unwrap();
            notify_replied(id);
        });

        assert!(wait_for_reply(&db, id, 0, Duration::from_secs(5))
            .await
            .is_none());
    }

    #[tokio::test]
    async fn the_deadline_is_honoured_when_nobody_answers() {
        let db = pool_from(4000);
        let id = agent_requests::open(&db, None, "a", "t", "q").unwrap();
        let started = Instant::now();

        assert!(wait_for_reply(&db, id, 0, Duration::from_millis(150))
            .await
            .is_none());

        assert!(
            started.elapsed() < Duration::from_secs(2),
            "waited too long"
        );
        assert!(!is_waiting_on(id));
    }

    #[tokio::test]
    async fn only_replies_newer_than_the_cursor_end_the_wait() {
        let db = pool_from(5000);
        let id = agent_requests::open(&db, None, "a", "t", "q").unwrap();
        let seen = agent_requests::add_message(&db, id, agent_requests::ROLE_USER, "old").unwrap();

        // Everything stored is already accounted for, so this must time out rather
        // than hand the agent a reply it has processed.
        assert!(wait_for_reply(&db, id, seen, Duration::from_millis(150))
            .await
            .is_none());
    }

    #[tokio::test]
    async fn notifying_an_unwatched_request_is_harmless() {
        notify_replied(4242);
        assert!(!is_waiting_on(4242));
    }
}
