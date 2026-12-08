use crate::{
    codex_trust,
    db::{self, Result},
    sync,
};
use serde_json::{json, Value};

pub(crate) const SESSION_FILES_NOTICE: &str = "automaticSessionFilesNotice";

pub(crate) fn automatic_session_files(db: &rusqlite::Connection, supported: bool) -> Result<bool> {
    if !supported {
        return Ok(false);
    }
    if db::get(db, SESSION_FILES_NOTICE)?.is_null() {
        db.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES(?,?)",
            [SESSION_FILES_NOTICE, "\"pending\""],
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(db::get(db, SESSION_FILES_NOTICE)? == "acknowledged")
}

pub(crate) fn memory_newest_edit_wins(db: &rusqlite::Connection) -> Result<bool> {
    Ok(db::get(db, "memoryNewestEditWins")?
        .as_bool()
        .unwrap_or(true))
}

#[tauri::command]
pub async fn settings_command(
    action: String,
    context: Value,
    input: Option<Value>,
) -> Result<Value> {
    let db = db::open()?;
    let owner = db::get(&db, "user")?;
    let service = db::get(&db, "config")?["apiUrl"].clone();
    if context["user"] != owner || context["service"] != service {
        return Err("Account or service changed. Reopen Settings.".into());
    }
    if action == "acknowledge-session-files-notice" {
        if owner.is_null() || service.is_null() {
            return Err("Sign in first.".into());
        }
        if db::get(&db, SESSION_FILES_NOTICE)? == "pending" {
            db::set(&db, SESSION_FILES_NOTICE, &json!("acknowledged"))?;
        }
        return Ok(Value::Null);
    }
    if action == "memory-newest-edit-wins" {
        let enabled = input
            .as_ref()
            .and_then(|value| value["enabled"].as_bool())
            .ok_or("Choose whether to prefer newer memory edits.")?;
        db::set(&db, "memoryNewestEditWins", &json!(enabled))?;
        return Ok(Value::Null);
    }
    if matches!(
        action.as_str(),
        "codex-trust" | "open-codex-source" | "approve-codex-hooks"
    ) {
        drop(db);
        let input = input.unwrap_or_default();
        return tauri::async_runtime::spawn_blocking(move || {
            let db = db::open()?;
            if db::get(&db, "user")? != owner || db::get(&db, "config")?["apiUrl"] != service {
                return Err("Account or service changed. Reopen Settings.".into());
            }
            let project = input["projectId"].as_str().ok_or("Missing project")?;
            if action == "codex-trust" {
                return codex_trust::project_status(&db, project);
            }
            let source = input["sourceId"].as_str().ok_or("Missing source folder")?;
            let token = input["folderToken"]
                .as_str()
                .ok_or("Refresh Codex trust status first")?;
            if action == "open-codex-source" {
                codex_trust::open_in_codex(&db, project, source, token)?;
                return Ok(Value::Null);
            }
            codex_trust::approve_hooks(&db, project, source, token)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    if matches!(
        action.as_str(),
        "cloud-session-preferences" | "set-cloud-session-preferences"
    ) {
        let result = crate::private_cloud::preferences(
            &action,
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            input.as_ref(),
        )
        .await;
        let current = db::open()?;
        if db::get(&current, "user")? != owner || db::get(&current, "config")?["apiUrl"] != service
        {
            return Err("Account or service changed. Reopen Settings.".into());
        }
        return result;
    }
    if matches!(
        action.as_str(),
        "private-cloud-settings" | "set-private-mcp-access" | "save-all-private-cloud"
    ) {
        drop(db);
        return crate::private_cloud::bulk_command(
            &action,
            owner.as_str().ok_or("Sign in first")?,
            service.as_str().ok_or("Choose a service")?,
            input.as_ref(),
        )
        .await;
    }
    let path = match action.as_str() {
        "capabilities" => "/v2/projects/capabilities",
        "devices" => "/v2/devices",
        _ => return Err("Unknown Settings action".into()),
    };
    let mut result =
        sync::api_as(owner.as_str().ok_or("Sign in first")?, "GET", path, None).await?;
    let current = db::open()?;
    if db::get(&current, "user")? != owner || db::get(&current, "config")?["apiUrl"] != service {
        return Err("Account or service changed. Reopen Settings.".into());
    }
    if action == "devices" {
        result = crate::device_metadata::update_devices(&current, &result)?;
    }
    Ok(result)
}
