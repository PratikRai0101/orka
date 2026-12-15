use super::{current_checkout, linked_here, pull, Output, Signed};
use crate::{
    approvals,
    error::{Error, Result},
    snapshot,
};
use uuid::Uuid;

pub fn approve(skill: &str, project: Option<&str>, json: bool) -> Result<Output> {
    if !approvals::terminal(json) {
        return Err(Error::usage(
            "Run `thencee approve <skill>` in your own interactive terminal.",
        ));
    }
    let mut signed = Signed::load(linked_here()?.as_deref())?;
    let link = if project.is_none() {
        Some(pull::need_link(&current_checkout()?)?)
    } else {
        None
    };
    let project = project
        .or_else(|| link.as_ref().map(|link| link.project_id.as_str()))
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| Error::usage("Choose a valid project ID for this skill."))?
        .to_string();
    let live = signed.refresh()?;
    let account = live["accountId"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or("The sign-in did not identify an account.")?
        .to_string();
    if let Some(link) = link.as_ref() {
        pull::check_link(link, &signed, &account)?;
    }
    if !live["grant"]["projectIds"]
        .as_array()
        .is_some_and(|projects| projects.iter().any(|id| id == &project))
    {
        return Err(Error::failed(
            "The current sign-in does not grant access to this project.",
        ));
    }
    let snapshot = snapshot::fetch(&signed.api, &project, signed.saved_session())?;
    approvals::approve(
        &signed.api.server,
        &account,
        &project,
        &snapshot.resources,
        skill,
    )
}
