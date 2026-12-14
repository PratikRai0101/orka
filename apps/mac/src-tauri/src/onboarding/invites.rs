//! The Invite team step: who is invited, sending to several people and
//! projects at once, and one link for the chosen projects.
use super::Result;
use crate::{db, sync};
use serde_json::{json, Value};

/// What a service that predates batch invites accepts in one action.
const FALLBACK_EMAILS: usize = 20;

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn account() -> Result<(String, String)> {
    let store = db::open()?;
    let owner = db::get(&store, "user")?
        .as_str()
        .ok_or("Sign in required")?
        .to_owned();
    let origin = db::get(&store, "config")?["apiUrl"]
        .as_str()
        .ok_or("Configure the service")?
        .to_owned();
    Ok((owner, origin))
}

async fn capability(origin: &str) -> Value {
    crate::host::get()
        .capabilities(origin.to_owned())
        .await
        .map(|instance| instance["invites"].clone())
        .unwrap_or(Value::Null)
}

/// Whether this service sends email and takes several projects at once, and
/// who is already invited to the given projects. A service without batch
/// invites has no list to read, so the list starts empty there.
pub(super) async fn status(input: &Value) -> Result<Value> {
    let (_, origin) = account()?;
    let invites = capability(&origin).await;
    let batch = invites["batch"] == 1;
    let projects = strings(&input["projectIds"]);
    let invited = if batch && !projects.is_empty() {
        sync::api(
            "GET",
            &format!("/v2/invites/sent?projectIds={}", projects.join(",")),
            None,
        )
        .await
        .ok()
        .and_then(|sent| sent["invites"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|invite| invite["status"] != "failed")
        .map(|invite| json!({"email": invite["email"], "projectIds": invite["projectIds"]}))
        .collect()
    } else {
        Vec::new()
    };
    Ok(json!({"email": invites["email"] == true, "batch": batch, "invited": invited}))
}

/// Sends every email to every project. The answer sorts each address into
/// sent, refused (with why) or failed; a refusal means nothing was sent.
pub(super) async fn send(input: &Value) -> Result<Value> {
    let (owner, origin) = account()?;
    let emails = strings(&input["emails"]);
    let projects = strings(&input["projectIds"]);
    if emails.is_empty() || projects.is_empty() {
        return Err("Choose a project and at least one email".into());
    }
    let invites = capability(&origin).await;
    if invites["batch"] != 1 {
        return single(&emails, &projects).await;
    }
    if invites["maxProjects"]
        .as_u64()
        .is_some_and(|most| projects.len() as u64 > most)
    {
        return Err("Too many projects for one invite".into());
    }
    let most = invites["maxEmails"]
        .as_u64()
        .map_or(FALLBACK_EMAILS, |most| most.max(1) as usize);
    let (mut sent, mut failed) = (Vec::new(), Vec::new());
    for group in emails.chunks(most) {
        let body = json!({"projectIds": projects, "emails": group});
        let answer = sync::send_json_bytes_at(
            &owner,
            &origin,
            "POST",
            "/v2/invites/batch",
            body.to_string().into_bytes(),
        )
        .await;
        match answer {
            sync::Sent::Response(200, answer) => {
                for invite in answer["invites"].as_array().into_iter().flatten() {
                    let email = invite["email"].as_str().unwrap_or_default();
                    // The service lowercases; give back the address as typed.
                    let typed = group
                        .iter()
                        .find(|typed| typed.eq_ignore_ascii_case(email))
                        .cloned()
                        .unwrap_or_else(|| email.to_owned());
                    if invite["status"] == "sent" {
                        sent.push(typed);
                    } else {
                        failed.push(typed);
                    }
                }
            }
            sync::Sent::Response(422, answer) if answer["code"] == "invite_recipients_refused" => {
                let mut problems = Vec::new();
                for refused in answer["recipients"].as_array().into_iter().flatten() {
                    let email = refused["email"].as_str().unwrap_or_default();
                    let typed = group
                        .iter()
                        .find(|typed| typed.trim().eq_ignore_ascii_case(email))
                        .cloned()
                        .unwrap_or_else(|| email.to_owned());
                    match refused["reason"].as_str() {
                        Some("invalid") => {
                            problems.push(json!({"email": typed, "reason": "invalid"}))
                        }
                        Some("already_member" | "already_invited") => {
                            problems.push(json!({"email": typed, "reason": "invited"}))
                        }
                        // Sent less than a minute ago: it can be tried again shortly.
                        _ => failed.push(typed),
                    }
                }
                if problems.is_empty() {
                    failed.extend(
                        group
                            .iter()
                            .filter(|email| !failed.contains(email))
                            .cloned()
                            .collect::<Vec<_>>(),
                    );
                    continue;
                }
                return Ok(json!({"sent": sent, "problems": problems, "failed": failed}));
            }
            _ if sent.is_empty() && failed.is_empty() => {
                return Err("The invites could not be sent".into())
            }
            _ => failed.extend(group.iter().cloned()),
        }
    }
    Ok(json!({"sent": sent, "problems": [], "failed": failed}))
}

/// A service without batch invites takes one email and one project at a time.
async fn single(emails: &[String], projects: &[String]) -> Result<Value> {
    let (mut sent, mut failed) = (Vec::new(), Vec::new());
    for email in emails {
        let mut delivered = true;
        for project in projects {
            let answer = sync::api(
                "POST",
                "/v2/invites",
                Some(&json!({"projectId": project, "email": email.trim().to_lowercase()})),
            )
            .await;
            delivered &= answer.is_ok_and(|answer| answer["sent"] == true);
        }
        if delivered {
            sent.push(email.clone());
        } else {
            failed.push(email.clone());
        }
    }
    if sent.is_empty() {
        return Err("The invites could not be sent".into());
    }
    Ok(json!({"sent": sent, "problems": [], "failed": failed}))
}

/// One link for the chosen projects. A service without batch invites makes a
/// link for one project only.
pub(super) async fn link(input: &Value) -> Result<Value> {
    let (_, origin) = account()?;
    let projects = strings(&input["projectIds"]);
    let made = if capability(&origin).await["batch"] == 1 {
        sync::api(
            "POST",
            "/v2/invites/link",
            Some(&json!({"projectIds": projects})),
        )
        .await?
    } else {
        let [project] = projects.as_slice() else {
            return Err("This service makes a link for one project at a time".into());
        };
        sync::api("POST", "/v2/invites", Some(&json!({"projectId": project}))).await?
    };
    let url = match (made["url"].as_str(), made["token"].as_str()) {
        (Some(url), _) => url.to_owned(),
        (None, Some(token)) => format!("{}/join/{token}", origin.trim_end_matches('/')),
        _ => return Err("The service returned no invite link".into()),
    };
    Ok(json!({"url": url}))
}
