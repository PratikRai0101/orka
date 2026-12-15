//! Explicit, app-less native session copies. Only readable turns from the
//! selected Team snapshot become historical messages in a new local session.

use super::{current_checkout, native_destination, open::refusal, pull, Output, Signed};
use crate::{
    config::Link,
    desktop,
    error::{Error, Result},
    git, paths,
};
use orka_sync::{native_session, session_redaction::SessionRedactor};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

const SESSION_COPY: &str = "application/vnd.thencee.session-copy+json";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Copy {
    project_id: String,
    session_id: String,
    revision: u64,
    turns: Vec<Turn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    role: Role,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    User,
    Assistant,
}

#[derive(Clone, Copy)]
enum Provider {
    Codex,
    Claude,
}

impl Provider {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            _ => Err(Error::usage("--native needs codex or claude.")),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }

    fn home_variable(self) -> &'static str {
        match self {
            Self::Codex => "CODEX_HOME",
            Self::Claude => "CLAUDE_CONFIG_DIR",
        }
    }

    fn home(self, home: &Path) -> Result<PathBuf> {
        let provider_home = match self {
            Self::Codex => std::env::var_os(self.home_variable())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex")),
            Self::Claude => crate::layout::claude_home()?,
        };
        if !provider_home.is_absolute()
            || provider_home.parent().is_none()
            || provider_home
                .components()
                .any(|part| part == Component::ParentDir)
        {
            return Err(Error::usage(
                "The assistant's configured home must be an absolute folder.",
            ));
        }
        Ok(provider_home)
    }

    fn destination(self, home: &Path, root: &Path, date: &str, id: Uuid) -> Result<PathBuf> {
        match self {
            Self::Codex => {
                let directory = native_session::codex_directory(home, date)
                    .ok_or("Invalid Codex copy date.")?;
                Ok(directory.join(format!("rollout-{date}-{id}.jsonl")))
            }
            Self::Claude => {
                Ok(native_session::claude_directory(home, root).join(format!("{id}.jsonl")))
            }
        }
    }

    fn resume(self, id: Uuid) -> String {
        match self {
            Self::Codex => format!("codex resume {id}"),
            Self::Claude => format!("claude --resume {id}"),
        }
    }
}

pub fn open(
    session: &str,
    project: Option<&str>,
    link: Option<&Link>,
    provider: &str,
) -> Result<Output> {
    let provider = Provider::parse(provider)?;
    desktop::refuse_writes()?;
    let root = current_checkout()?;
    let checkout = git::checkout_fingerprint(&root)?;
    let mut signed = Signed::load(link.map(|link| link.server.as_str()))?;
    let project = project
        .or_else(|| link.map(|link| link.project_id.as_str()))
        .ok_or("Pass --project <id> or run from a linked Git checkout.")?;
    if Uuid::parse_str(project).is_err() {
        return Err(Error::usage("Choose a valid project ID."));
    }
    let account_before = signed.account.clone();
    let live = signed.refresh()?;
    let account = live["accountId"]
        .as_str()
        .filter(|id| Uuid::parse_str(id).is_ok())
        .ok_or("The service did not identify this sign-in's account.")?;
    if account_before
        .as_deref()
        .is_some_and(|expected| expected != account)
    {
        return Err(Error::sign_in(
            "The service returned a different account for this sign-in.",
        ));
    }
    if let Some(link) = link {
        pull::check_link(link, &signed, account)?;
    }
    // The exposed sync kinds require tool access for sessions. For this text
    // projection, the handoff endpoint checks conversation consent itself.
    if !live["grant"]["projectIds"]
        .as_array()
        .is_some_and(|projects| projects.iter().any(|id| id == project))
    {
        return Err(Error::failed(
            "This thencee sign-in does not include that project.",
        ));
    }

    let reply = signed
        .api
        .send_accept(
            Method::POST,
            "/v2/cli/handoff",
            Some(&json!({"projectId":project,"sessionId":session})),
            Some(SESSION_COPY),
        )
        .map_err(|(_, error)| error)?;
    if !(200..300).contains(&reply.status) {
        return Err(refusal(
            reply.status,
            &reply.body,
            project,
            session,
            &signed.credential.server,
        ));
    }
    if !reply
        .content_type
        .split(';')
        .next()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(SESSION_COPY))
    {
        return Err(Error::failed(
            "This server didn't return a native session copy. Run `thencee open` without `--native` for a Markdown handoff.",
        ));
    }
    let invalid = || Error::failed("The server returned an invalid native session copy.");
    let copy: Copy = serde_json::from_value(reply.body).map_err(|_| invalid())?;
    if copy.project_id != project || copy.session_id != session || copy.revision == 0 {
        return Err(invalid());
    }
    let turns: Vec<_> = copy
        .turns
        .into_iter()
        .filter(|turn| !turn.text.trim().is_empty())
        .map(|turn| {
            let role = match turn.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            (role, SessionRedactor::text(&turn.text))
        })
        .collect();
    if turns.is_empty() {
        return Err(Error::failed(
            "The Team session has no readable conversation to copy.",
        ));
    }

    let id = Uuid::new_v4();
    let (path, provider_home) = save(provider, &root, &checkout, id, &turns)?;
    let resume = provider.resume(id);
    let mut result = json!({"from":"native-session","projectId":project,"sessionId":session,
        "revision":copy.revision,"nativeId":id.to_string(),"provider":provider.name(),
        "path":path,"checkout":root,"resumeCommand":resume});
    let mut text = format!(
        "Saved a new {} session to {}.\nFrom {}, run `{resume}`.\n",
        provider.name(),
        paths::display(&path),
        paths::display(&root)
    );
    let home_variable = provider.home_variable();
    if std::env::var_os(home_variable).is_some() {
        text.push_str(&format!(
            "Keep {home_variable} set to the same folder when resuming.\n"
        ));
        result["providerHomeVariable"] = json!(home_variable);
        result["providerHome"] = json!(provider_home);
    }
    Ok(Output::new(text, result))
}

fn save(
    provider: Provider,
    root: &Path,
    checkout: &str,
    id: Uuid,
    turns: &[(&str, String)],
) -> Result<(PathBuf, PathBuf)> {
    // The app might have been installed or the checkout moved while the
    // transcript was loading. Do not introduce a second native writer.
    desktop::refuse_writes()?;
    if !git::checkout_fingerprint(root).is_ok_and(|identity| identity == checkout) {
        return Err(Error::failed(
            "The checkout moved while preparing the session. Try again from its current location.",
        ));
    }
    let home = paths::home()?;
    let canonical_home = paths::canonical(&home)
        .map_err(|_| Error::failed("Can't locate your home for a native copy."))?;
    let configured = provider.home(&home)?;
    let provider_home = match configured.strip_prefix(&home) {
        Ok(relative) => canonical_home.join(relative),
        Err(_) if cfg!(windows) => {
            return Err(Error::failed(
                "Native session folders on Windows must be inside your user profile.",
            ));
        }
        Err(_) => configured,
    };

    let when = chrono::Utc::now();
    let timestamp = when.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let date = when.format("%Y-%m-%dT%H-%M-%S").to_string();
    let path = provider.destination(&provider_home, root, &date, id)?;
    let failure = |error: std::io::Error| {
        Error::failed(format!(
            "Can't save {}: {}",
            paths::display(&path),
            paths::said(&error)
        ))
    };
    native_destination::save(&path, |file| {
        write_copy(file, provider, root, id, &timestamp, turns)?;
        if !git::checkout_fingerprint(root).is_ok_and(|identity| identity == checkout) {
            return Err(std::io::Error::other("the Git checkout moved"));
        }
        Ok(())
    })
    .map_err(failure)?;
    Ok((path, provider_home))
}

fn write_copy(
    file: &mut std::fs::File,
    provider: Provider,
    root: &Path,
    id: Uuid,
    timestamp: &str,
    turns: &[(&str, String)],
) -> std::io::Result<()> {
    let line = |record: Value, out: &mut std::fs::File| {
        serde_json::to_writer(&mut *out, &record).map_err(std::io::Error::other)?;
        writeln!(out)
    };
    match provider {
        Provider::Codex => {
            line(
                json!({"timestamp":timestamp,"type":"session_meta","payload":{
                    "id":id.to_string(),"timestamp":timestamp,"cwd":root,"originator":"codex_cli_rs",
                    "cli_version":"0.0.0","source":"cli","model_provider":"openai","history_mode":"legacy"
                }}),
                file,
            )?;
            for (role, text) in turns {
                let (kind, event) = if *role == "user" {
                    ("input_text", "user_message")
                } else {
                    ("output_text", "agent_message")
                };
                line(
                    json!({"timestamp":timestamp,"type":"response_item","payload":{
                        "type":"message","role":role,"content":[{"type":kind,"text":text}]
                    }}),
                    file,
                )?;
                line(
                    json!({"timestamp":timestamp,"type":"event_msg","payload":{
                        "type":event,"message":text
                    }}),
                    file,
                )?;
            }
        }
        Provider::Claude => {
            let mut parent = Value::Null;
            for (role, text) in turns {
                let message_id = Uuid::new_v4().to_string();
                let mut message = json!({"role":role,"content":[{"type":"text","text":text}]});
                if *role == "assistant" {
                    message["id"] = json!(format!("msg_{message_id}"));
                    message["type"] = json!("message");
                    message["model"] = json!("<synthetic>");
                    message["stop_reason"] = json!("end_turn");
                    message["stop_sequence"] = Value::Null;
                    message["usage"] = json!({"input_tokens":0,"output_tokens":0});
                }
                line(
                    json!({"parentUuid":parent,"isSidechain":false,"userType":"external",
                        "cwd":root,"sessionId":id.to_string(),"version":"2.0.0","gitBranch":"",
                        "type":role,"uuid":message_id,"timestamp":timestamp,"message":message
                    }),
                    file,
                )?;
                parent = json!(message_id);
            }
        }
    }
    Ok(())
}
