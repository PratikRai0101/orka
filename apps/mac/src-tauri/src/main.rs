mod account_profile;
mod agent_sessions;
mod antigravity_sessions;
mod attention;
mod auth;
mod bundles;
mod claude_import;
mod codex_import;
mod codex_skills;
mod codex_trust;
mod commands;
mod context_sharing;
mod db;
mod desktop_usage;
mod device_metadata;
mod doctor;
mod env;
mod git_artifacts;
mod global_skills;
mod governance;
mod handoffs;
mod history;
mod inbox;
mod indexer;
mod local_resources;
mod main_window;
mod memory_context;
mod memory_upload;
mod memory_upload_review;
mod menu_bar;
mod native;
mod onboarding;
mod opencode_sessions;
mod packages;
mod pi_sessions;
mod plans;
mod plugin_broker;
mod plugin_connection;
mod plugin_mcp;
mod plugin_operations;
mod plugin_process;
mod plugin_update;
mod private_cloud;
mod profiles;
mod projects;
mod repair;
mod repositories;
mod resource_commands;
mod scan_cache;
mod selective_sharing;
mod session_cleanup;
mod session_forks;
mod session_launcher;
mod session_presentation;
mod session_redaction;
mod session_translation;
mod settings;
mod settings_lifecycle;
mod skill_decision;
mod skill_reconciliation;
mod skill_usage;
mod sources;
mod sync;
mod sync_queue;
mod sync_schedule;
mod team_compact_session;
#[cfg(test)]
mod tests;
mod transcript;
mod updates;
mod upload_review;
mod worktree_integration;
mod worktrees;
use serde_json::json;
#[cfg(debug_assertions)]
use serde_json::Value;
use std::io::Read;
use tauri::Manager;
fn main() {
    let mut args = std::env::args().collect::<Vec<_>>();
    if let Err(error) = profiles::initialize(&mut args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    if args
        .get(1)
        .is_some_and(|a| a == "--orka-clean-session-blobs")
    {
        std::process::exit(session_cleanup::run(&args[2..]));
    }
    let _storage = match session_cleanup::lock_runtime() {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    let _launch = match updates::initialize(&mut args) {
        Ok(Some(guard)) => guard,
        Ok(None) if args.get(1).is_some_and(|a| a == "--orka-open-session") => {
            eprintln!("Orka could not start the session launcher. Open Orka to check its update status, then retry.");
            std::process::exit(1);
        }
        Ok(None) => return,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    if args.get(1).is_some_and(|a| a == "--orka-doctor") {
        std::process::exit(doctor::Doctor::run());
    }
    #[cfg(debug_assertions)]
    if args.get(1).is_some_and(|a| a == "--orka-env-test") {
        env::test_support::run();
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-agent") {
        tokio::runtime::Runtime::new()
            .expect("Background runtime")
            .block_on(sync::run());
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-plugin") {
        plugin_update::record_bridge();
        if let Err(error) = plugin_mcp::run() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-open-session") {
        match session_launcher::open_cli(&args[2..]) {
            Ok(result) => println!("{result}"),
            Err(error) => {
                eprintln!("Orka open session: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-sync") {
        if let Err(error) = tokio::runtime::Runtime::new()
            .expect("Sync runtime")
            .block_on(sync::once())
        {
            eprintln!("Orka sync: {error}");
            std::process::exit(1);
        }
        println!("Orka sync completed");
        return;
    }
    if args
        .get(1)
        .is_some_and(|a| a == "--orka-claude-worktree-plugin")
    {
        match native::Hooks::claude_worktree_plugin() {
            Ok(directory) => println!("{}", directory.display()),
            Err(error) => {
                eprintln!("Orka Claude plugin: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let worktree_hook = args
        .get(1)
        .is_some_and(|a| a == "--orka-claude-worktree-hook");
    if worktree_hook || args.get(1).is_some_and(|a| a == "--orka-hook") {
        let mut input = String::new();
        let _ = std::io::stdin().take(1_000_000).read_to_string(&mut input);
        let result = serde_json::from_str(&input)
            .map_err(|e| e.to_string())
            .and_then(|v| {
                let argument = args.get(2).map(String::as_str).unwrap_or("");
                if worktree_hook {
                    native::claude_worktree_hook(argument, v)
                } else {
                    native::hook(argument, v)
                }
            });
        match result {
            Ok(v) => println!("{v}"),
            Err(e) => {
                eprintln!("Orka hook: {e}");
                println!("{{}}");
            }
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-context") {
        let mut raw = String::new();
        let _ = std::io::stdin().take(2_000_000).read_to_string(&mut raw);
        let result = serde_json::from_str::<serde_json::Value>(&raw)
            .map_err(|e| e.to_string())
            .and_then(|v| {
                let action = v["action"].as_str().ok_or("Missing action")?.to_string();
                if ![
                    "context",
                    "catalog",
                    "resource",
                    "drafts",
                    "draft",
                    "save-candidate",
                    "submit-draft",
                    "refresh-draft",
                    "request-access",
                    "requests",
                    "request",
                    "reconcile-history",
                ]
                .contains(&action.as_str())
                {
                    return Err("This agent operation is unavailable".into());
                }
                tokio::runtime::Runtime::new()
                    .map_err(|e| e.to_string())?
                    .block_on(async {
                        let result =
                            governance::governance_command(action, v["input"].clone()).await;
                        if result.is_ok() {
                            desktop_usage::finish_context().await;
                        }
                        result
                    })
            });
        match result {
            Ok(value) => println!("{value}"),
            Err(error) => {
                println!("{}", json!({"status":"awaiting_permission","error":error}));
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(debug_assertions)]
    if args.get(1).is_some_and(|a| a == "--orka-test") {
        if std::env::var_os("ORKA_TEST_HOME").is_none() {
            eprintln!("Isolated test home required");
            std::process::exit(1);
        }
        let mut raw = String::new();
        std::io::stdin()
            .read_to_string(&mut raw)
            .expect("Test input");
        let input: Value = serde_json::from_str(&raw).expect("Test JSON");
        let result:db::Result<Value>=match input["action"].as_str().unwrap_or("") {
            "rpc"=>native::Rpc::connect().and_then(|mut rpc|rpc.call(input["method"].as_str().unwrap_or(""),input["params"].clone())),
            "configure"=>commands::configure(input["config"].clone()).map(|_|json!({"ok":true})),
            "record-desktop-usage"=>desktop_usage::test_record(input),
            "test-session"=>auth::test_session(&input["session"]).map(|_|json!({"ok":true})),
            "switch-service"=>commands::switch_service(input["config"].clone()).map(|_|json!({"ok":true})),
            "begin-sign-in"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(commands::begin_sign_in(input["method"].as_str().unwrap_or("").into(),input["email"].as_str().map(str::to_string))),
            "complete-sign-in"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(commands::complete_sign_in(input["callback"].as_str().map(str::to_string),input["code"].as_str().map(str::to_string))),
            "sign-in"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(commands::sign_in(input["email"].as_str().unwrap_or("").into(),input["password"].as_str().unwrap_or("").into())),
            "sign-out"=>auth::sign_out().map(|_|json!({"ok":true})),
            "snapshot"=>commands::snapshot(),
            "remember-project"=>(|| {
                commands::remember_project(
                    input["projectId"].as_str().unwrap_or("").into(),
                    input["accountId"].as_str().unwrap_or("").into(),
                    input["serviceOrigin"].as_str().unwrap_or("").into(),
                    serde_json::from_value(input["selectionOrder"].clone()).map_err(|error| error.to_string())?,
                ).map(|_|Value::Null)
            })(),
            "resource-command"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(resource_commands::run_command(input["operation"].as_str().unwrap_or("").into(),input["input"].clone(),None)),
            "menu-bar-snapshot"=>menu_bar::menu_bar_snapshot(),
            "session-launch-options"=>session_launcher::options(input["id"].as_str().unwrap_or("")).and_then(|options|serde_json::to_value(options).map_err(|e|e.to_string())),
            "session-handoff-prompt"=>session_launcher::handoff_prompt(input["id"].as_str().unwrap_or("")),
            "resume-session"=>session_launcher::Tool::parse(input["tool"].as_str().unwrap_or("")).and_then(|tool| {
                let destination=serde_json::from_value(input.get("destination").cloned().unwrap_or(json!("desktop"))).map_err(|e|e.to_string())?;
                if input["fork"] == true { session_launcher::launch(input["id"].as_str().unwrap_or(""),tool,destination,true) }
                else { session_launcher::resume(input["id"].as_str().unwrap_or(""),tool,destination) }
            }),
            "onboarding"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(onboarding::onboarding_command(input["operation"].as_str().unwrap_or("").into(),input["input"].clone(),input.get("context").cloned())),
            "repository"=>(|| -> db::Result<Value> {
                let context: repositories::Context = serde_json::from_value(input["context"].clone()).map_err(|e| e.to_string())?;
                tokio::runtime::Runtime::new().map_err(|e|e.to_string())?.block_on(async {
                    let operation=input["operation"].as_str().ok_or("Missing repository operation")?;
                    let result=repositories::repository_command(operation.into(),input["input"].clone(),context.clone()).await?;
                    if operation=="clone" && input["wait"]==true {
                        for _ in 0..600 {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            let jobs=repositories::repository_command("jobs".into(),json!({}),context.clone()).await?;
                            if let Some(job)=jobs.as_array().and_then(|jobs|jobs.iter().find(|job|job["id"]==result["id"])) {
                                if !["queued","cloning","connecting"].contains(&job["state"].as_str().unwrap_or("")) {return Ok(job.clone());}
                            }
                        }
                        return Err("Clone acceptance timed out".into());
                    }
                    Ok(result)
                })
            })(),
            "profile-info"=>(|| -> db::Result<Value> { Ok(json!({"profile":profiles::current(),"root":db::root()?,"keychain":profiles::credential_service()?,"agent":profiles::label(),"codexHome":native::codex_home()?,"claudeHome":native::claude_home()?})) })(),
            "profiles"=>profiles::profile_list(),
            "session-user"=>auth::session().map(|value|json!({"user":value["user"]["id"]})),
            "queue-callback"=>profiles::queue_callback(input["callback"].as_str().unwrap_or("")).map(|name|json!({"profile":name})),
            "take-callback"=>profiles::take_callback().map(|callback|json!({"callback":callback})),
            "project"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(projects::project_command(input["operation"].as_str().unwrap_or("").into(),input["input"].clone())),
            "cloud-action"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(commands::run_cloud_action(input["operation"].as_str().unwrap_or("").into(),input["input"].clone(),None)),
            "connect"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(sources::connect_project_sources(input["id"].as_str().unwrap_or("").into(),vec![input["path"].as_str().unwrap_or("").into()],input["sourceId"].as_str().map(str::to_owned))).map(|_|json!({"ok":true})),
            "sync-now"=>commands::sync_now().map(|_|json!({"ok":true})),
            "session-action"=>commands::session_action(input["id"].as_str().unwrap_or("").into(),input["operation"].as_str().unwrap_or("").into(),input["conflictId"].as_str().map(str::to_owned),input["selected"].as_str().map(str::to_owned)).map(|_|json!({"ok":true})),
            "scan"=>db::open().and_then(|db|indexer::scan(&db,&input["project"]).map(|_|json!({"resources":db::rows(&db,"SELECT value FROM resources",&[]).unwrap_or_default(),"outbox":db::rows(&db,"SELECT value FROM outbox",&[]).unwrap_or_default()}))),
            "sync"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(sync::once()).map(|_|json!({"ok":true})),
            "materialize"=>db::open().and_then(|db|sync::materialize(&db,&input["project"],&input["resource"]).map(|_|json!({"ok":true}))),
            _=>Err("Unknown test action".into())
        };
        match result {
            Ok(v) => println!("{v}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let _instance = match profiles::acquire_instance() {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            updates::clean_exit();
            return;
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    plugin_update::record_bridge();
    let mut context = tauri::generate_context!();
    if profiles::current() != "default" {
        for window in &mut context.config_mut().app.windows {
            window.incognito = true;
        }
    }
    tauri::Builder::default()
        .manage(settings_lifecycle::SettingsCloseGuard::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_deep_link::init())
        .setup(|_app| {
            #[cfg(target_os = "macos")]
            settings_lifecycle::install_quit_menu(_app.handle())?;
            #[cfg(target_os = "macos")]
            menu_bar::install(_app.handle())?;
            db::open().map_err(std::io::Error::other)?;
            if let Err(e) = commands::ensure_agent() {
                db::set(
                    &db::open().map_err(std::io::Error::other)?,
                    "daemon",
                    &json!({"running":false,"error":e}),
                )
                .map_err(std::io::Error::other)?;
            }
            _app.manage(plugin_broker::start().map_err(std::io::Error::other)?);
            onboarding::resume_sync();
            sync::start_foreground();
            profiles::watch_focus_requests(_app.handle().clone());
            Ok(())
        })
        .invoke_handler(|invoke| {
            if invoke.message.webview_ref().label() == menu_bar::LABEL
                && !menu_bar::allows_command(invoke.message.command())
            {
                invoke
                    .resolver
                    .reject("This command is unavailable in the menu bar");
                return true;
            }
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
                menu_bar::menu_bar_snapshot,
                menu_bar::menu_bar_action,
                menu_bar::menu_bar_resize,
                settings_lifecycle::guard_settings_close,
                settings_lifecycle::finish_settings_close,
                onboarding::onboarding_command_view,
                commands::open_legal_link,
                commands::open_web_link,
                env::env_command,
                governance::governance_command,
                profiles::profile_list,
                profiles::open_profile,
                profiles::route_auth_callback,
                profiles::route_plugin_callback,
                profiles::profile_events,
                plugin_connection::plugin_authorization,
                plugin_connection::plugin_connection_status,
                plugin_connection::plugin_connection_requests,
                plugin_connection::plugin_connection_attention,
                plugin_update::plugin_update_status,
                plugin_update::update_orka_plugins,
                plugin_update::install_orka_plugin,
                commands::snapshot,
                commands::remember_project,
                inbox::inbox_command,
                desktop_usage::record_desktop_usage,
                local_resources::local_resource_catalog,
                resource_commands::resource_command,
                projects::project_command,
                settings::settings_command,
                commands::configure,
                commands::sign_in,
                commands::switch_service,
                commands::auth_capabilities,
                commands::begin_sign_in,
                commands::pending_email_sign_in,
                commands::complete_sign_in,
                commands::cancel_sign_in,
                commands::retry_sign_in_storage,
                commands::sign_out,
                commands::sync_now,
                commands::rescan_project,
                commands::cancel_sync,
                commands::sync_queue_state,
                commands::sync_progress,
                commands::cloud_action,
                commands::cancel_project_setup,
                commands::invite_preview,
                commands::connect_project,
                sources::connect_project_sources,
                repositories::repository_command_view,
                sources::disconnect_project_source,
                sources::start_source_sync,
                sources::scan_project_folders,
                commands::disconnect_project,
                commands::inspect_resource,
                transcript::open_transcript,
                transcript::read_transcript,
                transcript::close_transcript,
                commands::session_messages,
                commands::session_display_title,
                commands::open_editor,
                commands::session_action,
                commands::resolve_session_recovery,
                commands::resume_session,
                commands::session_launch_options,
                commands::set_session_terminal,
                commands::session_handoff_prompt,
                handoffs::handoff_candidates,
                handoffs::create_handoff,
                handoffs::list_handoffs,
                handoffs::revoke_handoff,
                commands::export_bundle,
                commands::export_project,
                commands::import_bundle,
                global_skills::scan_global_skills,
                global_skills::add_global_skill,
                global_skills::add_global_skills,
                skill_usage::global_skill_usage,
                skill_usage::project_skill_usage,
                commands::retry_uploads,
                commands::background_agent,
                updates::update_ready,
                updates::update_status,
                updates::update_install,
                updates::open_update_changelog
            ];
            handler(invoke)
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if !settings_lifecycle::request(window.app_handle(), "close") {
                    let _ = window.hide();
                }
            }
        })
        .build(context)
        .expect("Unable to start Orka")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                let (reveal, routing_error) = main_window::route_opened(urls, profiles::current());
                if reveal {
                    let _ = menu_bar::open_main(app);
                }
                if let Some(error) = routing_error {
                    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                    eprintln!("Orka could not route sign-in callback: {error}");
                    app.dialog()
                        .message("Orka couldn’t open the window that requested this sign-in. Open the sign-in link again to retry.")
                        .title("Couldn’t open sign-in")
                        .kind(MessageDialogKind::Error)
                        .show(|_| {});
                }
            }
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Reopen { .. }) {
                let _ = menu_bar::open_main(app);
            }
            if let tauri::RunEvent::ExitRequested { api, .. } = &event {
                if settings_lifecycle::request(app, "quit") {
                    api.prevent_exit();
                }
            }
            if matches!(event, tauri::RunEvent::Exit) {
                updates::clean_exit();
                env::clear();
            }
        });
}
