#![allow(dead_code)]

mod child_env;
mod claude;
mod commands;
mod config;
mod db;
mod error;
mod migration;
mod paths;
mod services;
mod setup;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};

/// The running app, for code that has no handle threaded through it.
///
/// The HTTP API is the case that needs this: axum handlers are called by the
/// server task, not by a Tauri command, so they have no `AppHandle` and cannot
/// emit an event or raise a notification. Without it a change made by an agent —
/// a status move, a raised blocker — never reaches the board, which is purely
/// event-driven and does not poll.
static APP_HANDLE: once_cell::sync::OnceCell<tauri::AppHandle> = once_cell::sync::OnceCell::new();

pub(crate) fn set_app_handle(app: tauri::AppHandle) {
    APP_HANDLE.set(app).ok();
}

/// `None` before setup finishes, and in tests, which have no Tauri app at all.
pub(crate) fn app_handle() -> Option<tauri::AppHandle> {
    APP_HANDLE.get().cloned()
}
#[cfg(target_os = "macos")]
use tauri::menu::{MenuItemBuilder, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};

#[cfg(target_os = "macos")]
fn build_macos_menu(app: &tauri::App) -> Result<Menu<tauri::Wry>, Box<dyn std::error::Error>> {
    let app_menu = SubmenuBuilder::new(app, "Claude Board")
        .about(None)
        .separator()
        .item(
            &MenuItemBuilder::new("Preferences...")
                .accelerator("Cmd+,")
                .id("preferences")
                .build(app)?,
        )
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;

    let edit_menu = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;

    let window_menu = SubmenuBuilder::new(app, "Window")
        .minimize()
        .separator()
        .item(
            &MenuItemBuilder::new("Full Screen")
                .accelerator("Ctrl+Cmd+F")
                .id("fullscreen")
                .build(app)?,
        )
        .build()?;

    // The real update banner needs a published release to appear, so a debug
    // build gets a menu item that fakes the `update:ready` event and exercises
    // the banner and the restart command. Compiled out of release builds.
    #[cfg(debug_assertions)]
    let debug_menu = SubmenuBuilder::new(app, "Debug")
        .item(
            &MenuItemBuilder::new("Simulate Update Ready")
                .id("simulate_update")
                .build(app)?,
        )
        .build()?;

    #[cfg(debug_assertions)]
    let menu = Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu, &debug_menu])?;
    #[cfg(not(debug_assertions))]
    let menu = Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu])?;

    Ok(menu)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Centralised logging: tauri-plugin-log writes a rotating log file per
    // platform-standard app log directory, mirrors output to stdout in dev,
    // and exposes the same sink to the frontend via its JS API. Earlier we
    // used env_logger which only printed to stdout — no file artifact was
    // kept, which made bug reports hard to triage.
    let log_plugin = tauri_plugin_log::Builder::default()
        .level(log::LevelFilter::Info)
        // Noisy third-party crates: keep them at warn so the log stays useful.
        .level_for("hyper", log::LevelFilter::Warn)
        .level_for("reqwest", log::LevelFilter::Warn)
        .level_for("rustls", log::LevelFilter::Warn)
        .level_for("tungstenite", log::LevelFilter::Warn)
        .level_for("h2", log::LevelFilter::Warn)
        .max_file_size(5_000_000) // 5 MB per file
        .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepAll)
        .targets([
            tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
            tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir { file_name: None }),
            tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview),
        ])
        .build();

    tauri::Builder::default()
        .plugin(log_plugin)
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                w.set_focus().ok();
            }
        }))
        .setup(|app| {
            set_app_handle(app.handle().clone());
            if let Some(cfg) = config::load(app) {
                migration::migrate_from_electron(std::path::Path::new(&cfg.data_dir));
                if let Err(e) = db::init_db(&cfg.data_dir) {
                    log::error!("Database initialization failed: {}", e);
                    return Err(Box::<dyn std::error::Error>::from(e));
                }

                // Recover orphaned tasks and start auto-queue
                services::queue::startup_recovery(app.handle());

                // Re-attach the watches for external agents. After queue recovery
                // because both reconcile state left by the previous process, and
                // before the window opens so the Agents view has live statuses to
                // render rather than the ones that were true at the last quit.
                services::agent_watch::start_all();

                // Refresh the model catalog in the background. Blocking HTTP on a
                // dedicated thread keeps the splash screen and the model dropdown
                // off the network path entirely.
                std::thread::spawn(|| {
                    services::model_catalog::sync_if_stale(&db::get_db());
                });

                let port = cfg.port;
                tauri::async_runtime::spawn(async move {
                    services::http_api::start_server(port).await;
                });

                let win_builder = tauri::WebviewWindowBuilder::new(
                    app,
                    "main",
                    tauri::WebviewUrl::App("index.html".into()),
                )
                .title("Claude Board")
                .inner_size(1400.0, 900.0)
                .min_inner_size(800.0, 600.0)
                .center()
                .disable_drag_drop_handler();

                // `hidden_title` suppresses only the text drawn in the title bar.
                // The window keeps its title for the Window menu, Mission Control
                // and the app switcher.
                #[cfg(target_os = "macos")]
                let win_builder = win_builder
                    .title_bar_style(tauri::TitleBarStyle::Overlay)
                    .hidden_title(true);

                let main_window = win_builder.build()?;

                // ─── macOS App Menu ───
                #[cfg(target_os = "macos")]
                {
                    if let Ok(menu) = build_macos_menu(app) {
                        app.set_menu(menu).ok();
                    }
                }

                // ─── System Tray (best-effort, don't crash if it fails) ───
                if let Err(e) = (|| -> Result<(), Box<dyn std::error::Error>> {
                    let show_item =
                        MenuItem::with_id(app, "show", "Claude Board", true, None::<&str>)?;
                    let sep = PredefinedMenuItem::separator(app)?;
                    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
                    let tray_menu = Menu::with_items(app, &[&show_item, &sep, &quit_item])?;

                    let mut builder = TrayIconBuilder::new()
                        .tooltip("Claude Board")
                        .menu(&tray_menu)
                        .on_menu_event(|app, event| match event.id().as_ref() {
                            "show" => {
                                if let Some(w) = app.get_webview_window("main") {
                                    w.show().ok();
                                    w.unminimize().ok();
                                    w.set_focus().ok();
                                }
                            }
                            "quit" => {
                                app.exit(0);
                            }
                            _ => {}
                        })
                        .on_tray_icon_event(|tray, event| {
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            } = event
                            {
                                let app = tray.app_handle();
                                if let Some(w) = app.get_webview_window("main") {
                                    w.show().ok();
                                    w.unminimize().ok();
                                    w.set_focus().ok();
                                }
                            }
                        });

                    if let Some(icon) = app.default_window_icon() {
                        builder = builder.icon(icon.clone());
                    }

                    builder.build(app)?;
                    Ok(())
                })() {
                    log::warn!("System tray init failed: {}", e);
                }

                // ─── Minimize to Tray: intercept window close ───
                let close_handle = app.handle().clone();
                main_window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        let pool = db::get_db();
                        let s = db::settings::get(&pool);
                        if s.minimize_to_tray {
                            api.prevent_close();
                            if let Some(w) = close_handle.get_webview_window("main") {
                                w.hide().ok();
                            }
                        }
                    }
                });

                // The automatic update check is off, deliberately.
                //
                // It ran two seconds after every launch and, on finding a higher
                // version, called `download_and_install` with no prompt — so the
                // running build replaced itself. That was inherited from the upstream
                // project this repo forked from, along with an endpoint pointing at
                // *upstream's* releases and upstream's public key, which together
                // would have installed their binary over this one the first time they
                // tagged a release ahead of this version.
                //
                // The endpoint in tauri.conf.json now names this repository, and the
                // plugin stays registered so the capability and the frontend's update
                // banner keep working. To turn this back on, restore the check here —
                // and generate a signing key first, because `pubkey` there is still
                // upstream's and nothing this repo builds can satisfy it.
            } else {
                tauri::WebviewWindowBuilder::new(
                    app,
                    "setup",
                    tauri::WebviewUrl::App("setup.html".into()),
                )
                .title("Claude Board Setup")
                .inner_size(620.0, 720.0)
                .resizable(false)
                .center()
                .decorations(false)
                .build()?;
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Setup
            setup::get_default_dir,
            setup::browse_folder,
            setup::check_system,
            setup::check_directory,
            setup::finish,
            setup::quit,
            // Projects
            commands::projects::get_projects,
            commands::projects::get_projects_summary,
            commands::projects::get_project,
            commands::projects::create_project,
            commands::projects::update_project,
            commands::projects::delete_project,
            commands::projects::get_project_groups,
            commands::projects::reset_circuit_breaker,
            commands::workspaces::get_workspace_roots,
            commands::workspaces::set_workspace_roots,
            commands::workspaces::get_task_reference_roots,
            commands::workspaces::get_task_target_roots,
            commands::workspaces::get_project_memory,
            commands::git_resources::get_git_resources,
            commands::git_resources::create_task_pr,
            commands::git_resources::rebase_task_into_main,
            commands::git_resources::create_git_resource_pr,
            commands::git_resources::rebase_git_resource_into_main,
            // Tasks
            commands::tasks::get_tasks,
            commands::tasks::get_task,
            commands::tasks::create_task,
            commands::tasks::update_task,
            commands::tasks::change_task_status,
            commands::tasks::start_task_with_prerequisites,
            commands::tasks::start_task_despite_stopped_run,
            commands::tasks::plan_prerequisites,
            commands::tasks::resume_stopped_run,
            commands::tasks::abandon_run,
            commands::tasks::resolve_stopped_run,
            commands::tasks::delete_task,
            commands::tasks::get_task_logs,
            commands::tasks::stop_task,
            commands::tasks::restart_task,
            commands::tasks::request_changes,
            commands::tasks::get_revisions,
            commands::tasks::get_task_detail,
            commands::tasks::reorder_queue,
            commands::tasks::reorder_tasks,
            commands::tasks::set_task_dependency,
            commands::tasks::add_task_dependency,
            commands::tasks::remove_task_dependency,
            commands::tasks::get_task_dependencies,
            commands::tasks::get_task_events,
            commands::tasks::get_execution_waves,
            commands::tasks::get_dependency_graph,
            commands::tasks::get_pipeline_status,
            commands::tasks::get_task_diff,
            commands::tasks::get_active_file_map,
            commands::tasks::get_agent_activity,
            // Stats
            commands::stats::get_project_stats,
            commands::stats::get_claude_usage,
            commands::stats::get_activity,
            commands::stats::get_claude_md,
            commands::stats::save_claude_md,
            // Snippets
            commands::snippets::get_snippets,
            commands::snippets::create_snippet,
            commands::snippets::update_snippet,
            commands::snippets::delete_snippet,
            // Templates
            commands::templates::get_templates,
            commands::templates::create_template,
            commands::templates::update_template,
            commands::templates::delete_template,
            // Attachments
            commands::attachments::get_attachments,
            commands::attachments::upload_attachment,
            commands::attachments::delete_attachment,
            // Webhooks
            commands::webhooks::get_webhooks,
            commands::webhooks::create_webhook,
            commands::webhooks::update_webhook,
            commands::webhooks::delete_webhook,
            commands::webhooks::test_webhook,
            // External agents (Agents view)
            commands::ext_agents::list_ext_agents,
            commands::ext_agents::get_ext_agent,
            commands::ext_agents::create_ext_agent,
            commands::ext_agents::update_ext_agent,
            commands::ext_agents::pause_ext_agent,
            commands::ext_agents::resume_ext_agent,
            commands::ext_agents::delete_ext_agent,
            commands::ext_agents::get_ext_agent_logs,
            commands::ext_agents::clear_ext_agent_logs,
            // Executable personas used by Agent Flows
            commands::flow_agents::list_flow_agents,
            commands::flow_agents::create_flow_agent,
            commands::flow_agents::update_flow_agent,
            commands::flow_agents::delete_flow_agent,
            commands::flow_agents::promote_role_to_agent,
            commands::flows::list_flows,
            commands::flows::get_flow,
            commands::flows::save_flow,
            commands::flows::delete_flow,
            commands::flows::validate_flow,
            commands::flows::start_flow_run,
            commands::flows::list_flow_runs,
            commands::flows::get_flow_run,
            commands::flows::stop_flow_run,
            commands::flows::submit_review,
            // Attention inbox (Home)
            commands::agent_inbox::list_inbox,
            commands::agent_inbox::inbox_count,
            commands::agent_inbox::get_agent_request,
            commands::agent_inbox::create_agent_request,
            commands::agent_inbox::reply_agent_request,
            commands::agent_inbox::close_agent_request,
            commands::agent_inbox::delete_agent_request,
            // Roles
            commands::roles::get_roles,
            commands::roles::get_global_roles,
            commands::roles::create_role,
            commands::roles::update_role,
            commands::roles::delete_role,
            // Auth
            commands::auth::get_auth_status,
            commands::auth::enable_auth,
            commands::auth::disable_auth,
            // Planning
            commands::planning::start_planning,
            commands::planning::approve_plan,
            commands::planning::cancel_planning,
            commands::planning::get_planning_status,
            commands::planning::start_flow_planning,
            commands::planning::approve_flow_plan,
            // Claude Manager
            commands::claude_manager::get_auth_info,
            commands::claude_manager::list_mcp_servers,
            commands::claude_manager::add_mcp_server,
            commands::claude_manager::remove_mcp_server,
            commands::claude_manager::list_plugins,
            commands::claude_manager::install_plugin,
            commands::claude_manager::uninstall_plugin,
            commands::claude_manager::toggle_plugin,
            commands::claude_manager::list_marketplaces,
            commands::claude_manager::add_marketplace,
            commands::claude_manager::remove_marketplace,
            commands::claude_manager::get_claude_settings,
            commands::claude_manager::save_claude_settings,
            commands::claude_manager::list_agents,
            commands::claude_manager::get_claude_version,
            commands::claude_manager::update_claude_cli,
            commands::claude_manager::get_hooks,
            commands::claude_manager::save_hooks,
            commands::claude_manager::list_sessions,
            commands::claude_manager::get_permission_rules,
            commands::claude_manager::prescan_stats,
            commands::claude_manager::scan_codebase,
            commands::claude_manager::save_scan_result,
            commands::claude_manager::get_scan_history,
            commands::claude_manager::get_scan_detail,
            commands::claude_manager::delete_scan,
            commands::claude_manager::get_suggestions,
            // Custom Commands & Skills
            commands::claude_manager::list_custom_commands,
            commands::claude_manager::list_custom_skills,
            commands::claude_manager::save_custom_skill,
            commands::claude_manager::delete_custom_skill,
            commands::claude_manager::fetch_github_skills,
            commands::claude_manager::fetch_skill_content,
            // Settings
            commands::settings::get_app_settings,
            commands::settings::update_app_settings,
            // GitHub
            commands::github::github_detect_repo,
            commands::github::github_check_status,
            commands::github::github_fetch_issues,
            commands::github::github_import_issues,
            commands::github::github_close_issue,
            // Workflows
            commands::workflows::get_workflow_templates,
            commands::workflows::create_workflow_template,
            commands::workflows::update_workflow_template,
            commands::workflows::delete_workflow_template,
            commands::workflows::apply_workflow_template,
            commands::chat::chat_send,
            commands::chat::get_orchestrator,
            commands::chat::list_orchestrator_threads,
            commands::chat::get_orchestrator_messages,
            commands::chat::fork_orchestrator_thread,
            commands::chat::archive_orchestrator_thread,
            commands::chat::merge_orchestrator_thread,
            commands::chat::update_orchestrator_settings,
            commands::chat::orchestrator_send,
            commands::chat::stop_orchestrator,
            // Roadmap (GSD)
            commands::roadmap::get_milestones,
            commands::roadmap::create_milestone,
            commands::roadmap::update_milestone,
            commands::roadmap::delete_milestone,
            commands::roadmap::get_phases,
            commands::roadmap::create_phase,
            commands::roadmap::update_phase,
            commands::roadmap::delete_phase,
            commands::roadmap::reorder_phases,
            commands::roadmap::insert_phase,
            commands::roadmap::get_plans,
            commands::roadmap::create_plan,
            commands::roadmap::update_plan,
            commands::roadmap::delete_plan,
            commands::roadmap::link_task_to_plan,
            commands::roadmap::unlink_task_from_plan,
            commands::roadmap::get_plan_tasks,
            commands::roadmap::get_roadmap,
            commands::roadmap::get_phase_progress,
            commands::roadmap::update_success_criterion,
            commands::roadmap::plan_phase,
            commands::roadmap::approve_phase_plan,
            commands::roadmap::execute_phase,
            // GSD Package Integration
            commands::gsd::gsd_check_status,
            commands::gsd::gsd_health_check,
            commands::gsd::gsd_list_todos,
            commands::gsd::gsd_install,
            commands::gsd::gsd_get_roadmap,
            commands::gsd::gsd_get_state,
            commands::gsd::gsd_get_project,
            commands::gsd::gsd_get_phase_details,
            commands::gsd::gsd_get_config,
            commands::gsd::gsd_parse_phase_plans,
            commands::gsd::gsd_create_tasks_from_plans,
            // Logs (for bug reports)
            commands::app::restart_app,
            commands::logs::get_logs_dir,
            commands::logs::open_logs_dir,
            // Git utilities
            commands::git_utils::check_git_repo,
            commands::git_utils::init_git_repo,
            // Models registry
            commands::models::list_models,
            commands::models::add_custom_model,
            commands::models::update_custom_model,
            commands::models::delete_model,
            commands::models::reset_model,
            commands::models::refresh_models,
            commands::models::models_synced_at,
            // Artifacts
            commands::artifacts::list_artifacts,
            commands::artifacts::get_artifact,
            commands::artifacts::update_artifact,
            commands::artifacts::delete_artifact,
            commands::artifacts::artifact_reference,
            commands::artifacts::add_artifact_ref,
            commands::artifacts::remove_artifact_ref,
            commands::artifacts::task_artifacts,
            commands::blockers::get_blocker,
            commands::blockers::task_blockers,
            commands::blockers::answer_blocker,
            commands::blockers::cancel_blocker,
            commands::discussion::get_discussion,
            commands::discussion::post_discussion_message,
            commands::discussion::resume_with_discussion,
            commands::artifacts::repair_artifacts,
            commands::artifacts::set_artifact_tags,
            commands::artifacts::reveal_artifact,
        ])
        .on_menu_event(|app, event| {
            match event.id().as_ref() {
                "preferences" => {
                    app.emit("menu:preferences", ()).ok();
                }
                #[cfg(debug_assertions)]
                "simulate_update" => {
                    // Same shape the updater emits, so the banner and its
                    // "Restart Now" button take the real code path.
                    log::info!("Simulating update:ready");
                    app.emit(
                        "update:ready",
                        serde_json::json!({ "version": "0.0.0-simulated", "status": "ready" }),
                    )
                    .ok();
                }
                "fullscreen" => {
                    if let Some(w) = app.get_webview_window("main") {
                        if let Ok(fs) = w.is_fullscreen() {
                            w.set_fullscreen(!fs).ok();
                        }
                    }
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                services::queue::request_shutdown();
                // Tailed children are ours: a `tail -F` left running would outlive
                // the window that started it and never be reaped.
                services::agent_watch::shutdown_all();
            }
        });
}
