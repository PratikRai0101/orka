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
