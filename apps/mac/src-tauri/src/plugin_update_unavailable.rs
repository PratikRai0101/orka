use crate::{db::Result, session_launcher::Tool};
use serde_json::{json, Value};

const UNAVAILABLE: &str = "Plugin installation is unavailable on this platform.";

#[tauri::command]
pub async fn plugin_update_status() -> Result<Value> {
    Ok(json!({
        "bundledVersion": "",
        "hosts": [
            { "host": Tool::Codex, "status": "unavailable", "installedVersion": null },
            { "host": Tool::Claude, "status": "unavailable", "installedVersion": null },
            { "host": Tool::OpenCode, "status": "unavailable", "installedVersion": null },
            { "host": Tool::Pi, "status": "unavailable", "installedVersion": null },
            { "host": Tool::Antigravity, "status": "unavailable", "installedVersion": null }
        ],
    }))
}

#[tauri::command]
pub async fn update_orka_plugins() -> Result<Value> {
    Err(UNAVAILABLE.into())
}

#[tauri::command]
pub async fn install_orka_plugin(_host: Tool) -> Result<Value> {
    Err(UNAVAILABLE.into())
}

#[tauri::command]
pub async fn remove_orka_plugin(_host: Tool) -> Result<Value> {
    Err(UNAVAILABLE.into())
}

#[tauri::command]
pub async fn dismiss_assistant_sign_out(_host: Tool) -> Result<()> {
    Err(UNAVAILABLE.into())
}

/// Orka sets up no assistant here, so a change of account or service has
/// nothing to move or sign out, and no service's connectors are ever read.
pub(crate) enum Transports {}

pub(crate) async fn advertised_by(_origin: &str) -> Option<Transports> {
    None
}

#[derive(Default)]
pub(crate) struct Moved;

pub(crate) fn move_assistants(_next: &Transports) -> Moved {
    Moved
}

pub(crate) fn account_changed(_moved: Moved, _account_left: bool) {}

/// No change of account or service leaves an assistant to the person here.
pub(crate) fn sign_out_notice() -> Option<(String, Vec<Tool>)> {
    None
}

pub(crate) fn sign_out_notice_shown(_id: &str) -> Result<()> {
    Ok(())
}

pub(crate) fn assistants_set_up() -> bool {
    false
}
