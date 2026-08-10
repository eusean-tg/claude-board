use crate::db::DbPool;
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct QuickPreset {
    pub id: String,
    pub name: String,
    pub model: String,
    pub effort: String,
    pub granularity: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppSettings {
    pub launch_at_startup: bool,
    pub minimize_to_tray: bool,
    pub confirm_before_delete: bool,
    pub default_model: String,
    pub default_effort: String,
    pub language: String,
    pub notify_task_completed: bool,
    pub notify_task_failed: bool,
    pub notify_task_started: bool,
    pub notify_revision_requested: bool,
    pub notify_queue_started: bool,
    /// A blocked task is waiting on a person, so this defaults on: a question
    /// nobody sees stalls the task until its wait expires.
    pub notify_blocker_raised: bool,
    pub sound_enabled: bool,
    pub auto_open_terminal: bool,
    pub model_favorites: Vec<String>,
    pub model_order: Vec<String>,
    pub quick_presets: Vec<QuickPreset>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            launch_at_startup: false,
            minimize_to_tray: false,
            confirm_before_delete: true,
            default_model: "sonnet".to_string(),
            default_effort: "medium".to_string(),
            language: "en".to_string(),
            notify_task_completed: true,
            notify_task_failed: true,
            notify_task_started: false,
            notify_revision_requested: true,
            notify_queue_started: false,
            notify_blocker_raised: true,
            sound_enabled: true,
            auto_open_terminal: false,
            model_favorites: Vec::new(),
            model_order: Vec::new(),
            quick_presets: vec![
                QuickPreset {
                    id: "quick".to_string(),
                    name: "Quick".to_string(),
                    model: "gpt-5.6-luna".to_string(),
                    effort: "low".to_string(),
                    granularity: "high-level".to_string(),
                },
                QuickPreset {
                    id: "balanced".to_string(),
                    name: "Balanced".to_string(),
                    model: "gpt-5.6-terra".to_string(),
                    effort: "medium".to_string(),
                    granularity: "balanced".to_string(),
                },
                QuickPreset {
                    id: "deep".to_string(),
                    name: "Deep".to_string(),
                    model: "gpt-5.6-sol".to_string(),
                    effort: "high".to_string(),
                    granularity: "detailed".to_string(),
                },
            ],
        }
    }
}

pub fn get(db: &DbPool) -> AppSettings {
    let conn = db.lock();
    let mut stmt = match conn.prepare("SELECT key, value FROM app_settings") {
        Ok(s) => s,
        Err(_) => return AppSettings::default(),
    };
    let rows: Vec<(String, String)> = match stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
    {
        Ok(r) => r.flatten().collect(),
        Err(e) => {
            log::error!("get: {}", e);
            return AppSettings::default();
        }
    };

    let mut settings = AppSettings::default();
    for (key, value) in rows {
        match key.as_str() {
            "launch_at_startup" => settings.launch_at_startup = value == "true",
            "minimize_to_tray" => settings.minimize_to_tray = value == "true",
            "confirm_before_delete" => settings.confirm_before_delete = value == "true",
            "default_model" => settings.default_model = value,
            "default_effort" => settings.default_effort = value,
            "language" => settings.language = value,
            "notify_task_completed" => settings.notify_task_completed = value == "true",
            "notify_task_failed" => settings.notify_task_failed = value == "true",
            "notify_task_started" => settings.notify_task_started = value == "true",
            "notify_revision_requested" => settings.notify_revision_requested = value == "true",
            "notify_queue_started" => settings.notify_queue_started = value == "true",
            "notify_blocker_raised" => settings.notify_blocker_raised = value == "true",
            "sound_enabled" => settings.sound_enabled = value == "true",
            "auto_open_terminal" => settings.auto_open_terminal = value == "true",
            "model_favorites" => {
                settings.model_favorites = serde_json::from_str(&value).unwrap_or_default()
            }
            "model_order" => {
                settings.model_order = serde_json::from_str(&value).unwrap_or_default()
            }
            "quick_presets" => {
                settings.quick_presets = serde_json::from_str(&value)
                    .unwrap_or_else(|_| AppSettings::default().quick_presets)
            }
            _ => {}
        }
    }
    settings
}

pub fn set(db: &DbPool, key: &str, value: &str) {
    let conn = db.lock();
    conn.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = datetime('now','localtime')",
        params![key, value],
    )
    .ok();
}

pub fn update(db: &DbPool, settings: &AppSettings) {
    let pairs: Vec<(&str, String)> = vec![
        ("launch_at_startup", settings.launch_at_startup.to_string()),
        ("minimize_to_tray", settings.minimize_to_tray.to_string()),
        (
            "confirm_before_delete",
            settings.confirm_before_delete.to_string(),
        ),
        ("default_model", settings.default_model.clone()),
        ("default_effort", settings.default_effort.clone()),
        ("language", settings.language.clone()),
        (
            "notify_task_completed",
            settings.notify_task_completed.to_string(),
        ),
        (
            "notify_task_failed",
            settings.notify_task_failed.to_string(),
        ),
        (
            "notify_task_started",
            settings.notify_task_started.to_string(),
        ),
        (
            "notify_revision_requested",
            settings.notify_revision_requested.to_string(),
        ),
        (
            "notify_queue_started",
            settings.notify_queue_started.to_string(),
        ),
        (
            "notify_blocker_raised",
            settings.notify_blocker_raised.to_string(),
        ),
        ("sound_enabled", settings.sound_enabled.to_string()),
        (
            "auto_open_terminal",
            settings.auto_open_terminal.to_string(),
        ),
        (
            "model_favorites",
            serde_json::to_string(&settings.model_favorites).unwrap_or_else(|_| "[]".to_string()),
        ),
        (
            "model_order",
            serde_json::to_string(&settings.model_order).unwrap_or_else(|_| "[]".to_string()),
        ),
        (
            "quick_presets",
            serde_json::to_string(&settings.quick_presets).unwrap_or_else(|_| "[]".to_string()),
        ),
    ];
    for (key, value) in pairs {
        set(db, key, &value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use rusqlite::Connection;
    use std::sync::Arc;

    fn test_db() -> DbPool {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT DEFAULT (datetime('now','localtime'))
            );",
        )
        .unwrap();
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn defaults_include_ready_to_use_quick_presets() {
        let settings = AppSettings::default();
        assert_eq!(settings.quick_presets.len(), 3);
        assert_eq!(settings.quick_presets[0].name, "Quick");
        assert_eq!(settings.quick_presets[2].model, "gpt-5.6-sol");
    }

    #[test]
    fn model_preferences_round_trip_through_settings_storage() {
        let db = test_db();
        let mut settings = AppSettings::default();
        settings.model_favorites = vec!["claude-opus-5".to_string()];
        settings.model_order = vec!["gpt-5.6-sol".to_string(), "claude-opus-5".to_string()];
        settings.quick_presets = vec![QuickPreset {
            id: "review".to_string(),
            name: "Review".to_string(),
            model: "claude-opus-5".to_string(),
            effort: "high".to_string(),
            granularity: "detailed".to_string(),
        }];

        update(&db, &settings);
        let loaded = get(&db);

        assert_eq!(loaded.model_favorites, settings.model_favorites);
        assert_eq!(loaded.model_order, settings.model_order);
        assert_eq!(loaded.quick_presets.len(), 1);
        assert_eq!(loaded.quick_presets[0].name, "Review");
    }
}
