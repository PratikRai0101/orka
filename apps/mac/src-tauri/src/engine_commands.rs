//! The app's Tauri commands for sync engine functions. The engine doesn't use
//! Tauri, so most commands pass their arguments to the engine function of the
//! same name, and the three that take a webview turn its channel into the
//! engine's completion or progress callback. The renderer calls each by its
//! command name, which `rename` sets for two of them.

use crate::{
    db::Result,
    global_skills::{self, Scan},
    governance,
    handoffs::{self, CreateHandoffError, HandoffSessionSelection},
    host::{Completion, Progress},
    local_resources,
    onboarding::{discovery, run_onboarding_command},
    projects,
    repositories::{run_repository_command, Context},
    resource_commands::run_command,
    settings,
    skill_usage::{self, Usage},
    sources,
    transcript::{self, TranscriptOpen, TranscriptPage},
};
use serde_json::Value;

#[tauri::command]
pub async fn scan_global_skills(project_id: String, source_id: Option<String>) -> Result<Scan> {
    global_skills::scan_global_skills(project_id, source_id).await
}

#[tauri::command]
pub async fn add_global_skill(
    project_id: String,
    skill_id: String,
    source_id: Option<String>,
) -> Result<Value> {
    global_skills::add_global_skill(project_id, skill_id, source_id).await
}

#[tauri::command]
pub async fn add_global_skills(
    project_id: String,
    skill_ids: Vec<String>,
    source_id: Option<String>,
) -> Result<Value> {
    global_skills::add_global_skills(project_id, skill_ids, source_id).await
}

#[tauri::command]
pub async fn governance_command(action: String, input: Value) -> Result<Value> {
    governance::governance_command(action, input).await
}

#[tauri::command]
pub async fn handoff_candidates(
    session_id: String,
    session_snapshot: Option<HandoffSessionSelection>,
    account_id: Option<String>,
    service_origin: Option<String>,
    include_skills: Option<bool>,
) -> Result<Value> {
    handoffs::handoff_candidates(
        session_id,
        session_snapshot,
        account_id,
        service_origin,
        include_skills,
    )
    .await
}

#[tauri::command]
pub async fn create_handoff(input: Value) -> std::result::Result<Value, CreateHandoffError> {
    handoffs::create_handoff(input).await
}

#[tauri::command]
pub async fn list_handoffs(
    account_id: Option<String>,
    service_origin: Option<String>,
) -> Result<Value> {
    handoffs::list_handoffs(account_id, service_origin).await
}

#[tauri::command]
pub async fn revoke_handoff(
    id: String,
    account_id: Option<String>,
    service_origin: Option<String>,
) -> Result<Value> {
    handoffs::revoke_handoff(id, account_id, service_origin).await
}

#[tauri::command]
pub async fn local_resource_catalog(
    project_id: String,
    kind: String,
    account_id: String,
    service_origin: String,
    refresh: Option<bool>,
) -> Result<Value> {
    local_resources::local_resource_catalog(project_id, kind, account_id, service_origin, refresh)
        .await
}

#[tauri::command(rename = "onboarding_command")]
pub async fn onboarding_command_view(
    action: String,
    input: Value,
    context: Option<Value>,
    on_connection_confirmed: Option<tauri::ipc::JavaScriptChannelId>,
    webview: tauri::Webview,
) -> Result<Value> {
    let completion = on_connection_confirmed
        .filter(|_| webview.label() == "main" && action == "batch-sync" && input["retry"] != true)
        .map(|id| -> Completion {
            let channel = id.channel_on::<_, bool>(webview);
            Box::new(move || {
                let _ = channel.send(true);
            })
        });
    run_onboarding_command(action, input, context, completion).await
}

#[tauri::command]
pub async fn project_command(action: String, input: Value) -> Result<Value> {
    projects::project_command(action, input).await
}

#[tauri::command(rename = "repository_command")]
pub async fn repository_command_view(
    action: String,
    input: Value,
    context: Context,
    on_clone_connected: Option<tauri::ipc::JavaScriptChannelId>,
    webview: tauri::Webview,
) -> Result<Value> {
    let completion = on_clone_connected
        .filter(|_| webview.label() == "main" && action == "clone")
        .map(|id| -> Completion {
            let channel = id.channel_on::<_, bool>(webview);
            Box::new(move || {
                let _ = channel.send(true);
            })
        });
    run_repository_command(action, input, context, completion).await
}

#[tauri::command]
pub async fn resource_command(
    action: String,
    input: Value,
    on_progress: Option<tauri::ipc::JavaScriptChannelId>,
    webview: tauri::Webview,
) -> Result<Value> {
    let progress =
        on_progress.map(|id| -> Box<dyn Progress> { Box::new(id.channel_on::<_, Value>(webview)) });
    run_command(action, input, progress).await
}

#[tauri::command]
pub async fn settings_command(
    action: String,
    context: Value,
    input: Option<Value>,
) -> Result<Value> {
    settings::settings_command(action, context, input).await
}

#[tauri::command]
pub async fn project_skill_usage(project_id: String) -> Result<Usage> {
    skill_usage::project_skill_usage(project_id).await
}

#[tauri::command]
pub async fn global_skill_usage(project_id: String) -> Result<Usage> {
    skill_usage::global_skill_usage(project_id).await
}

#[tauri::command]
pub fn start_source_sync(id: String, source_id: String) -> Result<()> {
    sources::start_source_sync(id, source_id)
}

#[tauri::command]
pub fn scan_project_folders(path: String) -> Result<Vec<Value>> {
    sources::scan_project_folders(path)
}

#[tauri::command]
pub async fn discover_projects(
    force: Option<bool>,
    path: Option<String>,
    project_id: Option<String>,
    source_id: Option<String>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        discovery::discover_projects_sync(
            force.unwrap_or(false),
            path.as_deref(),
            project_id.as_deref(),
            source_id.as_deref(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn connect_project_sources(
    id: String,
    paths: Vec<String>,
    source_id: Option<String>,
) -> Result<bool> {
    sources::connect_project_sources(id, paths, source_id).await
}

#[tauri::command]
pub async fn disconnect_project_source(id: String, source_id: String) -> Result<()> {
    sources::disconnect_project_source(id, source_id).await
}

#[tauri::command]
pub async fn open_transcript(
    id: String,
    conflict_id: Option<String>,
    local_original: Option<bool>,
) -> Result<TranscriptOpen> {
    transcript::open_transcript(id, conflict_id, local_original).await
}

#[tauri::command]
pub async fn read_transcript(
    reader_id: String,
    offset: Option<u64>,
    max_bytes: usize,
    before: Option<bool>,
) -> Result<TranscriptPage> {
    transcript::read_transcript(reader_id, offset, max_bytes, before).await
}

#[tauri::command]
pub fn close_transcript(reader_id: String) -> Result<()> {
    transcript::close_transcript(reader_id)
}
