// Without the desktop feature only the thencee engine runs, so the app's
// engine functions go unused.
#![cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod account_profile;
mod agent_sessions;
mod antigravity_sessions;
#[cfg(feature = "desktop")]
mod app_record;
mod attention;
#[cfg(feature = "desktop")]
mod auth;
#[cfg(feature = "desktop")]
mod bundles;
mod claude_import;
mod codex_import;
mod codex_skills;
mod codex_trust;
#[cfg(feature = "desktop")]
mod commands;
pub(crate) mod compat;
mod context_sharing;
mod db;
#[cfg(feature = "desktop")]
mod desktop_usage;
mod device_metadata;
#[cfg(feature = "desktop")]
mod doctor;
#[cfg(feature = "desktop")]
mod engine_commands;
mod git_artifacts;
mod global_skills;
mod governance;
mod handoffs;
mod headless_sync;
mod history;
mod host;
#[cfg(feature = "desktop")]
mod inbox;
mod indexer;
mod intake_receipts;
#[cfg(target_os = "linux")]
mod linux_platform;
mod local_edit_watch;
mod local_resources;
#[cfg(feature = "desktop")]
mod main_window;
mod memory_context;
mod memory_upload;
mod memory_upload_review;
#[cfg(feature = "desktop")]
mod menu_bar;
mod native;
mod onboarding;
mod opencode_sessions;
mod packages;
mod pi_sessions;
mod plans;
#[cfg(feature = "desktop")]
#[cfg_attr(not(unix), path = "plugin_broker_unavailable.rs")]
mod plugin_broker;
#[cfg(feature = "desktop")]
mod plugin_connection;
#[cfg(feature = "desktop")]
mod plugin_mcp;
mod plugin_operations;
#[cfg(feature = "desktop")]
mod plugin_process;
#[cfg(feature = "desktop")]
#[cfg_attr(not(unix), path = "plugin_update_unavailable.rs")]
mod plugin_update;
mod private_cloud;
#[cfg(feature = "desktop")]
mod profiles;
mod projects;
mod repair;
mod repositories;
mod resource_commands;
mod scan_cache;
mod selective_sharing;
#[cfg(feature = "desktop")]
mod session_cleanup;
mod session_forks;
mod session_launcher;
mod session_presentation;
mod session_redaction;
mod session_translation;
mod settings;
#[cfg(feature = "desktop")]
mod settings_lifecycle;
mod skill_decision;
mod skill_reconciliation;
mod skill_usage;
mod sources;
mod standalone_engine;
mod sync;
mod sync_heartbeat;
mod sync_queue;
mod sync_schedule;
mod team_compact_session;
#[cfg(test)]
mod test_http;
#[cfg(all(feature = "desktop", any(test, debug_assertions)))]
mod test_support;
#[cfg(all(test, unix))]
mod tests;
mod transcript;
#[cfg(all(test, not(unix)))]
pub(crate) mod tests {
    pub(crate) static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
#[cfg(feature = "desktop")]
mod updates;
mod upload_review;
#[cfg(windows)]
mod windows_platform;
mod worktree_integration;
mod worktrees;
#[cfg(feature = "desktop")]
use serde_json::json;
#[cfg(all(feature = "desktop", debug_assertions))]
use serde_json::Value;
#[cfg(feature = "desktop")]
use std::io::Read;
#[cfg(feature = "desktop")]
use tauri::Manager;

/// The app's side of the calls the sync engine makes upward.
#[cfg(feature = "desktop")]
struct DesktopHost;

#[cfg(feature = "desktop")]
impl host::Host for DesktopHost {
    fn tokens(&self) -> &dyn host::TokenSource {
        &auth::SessionTokens
    }
    fn account_changing(&self, reason: &str) -> db::Result<()> {
        plugin_connection::invalidate(reason)
    }
    fn account_changed(&self) {
        transcript::close_all();
    }
    fn record_usage(
        &self,
        account: &str,
        origin: &str,
        names: &[&str],
        limited: Option<host::LimitedSignal>,
    ) {
        desktop_usage::native_events(account, origin, names, limited);
    }
    fn update_pending(&self) -> bool {
        updates::installation_pending()
    }
    fn profile(&self) -> &str {
        profiles::current()
    }
    fn executable(&self) -> std::io::Result<std::path::PathBuf> {
        updates::executable()
    }
    fn capabilities(&self, origin: String) -> host::CapabilitiesFuture<'_> {
        Box::pin(auth::capabilities(origin))
    }
    fn signed_in_user(&self) -> db::Result<serde_json::Value> {
        auth::session().map(|session| session["user"].clone())
    }
    fn record_outcome(&self, account: &str, origin: &str, name: &'static str) {
        desktop_usage::governance_event(account, origin, name);
    }
    fn turn_on_background_sync(&self) -> db::Result<host::Background> {
        commands::set_background(true)
    }
}

/// The host for tests, which have no entry point to register one.
#[cfg(test)]
pub(crate) fn test_host() -> &'static dyn host::Host {
    &DesktopHost
}

/// Prepares the profile as the app starts, before anything syncs or a
/// Settings save: an interval still on the former default moves to the
/// current one.
#[cfg(feature = "desktop")]
fn prepare_profile(db: &rusqlite::Connection) {
    let _ = sync_schedule::adopt_default(db);
}

/// Runs an agent's `--orka-context` call on its JSON input. The process exits
/// as soon as it prints the result, so the call holds the action's outcome
/// event and sends it before it returns.
#[cfg(feature = "desktop")]
fn context_call(raw: &str) -> db::Result<serde_json::Value> {
    desktop_usage::start_context();
    let v = serde_json::from_str::<serde_json::Value>(raw).map_err(|e| e.to_string())?;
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
            let result = governance::governance_command(action, v["input"].clone()).await;
            if result.is_ok() {
                desktop_usage::finish_context().await;
            }
            result
        })
}

fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    if let Some(code) = standalone_engine::run(&args) {
        std::process::exit(code);
    }
    #[cfg(feature = "desktop")]
    desktop(args);
    #[cfg(not(feature = "desktop"))]
    {
        eprintln!("This build runs only the thencee engine.");
        std::process::exit(2);
    }
}

#[cfg(feature = "desktop")]
fn desktop(mut args: Vec<String>) {
    host::register(&DesktopHost);
    if let Err(error) = profiles::initialize(&mut args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    profiles::set_data_roots();
    if args
        .get(1)
        .is_some_and(|a| a == "--orka-clean-session-blobs")
    {
        std::process::exit(session_cleanup::run(&args[2..]));
    }
    // Before any lock: a mismatched account or service exits without touching files.
    if let Some(code) = headless_sync::run(&mut args) {
        std::process::exit(code);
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
            eprintln!("Thencee could not start the session launcher. Open Thencee to check its update status, then retry.");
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
    if args.get(1).is_some_and(|a| a == "--orka-native-test") {
        test_support::run();
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-agent") {
        tokio::runtime::Runtime::new()
            .expect("Background runtime")
            .block_on(sync::run());
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-plugin") {
        app_record::record();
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
                eprintln!("Thencee open session: {error}");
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
            eprintln!("Thencee sync: {error}");
            std::process::exit(1);
        }
        println!("Thencee sync completed");
        return;
    }
    if args
        .get(1)
        .is_some_and(|a| a == "--orka-claude-worktree-plugin")
    {
        match native::Hooks::claude_worktree_plugin() {
            Ok(directory) => println!("{}", directory.display()),
            Err(error) => {
                eprintln!("Thencee Claude plugin: {error}");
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
                eprintln!("Thencee hook: {e}");
                println!("{{}}");
            }
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--orka-context") {
        let mut raw = String::new();
        let _ = std::io::stdin().take(2_000_000).read_to_string(&mut raw);
        match context_call(&raw) {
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
            "configure"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(commands::configure(input["config"].clone())).map(|_|json!({"ok":true})),
            "record-desktop-usage"=>desktop_usage::test_record(input),
            "test-session"=>auth::test_session(&input["session"]).map(|_|json!({"ok":true})),
            "switch-service"=>tokio::runtime::Runtime::new().expect("Test runtime").block_on(commands::switch_service(input["config"].clone())).map(|_|json!({"ok":true})),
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
            #[cfg(unix)]
            "opencode-plugin"=>plugin_update::test_opencode(input["operation"].as_str().unwrap_or("")),
            #[cfg(unix)]
            "pi-extension"=>plugin_update::test_pi(input["operation"].as_str().unwrap_or("")),
            "session-launch-options"=>session_launcher::options(input["id"].as_str().unwrap_or("")).and_then(|options|serde_json::to_value(options).map_err(|e|e.to_string())),
            "session-handoff-prompt"=>session_launcher::handoff_prompt(input["id"].as_str().unwrap_or("")),
            "resume-session"=>session_launcher::Tool::parse(input["tool"].as_str().unwrap_or("")).and_then(|tool| {
                let destination: session_launcher::Destination = serde_json::from_value(input.get("destination").cloned().unwrap_or(json!("desktop"))).map_err(|e|e.to_string())?;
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
            "discover"=>db::open().and_then(|db|indexer::discover(&db,&governance::project(&db,input["projectId"].as_str().unwrap_or(""))?,input["kind"].as_str().unwrap_or("")).map(Value::from)),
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
    #[cfg(not(target_os = "macos"))]
    if let Some(link) = main_window::startup_link(&args) {
        let routed = if link.host_str() == Some("auth") {
            auth::callback_profile(link.as_str()).and_then(|owner| {
                profiles::deliver_auth_callback(&owner, link.as_str(), profiles::current())?;
                Ok(owner == profiles::current())
            })
        } else {
            profiles::queue_navigation_link(&link).map(|()| true)
        };
        match routed {
            Ok(true) => (),
            Ok(false) => return,
            Err(error) => {
                eprintln!("Thencee could not open the link: {error}");
                std::process::exit(1);
            }
        }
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
    app_record::record();
    let mut context = tauri::generate_context!();
    if profiles::current() != "default" {
        for window in &mut context.config_mut().app.windows {
            window.incognito = true;
        }
    }
    #[cfg(target_os = "linux")]
    gtk::glib::set_application_name("Thencee");
    let builder = tauri::Builder::default()
        .manage(settings_lifecycle::SettingsCloseGuard::default())
        .plugin(tauri_plugin_dialog::init());
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_plugin_deep_link::init());
    builder
        .setup(|_app| {
            #[cfg(target_os = "macos")]
            settings_lifecycle::install_quit_menu(_app.handle())?;
            #[cfg(target_os = "macos")]
            menu_bar::install(_app.handle())?;
            let db = db::open().map_err(std::io::Error::other)?;
            prepare_profile(&db);
            if let Err(e) = commands::ensure_agent() {
                db::set(
                    &db::open().map_err(std::io::Error::other)?,
                    "daemon",
                    &json!({"running":false,"error":e}),
                )
                .map_err(std::io::Error::other)?;
            }
            #[cfg(unix)]
            _app.manage(plugin_broker::start().map_err(std::io::Error::other)?);
            tauri::async_runtime::spawn(settings::pull_opt_out());
            onboarding::resume_sync();
            sync::start_foreground();
            profiles::watch_focus_requests(_app.handle().clone());
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            if let Err(error) = menu_bar::install(_app.handle()) {
                eprintln!("Unable to install the Thencee system tray: {error}");
            }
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
                engine_commands::onboarding_command_view,
                commands::open_legal_link,
                commands::open_web_link,
                engine_commands::governance_command,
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
                plugin_update::remove_orka_plugin,
                plugin_update::dismiss_assistant_sign_out,
                commands::snapshot,
                commands::remember_project,
                inbox::inbox_command,
                desktop_usage::record_desktop_usage,
                engine_commands::local_resource_catalog,
                engine_commands::resource_command,
                engine_commands::project_command,
                engine_commands::settings_command,
                commands::configure,
                commands::sign_in_problem,
                commands::switch_service,
                commands::auth_capabilities,
                commands::sign_in,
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
                engine_commands::connect_project_sources,
                engine_commands::repository_command_view,
                engine_commands::disconnect_project_source,
                engine_commands::start_source_sync,
                engine_commands::scan_project_folders,
                engine_commands::discover_projects,
                commands::disconnect_project,
                commands::inspect_resource,
                engine_commands::open_transcript,
                engine_commands::read_transcript,
                engine_commands::close_transcript,
                commands::session_messages,
                commands::session_display_title,
                commands::open_editor,
                commands::session_action,
                commands::resolve_session_recovery,
                commands::resume_session,
                commands::session_launch_options,
                commands::set_session_terminal,
                commands::session_handoff_prompt,
                engine_commands::handoff_candidates,
                engine_commands::create_handoff,
                engine_commands::list_handoffs,
                engine_commands::revoke_handoff,
                commands::export_bundle,
                commands::export_project,
                commands::import_bundle,
                engine_commands::scan_global_skills,
                engine_commands::add_global_skill,
                engine_commands::add_global_skills,
                engine_commands::global_skill_usage,
                engine_commands::project_skill_usage,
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
                #[cfg(target_os = "macos")]
                if !settings_lifecycle::request(window.app_handle(), "close") {
                    let _ = window.hide();
                }
                #[cfg(not(target_os = "macos"))]
                if !settings_lifecycle::request(window.app_handle(), "quit") {
                    window.app_handle().exit(0);
                }
            }
        })
        .build(context)
        .expect("Unable to start Thencee")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                let (reveal, routing_error) = main_window::route_opened(urls, profiles::current());
                if reveal {
                    let _ = menu_bar::open_main(app);
                }
                if let Some(error) = routing_error {
                    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                    eprintln!("Thencee could not route sign-in callback: {error}");
                    app.dialog()
                        .message("Thencee couldn’t open the window that requested this sign-in. Open the sign-in link again to retry.")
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
            }
        });
}
