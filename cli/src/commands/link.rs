use super::{
    current_checkout, engine, now, one_line, project_named, project_summary, projects, Output,
    Signed,
};
use crate::config::{self, CheckoutBinding, Link};
use crate::desktop;
use crate::error::{Error, Result};
use crate::git;
use crate::paths::display;
use crate::sources;
use serde_json::{json, Value};

pub fn link(project: Option<String>) -> Result<Output> {
    desktop::refuse_writes()?;
    let root = current_checkout()?;
    let checkout = crate::apply::hold_for_link(&root)?;
    desktop::refuse_writes()?;
    let mut signed = Signed::load(
        config::link_for(&root)?
            .as_ref()
            .map(|link| link.server.as_str()),
    )?;
    let account = signed.account()?;
    let available = projects(&signed.api)?;
    let remotes = git::remotes(&root);
    let chosen = match &project {
        Some(id) => available
            .iter()
            .find(|candidate| candidate["id"] == id.as_str())
            .ok_or_else(|| {
                Error::failed(format!(
                    "{} isn't available to this sign-in.{}",
                    project_named(id),
                    choices(&available)
                ))
            })?,
        None => {
            let matches: Vec<&Value> = available
                .iter()
                .filter(|candidate| {
                    sources::matches_checkout(candidate, remotes.primary.as_deref(), &remotes.keys)
                })
                .collect();
            match matches.as_slice() {
                [only] => *only,
                [] if remotes.keys.as_ref().is_ok_and(Vec::is_empty) => {
                    return Err(Error::failed(format!(
                        "This checkout has no Git remote, so thencee can't tell which project it belongs to.{}",
                        choices(&available)
                    )))
                }
                [] => {
                    return Err(Error::failed(format!(
                        "No project available to this sign-in matches this checkout's Git remote.{}",
                        choices(&available)
                    )))
                }
                several => {
                    return Err(Error::failed(format!(
                        "Several projects match this checkout. Run `thencee link --project <id>` with one of:\n{}",
                        list(several.iter().copied())
                    )))
                }
            }
        }
    };
    let matched = if project.is_some() {
        sources::matching_source_or_mismatch(chosen, &root, &remotes.keys)?
    } else {
        sources::SourceMatch {
            source: sources::matching_source(chosen, &root, &remotes.keys)?,
            remote_mismatch: false,
        }
    };
    let source = matched.source;
    let checkout_binding = git::checkout_fingerprint(&root)
        .ok()
        .filter(|_| remotes.keys.is_ok())
        .map(|fingerprint| CheckoutBinding {
            fingerprint,
            primary_remote: remotes.primary,
        });
    let link = Link {
        root: root.to_string_lossy().into_owned(),
        server: signed.credential.server.clone(),
        account_id: account,
        project_id: chosen["id"].as_str().ok_or("Invalid project")?.to_owned(),
        project_name: chosen["name"]
            .as_str()
            .unwrap_or("Untitled project")
            .to_owned(),
        source_id: source.and_then(|source| source["id"].as_str().map(str::to_owned)),
        source_name: source.and_then(|source| source["name"].as_str().map(str::to_owned)),
        checkout_binding,
        remote_mismatch: matched.remote_mismatch,
        linked_at: now(),
    };
    let managed = engine::guard_relink(&root, &link, checkout.has_record_lock)?;
    config::save_link(link.clone())?;
    let repository = link
        .source_name
        .as_deref()
        .map(|name| format!(" (repository “{}”)", one_line(name)))
        .unwrap_or_default();
    let no_remotes = remotes.keys.as_ref().is_ok_and(Vec::is_empty);
    let mismatch_warning = if link.remote_mismatch {
        let source_label = one_line(link.source_name.as_deref().unwrap_or("this source"));
        let project_label = one_line(&link.project_name);
        if no_remotes {
            format!(
                "Warning: this checkout has no Git remote to match the repository saved for {source_label} in {project_label}.\n"
            )
        } else {
            format!(
                "Warning: this checkout's Git remote doesn't match the repository saved for {source_label} in {project_label}.\n"
            )
        }
    } else {
        String::new()
    };
    let background = if link.checkout_binding.is_some() {
        ""
    } else {
        "Git could not verify this checkout for background sync. Check its Git setup, then run `thencee link` again.\n"
    };
    let command = if managed {
        "thencee sync --engine"
    } else {
        "thencee pull"
    };
    Ok(Output::new(
        format!(
            "{mismatch_warning}Linked {} to {}{repository}.\nRun `{command}` to write its shared items here.\n{background}",
            display(&root),
            one_line(&link.project_name)
        ),
        json!({"link":link,"project":project_summary(chosen),"remoteMismatch":link.remote_mismatch}),
    ))
}

fn list<'a>(projects: impl Iterator<Item = &'a Value>) -> String {
    projects
        .map(|project| {
            format!(
                "  {}  {}",
                project["id"].as_str().unwrap_or_default(),
                one_line(project["name"].as_str().unwrap_or("Untitled project"))
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn choices(available: &[Value]) -> String {
    if available.is_empty() {
        " This sign-in has no projects; reconnect Hosted MCP with access to one, then sign in again."
            .into()
    } else {
        format!(
            " Run `thencee link --project <id>` with one of:\n{}",
            list(available.iter())
        )
    }
}
