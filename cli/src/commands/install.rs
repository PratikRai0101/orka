//! `thencee install` and `thencee uninstall`: the pinned copy in
//! `~/.thencee/bin` that prompt hooks and background sync run.

use super::{daemon, Output};
use crate::{
    desktop,
    error::{Error, Result},
    hooks, paths,
    pin::{self, Change},
};
use serde_json::{json, Value};
use std::cmp::Ordering;

pub fn install(force: bool) -> Result<Output> {
    let pinned = pin::install(force)?;
    let version = &pinned.record.thencee.version;
    let running = pin::version();
    let path = paths::display(&pinned.binary);
    if pinned.damaged {
        return Err(Error::failed(pinned.damage()));
    }
    let mut lines = vec![match (pinned.change, &pinned.previous) {
        (Some(Change::Repaired), None) => format!(
            "Pinned thencee {version} at {path}, in place of a copy with no record of its version."
        ),
        (Some(Change::Repaired), _) => format!("Repaired the pinned thencee {version} at {path}."),
        (Some(_), Some(previous)) if previous != version => {
            format!("Pinned thencee {version} at {path}, in place of {previous}.")
        }
        (Some(_), _) => format!("Pinned thencee {version} at {path}."),
        (None, _) if pin::compare(&running, version) == Some(Ordering::Less) => format!(
            "thencee {version}, which is newer than this {running}, stays pinned at {path}. Use --force to pin {running}."
        ),
        (None, _) => format!("thencee {version} is pinned at {path}."),
    }];
    if let (Some(_), Some(engine)) = (pinned.engine_change, &pinned.record.engine) {
        lines.push(format!(
            "Pinned the engine from thencee {} beside it.",
            engine.version
        ));
    }

    // Hooks and background sync that an earlier thencee set up run npm's
    // copy, which npm can move or remove. They move to the pinned one,
    // unless the app keeps this machine in sync: then they don't run.
    let mut failed = false;
    let mut moved_hooks = Vec::new();
    let background = if let Err(error) = desktop::refuse_writes() {
        lines.push(format!(
            "Prompt hooks and background sync stay as they are. {}",
            error.message
        ));
        json!("desktop")
    } else {
        match hooks::retarget(&pinned.binary) {
            Ok(hooks) => {
                for moved in hooks {
                    let checkout = paths::display(&moved.root);
                    let provider = moved.provider.name();
                    match &moved.error {
                        None => lines.push(format!(
                            "The {provider} prompt hook in {checkout} now runs it."
                        )),
                        Some(error) => {
                            failed = true;
                            lines.push(format!(
                                "Couldn't move the {provider} prompt hook in {checkout}: {error}"
                            ));
                        }
                    }
                    moved_hooks
                        .push(json!({"checkout":checkout,"provider":provider,"error":moved.error}));
                }
            }
            Err(error) => {
                failed = true;
                lines.push(format!(
                    "Couldn't look for prompt hooks to move: {}",
                    error.message
                ));
            }
        }
        match daemon::retarget(&pinned) {
            Ok(daemon::Retarget::NotInstalled) => json!("not_installed"),
            Ok(daemon::Retarget::Current) => json!("current"),
            Ok(daemon::Retarget::Moved) => {
                lines.push("Background sync now runs it.".into());
                json!("moved")
            }
            Ok(daemon::Retarget::NeedsEngine) => {
                lines.push(
                    "Background sync runs the engine, which isn't pinned, so it stays as it is. Run thencee-full install to move it."
                        .into(),
                );
                json!("needs_engine")
            }
            Ok(daemon::Retarget::Inactive) => {
                lines.push(
                    "Background sync is turned off in its scheduler, so it stays as it is. thencee daemon enable turns it on with the pinned copy."
                        .into(),
                );
                json!("inactive")
            }
            Err(error) => {
                failed = true;
                lines.push(format!("Couldn't move background sync: {}", error.message));
                json!({"error":error.message})
            }
        }
    };
    const AGAIN: &str =
        "Some prompt hooks or background sync couldn't move to the pinned copy. Run thencee install again.";
    if failed {
        lines.push(AGAIN.into());
    }
    let output = finish(
        lines,
        json!({
            "path":path,
            "version":version,
            "previous":pinned.previous,
            "change":pinned.change.map(Change::key),
            "engine":pinned.record.engine.as_ref().map(|engine| &engine.version),
            "engineChange":pinned.engine_change.map(Change::key),
            "hooks":moved_hooks,
            "daemon":background,
        }),
    );
    Ok(if failed {
        output.failing(Error::failed(AGAIN))
    } else {
        output
    })
}

/// Removes background sync and prompt hooks that run the pinned copy, then
/// the copy. While any of them stays, so does the copy.
pub fn uninstall() -> Result<Output> {
    let binary = pin::own_binary()?;
    let hooks = hooks::running(&binary)?;
    let mut lines = Vec::new();
    let mut failed = false;
    let background = match daemon::remove_if_runs(&binary) {
        Ok(removed) => {
            if removed {
                lines.push("Removed background sync, which ran the pinned copy.".into());
            }
            json!(removed)
        }
        Err(error) => {
            failed = true;
            lines.push(format!(
                "Couldn't remove background sync, which runs the pinned copy: {}",
                error.message
            ));
            json!({"error":error.message})
        }
    };
    let mut removed_hooks = Vec::new();
    for (root, provider) in hooks {
        let checkout = paths::display(&root);
        let name = provider.name();
        let error = hooks::remove(&root, provider)
            .err()
            .map(|error| error.message);
        match &error {
            None => lines.push(format!(
                "Removed the {name} prompt hook in {checkout}, which ran the pinned copy."
            )),
            Some(error) => {
                failed = true;
                lines.push(format!(
                    "Couldn't remove the {name} prompt hook in {checkout}: {error}"
                ));
            }
        }
        removed_hooks.push(json!({"checkout":checkout,"provider":name,"error":error}));
    }
    let mut json = json!({"daemon":background,"hooks":removed_hooks});
    if failed {
        lines.push(
            "The pinned copy stays while these run it. Run thencee uninstall again to finish."
                .into(),
        );
        return Ok(finish(lines, json).failing(Error::failed(
            "Some prompt hooks or background sync that run the pinned copy couldn't be removed.",
        )));
    }

    let removed = pin::remove()?;
    let folder = paths::display(&removed.folder);
    lines.push(match (removed.found, removed.folder_removed) {
        (true, true) => format!("Removed the pinned thencee and {folder}."),
        (true, false) => format!(
            "Removed the pinned thencee from {folder}, which holds other files, so it stays."
        ),
        (false, _) => format!("Nothing is pinned in {folder}."),
    });
    for file in &removed.left {
        lines.push(format!(
            "{} is running, so it stays. Remove it once it stops.",
            paths::display(file)
        ));
    }
    json["removed"] = json!(removed.found);
    json["folder"] = json!(folder);
    json["folderRemoved"] = json!(removed.folder_removed);
    json["left"] = json!(removed
        .left
        .iter()
        .map(|file| paths::display(file))
        .collect::<Vec<_>>());
    Ok(finish(lines, json))
}

fn finish(lines: Vec<String>, json: Value) -> Output {
    let mut text = lines.join("\n");
    text.push('\n');
    Output::new(text, json)
}
