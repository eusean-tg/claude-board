pub mod activity;
pub mod agent_requests;
pub mod artifact_refs;
pub mod artifacts;
pub mod attachments;
pub mod auth;
pub mod blockers;
pub mod custom_models;
pub mod dependencies;
pub mod discussion;
pub mod ext_agents;
pub mod flow_agents;
pub mod flows;
pub mod git_resources;
pub mod model_catalog;
pub mod orchestrator;
pub mod projects;
pub mod roadmap;
pub mod roles;
pub mod scans;
pub mod schema;
pub mod settings;
pub mod snippets;
pub mod stats;
pub mod task_groups;
pub mod tasks;
pub mod templates;
pub mod webhooks;
pub mod workflows;
pub mod workspaces;

use once_cell::sync::OnceCell;
use parking_lot::Mutex;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::Arc;

pub type DbPool = Arc<Mutex<Connection>>;

static DB_POOL: OnceCell<DbPool> = OnceCell::new();
static DATA_DIR: OnceCell<PathBuf> = OnceCell::new();

pub fn init_db(data_dir: &str) -> Result<DbPool, String> {
    let data_path = PathBuf::from(data_dir);
    std::fs::create_dir_all(&data_path)
        .map_err(|e| format!("Failed to create data dir {:?}: {}", data_path, e))?;
    DATA_DIR.set(data_path.clone()).ok();

    let db_path = data_path.join("data.db");

    // Legacy migration
    let legacy_path = data_path.join("tasks.db");
    if !db_path.exists() && legacy_path.exists() {
        std::fs::copy(&legacy_path, &db_path).ok();
    }

    let conn = Connection::open(&db_path)
        .map_err(|e| format!("Failed to open database at {:?}: {}", db_path, e))?;
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;",
    )
    .map_err(|e| format!("Failed to set PRAGMA: {}", e))?;

    schema::create_tables(&conn);
    schema::run_migrations(&conn);

    let pool = Arc::new(Mutex::new(conn));
    DB_POOL.set(pool.clone()).ok();
    Ok(pool)
}

pub fn get_db() -> DbPool {
    DB_POOL.get().expect("Database not initialized").clone()
}

/// Return the application database when the runtime has initialized it. Test-only
/// helpers and early shutdown cleanup may legitimately run without the global pool.
pub fn get_db_if_initialized() -> Option<DbPool> {
    DB_POOL.get().cloned()
}

pub fn get_data_dir() -> PathBuf {
    DATA_DIR.get().expect("Data directory not set").clone()
}

/// Execute a closure within a SQLite transaction.
/// Automatically commits on success, rolls back on error.
pub fn with_transaction<F, T>(db: &DbPool, f: F) -> Result<T, String>
where
    F: FnOnce(&Connection) -> Result<T, String>,
{
    let conn = db.lock();
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("begin: {}", e))?;
    match f(&conn) {
        Ok(result) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| format!("commit: {}", e))?;
            Ok(result)
        }
        Err(e) => {
            conn.execute_batch("ROLLBACK").ok();
            Err(e)
        }
    }
}
