use crate::{
    db::{self, Result},
    sync,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

const PATH: &str = "/v2/inbox";
const DETAILS_QUERY: &str = "details=1&threads=1&agent=1&agentIdentity=1&images=1";
const ASSIGNMENT_DETAILS_QUERY: &str =
    "details=1&threads=1&agent=1&agentIdentity=1&agentAssignment=1&images=1";
const REPLY_QUERY: &str = "agent=1&agentIdentity=1&images=1";
const AGENT_HEADER: &str = "X-Orka-Inbox-Agent";
const SCOPE_CHANGED: &str = "Account or service changed. Reopen Inbox.";
pub(crate) const IMAGE_LIMIT: usize = 768 * 1024;
pub(crate) const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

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

fn message_id(input: &Value, key: &str) -> Result<Uuid> {
    input[key]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| "Choose a message".into())
}

fn list_path(path: &str, query: Option<&str>, input: &Value, filters: &[&str]) -> Result<String> {
    // Build only the query with the URL encoder; the service is selected by check_context.
    let mut url = reqwest::Url::parse("http://localhost").expect("static inbox URL");
    url.set_query(query);
    for &key in filters {
        if let Some(value) = input[key].as_str() {
            if value.len() > 1024 {
                return Err("Invalid inbox filter".into());
            }
            url.query_pairs_mut().append_pair(key, value);
        }
    }
    Ok(match url.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.into(),
    })
}

pub(crate) enum InboxClient<'a> {
    Desktop,
    Connector(Option<&'a str>),
}

impl InboxClient<'_> {
    fn details_query(&self, action: &str, input: &Value) -> &'static str {
        // Assignment-aware writes can manage another connection's assignment on behalf
        // of the account. For the local connector, opt in only to creating assignments.
        if matches!(self, Self::Desktop)
            || matches!(action, "list" | "read")
            || action == "update" && input["action"] == "assign"
        {
            ASSIGNMENT_DETAILS_QUERY
        } else {
            DETAILS_QUERY
        }
    }
}

pub(crate) async fn run(
    action: &str,
    account_id: &str,
    service_origin: &str,
    input: &Value,
    client: InboxClient<'_>,
) -> Result<Value> {
    check_context(account_id, service_origin)?;
    if action == "image" {
        let path = format!(
            "{PATH}/{}/images/{}",
            message_id(input, "messageId")?,
            message_id(input, "imageId")?,
        );
        let result = read_image(account_id, service_origin, &path).await;
        check_context(account_id, service_origin)?;
        return result.map(|image| json!(image));
    }
    let details_query = client.details_query(action, input);
    let source_agent = match client {
        InboxClient::Desktop => None,
        InboxClient::Connector(source_agent) => source_agent,
    };
    let (method, path, body) = match action {
        "list" => (
            "GET",
            list_path(PATH, Some(details_query), input, &["status", "cursor"])?,
            None,
        ),
        "read" => (
            "GET",
            format!("{PATH}/{}?{details_query}", message_id(input, "id")?),
            None,
        ),
        "send" => (
            "POST",
            format!("{PATH}?{DETAILS_QUERY}"),
            Some(input.clone()),
        ),
        "update" => {
            let mut body =
                json!({"action":input["action"],"expectedRevision":input["expectedRevision"]});
            if input["action"] == "assign" {
                body["agentConnectionId"] =
                    json!(message_id(input, "agentConnectionId")?.to_string());
            }
            (
                "POST",
                format!("{PATH}/{}?{details_query}", message_id(input, "id")?),
                Some(body),
            )
        }
        "replies" => (
            "GET",
            list_path(
                &format!("{PATH}/{}/replies", message_id(input, "messageId")?),
                Some(REPLY_QUERY),
                input,
                &["cursor"],
            )?,
            None,
        ),
        "reply" => {
            let mut body = json!({"id":input["id"],"body":input["body"]});
            if let Some(images) = input.get("images") {
                body["images"] = images.clone();
            }
            (
                "POST",
                format!(
                    "{PATH}/{}/replies?{REPLY_QUERY}",
                    message_id(input, "messageId")?
                ),
                Some(body),
            )
        }
        _ => return Err("Unknown inbox action".into()),
    };
    let header = source_agent
        .filter(|_| matches!(action, "send" | "reply"))
        .map(|agent| (AGENT_HEADER, agent));
    let response = sync::api_at_with_header(
        account_id,
        service_origin,
        method,
        &path,
        body.as_ref(),
        header,
    )
    .await;
    check_context(account_id, service_origin)?;
    response
}

async fn read_image(account_id: &str, service_origin: &str, path: &str) -> Result<String> {
    let mut response = sync::request_at(account_id, service_origin, "GET", path)
        .await?
        .send()
        .await
        .map_err(|_| "Could not load inbox image")?;
    if !response.status().is_success() {
        return Err(format!(
            "{}: Inbox image unavailable",
            response.status().as_u16()
        ));
    }
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| IMAGE_TYPES.into_iter().find(|mime| *mime == value))
        .ok_or("Unsupported inbox image")?;
    if response
        .content_length()
        .is_some_and(|n| n > IMAGE_LIMIT as u64)
    {
        return Err("Inbox image is too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not load inbox image")?
    {
        if bytes.len() + chunk.len() > IMAGE_LIMIT {
            return Err("Inbox image is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err("Inbox image is empty".into());
    }
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

#[derive(Serialize)]
pub struct InboxError {
    code: &'static str,
}

fn error_code(action: &str, error: &str) -> &'static str {
    match (action, error.split_once(": ").map(|(code, _)| code)) {
        ("list", Some("404")) => "unsupported",
        (_, Some("401" | "403" | "404")) => "unavailable",
        (_, Some("409")) => "conflict",
        ("send" | "reply", Some("413")) => "images_too_large",
        _ => match error {
            SCOPE_CHANGED
            | "Sync authentication: Account or service changed; sync will restart with its own cache"
            | "Sync authentication: Account changed during refresh" => "scope_changed",
            "Sync authentication: Sign in required"
            | "Sync authentication: Session is invalid"
            | "Sync authentication: Missing sign-in session" => "unavailable",
            _ => "request_failed",
        },
    }
}

#[tauri::command]
pub async fn inbox_command(
    action: String,
    account_id: String,
    service_origin: String,
    input: Value,
) -> std::result::Result<Value, InboxError> {
    run(
        &action,
        &account_id,
        &service_origin,
        &input,
        InboxClient::Desktop,
    )
    .await
    .map_err(|error| InboxError {
        code: match (action.as_str(), input.get("images"), error.split_once(": ")) {
            ("send" | "reply", Some(_), Some(("400", _))) => "invalid_submission",
            _ => error_code(&action, &error),
        },
    })
}

#[cfg(test)]
#[test]
fn connector_assignment_opt_in_does_not_extend_legacy_writes() {
    let connector = InboxClient::Connector(Some("codex"));
    for action in ["list", "read"] {
        assert_eq!(
            connector.details_query(action, &json!({})),
            ASSIGNMENT_DETAILS_QUERY
        );
    }
    assert_eq!(
        connector.details_query("update", &json!({"action":"assign"})),
        ASSIGNMENT_DETAILS_QUERY
    );
    for action in ["claim", "release", "complete"] {
        let input = json!({"action":action});
        assert_eq!(connector.details_query("update", &input), DETAILS_QUERY);
        assert_eq!(
            InboxClient::Desktop.details_query("update", &input),
            ASSIGNMENT_DETAILS_QUERY
        );
    }
}

#[cfg(test)]
#[test]
fn revoked_inbox_access_is_distinct_from_a_transient_failure() {
    for error in [
        "401: Sign in required",
        "403: Inbox message unavailable",
        "Sync authentication: Sign in required",
        "Sync authentication: Session is invalid",
    ] {
        assert_eq!(error_code("read", error), "unavailable");
        assert_eq!(error_code("replies", error), "unavailable");
    }
    for error in [
        "503: Service unavailable",
        "Sync authentication: Session refresh failed: Service unavailable",
    ] {
        assert_eq!(error_code("read", error), "request_failed");
    }
}
