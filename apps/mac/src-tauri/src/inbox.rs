use crate::{
    db::{self, Result},
    sync,
};
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

const PATH: &str = "/v2/inbox";
const DETAILS_QUERY: &str = "details=1";
const SCOPE_CHANGED: &str = "Account or service changed. Reopen Inbox.";

fn check_context(account_id: &str, service_origin: &str) -> Result<()> {
    let db = db::open()?;
    let user = db::get(&db, "user")?;
    let config = db::get(&db, "config")?;
    if account_id.is_empty()
        || service_origin.is_empty()
        || user.as_str() != Some(account_id)
        || config["apiUrl"].as_str() != Some(service_origin)
    {
        return Err(SCOPE_CHANGED.into());
    }
    Ok(())
}

fn message_id(input: &Value) -> Result<Uuid> {
    input["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| "Choose a message".into())
}

fn list_path(input: &Value) -> Result<String> {
    // Build only the query with the URL encoder; the service is selected by check_context.
    let mut url = reqwest::Url::parse("http://localhost/v2/inbox").expect("static inbox URL");
    url.set_query(Some(DETAILS_QUERY));
    for key in ["status", "cursor"] {
        if let Some(value) = input[key].as_str() {
            if value.len() > 1024 {
                return Err("Invalid inbox filter".into());
            }
            url.query_pairs_mut().append_pair(key, value);
        }
    }
    Ok(format!(
        "{PATH}?{}",
        url.query().expect("static inbox query")
    ))
}

pub(crate) async fn run(
    action: &str,
    account_id: &str,
    service_origin: &str,
    input: &Value,
) -> Result<Value> {
    check_context(account_id, service_origin)?;
    let (method, path, body) = match action {
        "list" => ("GET", list_path(input)?, None),
        "read" => (
            "GET",
            format!("{PATH}/{}?{DETAILS_QUERY}", message_id(input)?),
            None,
        ),
        "send" => (
            "POST",
            format!("{PATH}?{DETAILS_QUERY}"),
            Some(input.clone()),
        ),
        "update" => (
            "POST",
            format!("{PATH}/{}?{DETAILS_QUERY}", message_id(input)?),
            Some(json!({"action":input["action"],"expectedRevision":input["expectedRevision"]})),
        ),
        _ => return Err("Unknown inbox action".into()),
    };
    let response = sync::api_at(account_id, service_origin, method, &path, body.as_ref()).await;
    check_context(account_id, service_origin)?;
    response
}

#[derive(Serialize)]
pub struct InboxError {
    code: &'static str,
}

#[tauri::command]
pub async fn inbox_command(
    action: String,
    account_id: String,
    service_origin: String,
    input: Value,
) -> std::result::Result<Value, InboxError> {
    run(&action, &account_id, &service_origin, &input)
        .await
        .map_err(|error| InboxError {
            code: match (
                action.as_str(),
                error.split_once(": ").map(|(code, _)| code),
            ) {
                ("list", Some("404")) => "unsupported",
                (_, Some("404" | "403")) => "unavailable",
                (_, Some("409")) => "conflict",
                _ if error == SCOPE_CHANGED => "scope_changed",
                _ => "request_failed",
            },
        })
}
