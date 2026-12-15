//! A downloaded skill can carry code. A changed script needs approval before
//! the CLI places it in either assistant's skills directory.

use crate::{
    commands::Output,
    config::Link,
    error::{Error, Result},
    files,
    layout::{Kind, Unit},
    paths,
};
use orka_sync::skill_scripts;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, IsTerminal as _, Write as _},
    path::PathBuf,
};

struct Version {
    name: String,
    id: String,
    fingerprint: String,
    scripts: Vec<String>,
}

fn version(unit: &Unit) -> Option<Version> {
    if unit.kind != Kind::Skill {
        return None;
    }
    let scripts = skill_scripts::manifest(unit.files.iter().filter_map(|file| {
        let relative = file.path.strip_prefix(&unit.path)?.strip_prefix('/')?;
        Some((relative, file.hash.as_str(), file.executable))
    }));
    Version::new(
        &unit.title,
        unit.resource_id.as_deref().unwrap_or_default(),
        &scripts,
    )
}

impl Version {
    fn new(name: &str, id: &str, scripts: &skill_scripts::Manifest<'_>) -> Option<Self> {
        if scripts.is_empty() {
            return None;
        }
        Some(Self {
            name: name.to_owned(),
            id: id.to_owned(),
            fingerprint: skill_scripts::fingerprint(scripts),
            scripts: scripts.keys().map(|path| (*path).to_owned()).collect(),
        })
    }

    fn from_resource(resource: &Value) -> Option<Self> {
        if resource["kind"] != "skill"
            || resource["deleted"] == true
            || resource["access"]["mode"] == "hidden"
        {
            return None;
        }
        let id = resource["resourceId"].as_str()?;
        uuid::Uuid::parse_str(id).ok()?;
        let name = resource["logicalPath"].as_str().unwrap_or("Shared skill");
        Self::new(name, id, &skill_scripts::resource_manifest(resource))
    }
}

fn marker(
    server: &str,
    account: &str,
    project: &str,
    version: &Version,
    state: &str,
) -> Result<PathBuf> {
    Ok(skill_scripts::marker(
        &paths::home()?,
        [server, account, project, &version.id],
        &version.fingerprint,
        state,
    ))
}

fn save(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let home = paths::home()?;
    let directory = path.parent().ok_or("Missing approvals folder.")?;
    files::safe_directory(&home, directory)?;
    paths::write_private(path, bytes)
}

// Checks and claims the prompt in one step even when two checkouts pull the
// same skill at once. Losing the claim only suppresses the prompt.
fn first_prompt(marker: &std::path::Path) -> Result<bool> {
    let folder = marker.parent().ok_or("Missing approvals folder.")?;
    files::safe_directory(&paths::home()?, folder)?;
    paths::private_dir(folder)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(Error::failed(format!(
            "Couldn't record the script prompt: {error}"
        ))),
    }
}

fn prompt_once(server: &str, account: &str, project: &str, version: &Version) -> Result<bool> {
    let approved = marker(server, account, project, version, "approved")?;
    if skill_scripts::approved(&approved) {
        return Ok(true);
    }
    let asked = marker(server, account, project, version, "asked")?;
    if !first_prompt(&asked)? || !confirm(version)? {
        return Ok(false);
    }
    save(&approved, b"yes")?;
    Ok(true)
}

pub fn terminal(json: bool) -> bool {
    !json && io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
}

fn confirm(version: &Version) -> Result<bool> {
    let mut stderr = io::stderr().lock();
    writeln!(
        stderr,
        "Approve scripts in skill “{}” on this machine?",
        super::printable(&version.name)
    )
    .and_then(|()| {
        for path in &version.scripts {
            writeln!(stderr, "  {}", super::printable(path))?;
        }
        write!(stderr, "[y/N] ")?;
        stderr.flush()
    })
    .map_err(|_| Error::failed("Couldn't show the script approval prompt."))?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|_| Error::failed("Couldn't read script approval."))?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

#[derive(Default)]
pub struct Held {
    versions: BTreeMap<String, Version>,
}

impl Held {
    pub fn contains(&self, unit: &Unit) -> bool {
        unit.kind == Kind::Skill && self.versions.contains_key(&unit.title)
    }

    pub fn kept_path(&self, path: &str) -> bool {
        self.versions.keys().any(|name| {
            crate::layout::SKILL_FOLDERS.iter().any(|folder| {
                let skill = format!("{folder}/{name}");
                path == skill || path.starts_with(&format!("{skill}/"))
            })
        })
    }

    pub fn append_to(&self, output: &mut Output) {
        let mut entries = Vec::new();
        for version in self.versions.values() {
            let next = uuid::Uuid::parse_str(&version.id).map(|id| {
                format!("Ask the user to run `thencee approve {id}` in their own terminal in this checkout.")
            }).unwrap_or_else(|_| "This skill has no valid resource ID. Ask the project owner to share it again.".to_owned());
            output.text.push_str(&format!(
                "Held skill “{}”. {next}\n",
                super::printable(&version.name)
            ));
            entries.push(json!({"title":version.name,"resourceId":version.id,"scripts":version.scripts,"next":next}));
        }
        output.json["held"] = json!(entries);
    }
}

pub fn hold(server: &str, account: &str, link: &Link, units: &[Unit], json: bool) -> Result<Held> {
    let mut held = Held::default();
    for unit in units {
        if held.contains(unit) {
            continue;
        }
        let Some(version) = version(unit) else {
            continue;
        };
        if skill_scripts::approved(&marker(
            server,
            account,
            &link.project_id,
            &version,
            "approved",
        )?) {
            continue;
        }
        if terminal(json)
            && uuid::Uuid::parse_str(&version.id).is_ok()
            && prompt_once(server, account, &link.project_id, &version)?
        {
            continue;
        }
        held.versions.insert(version.name.clone(), version);
    }
    Ok(held)
}

/// Prompt only for a script version both Orka and the current, scoped feed
/// identify. If the feed advanced while Orka was running, keep its report held.
pub fn prompt_for_desktop(
    server: &str,
    account: &str,
    project: &str,
    held: &[Value],
    resources: &[Value],
) -> Result<BTreeSet<String>> {
    let held: BTreeMap<_, _> = held
        .iter()
        .filter_map(|skill| {
            Some((
                skill["resourceId"].as_str()?,
                skill["fingerprint"].as_str()?,
            ))
        })
        .collect();
    let mut approved = BTreeSet::new();
    for version in resources.iter().filter_map(Version::from_resource) {
        if held.get(version.id.as_str()) == Some(&version.fingerprint.as_str())
            && prompt_once(server, account, project, &version)?
        {
            approved.insert(version.id);
        }
    }
    Ok(approved)
}

pub fn approve(
    server: &str,
    account: &str,
    project: &str,
    resources: &[serde_json::Value],
    skill: &str,
) -> Result<Output> {
    let mut matches = resources.iter().filter(|resource| {
        resource["kind"] == "skill"
            && resource["deleted"] != true
            && resource["access"]["mode"] != "hidden"
            && (resource["resourceId"] == skill
                || resource["logicalPath"] == skill
                || resource["title"] == skill)
    });
    let resource = matches
        .next()
        .ok_or("Couldn't find that shared skill for this project.")?;
    if matches.next().is_some() {
        return Err(Error::failed(
            "Several shared skills have that name. Use the resource ID from the sync report.",
        ));
    }
    let version =
        Version::from_resource(resource).ok_or("This skill has no scripts that need approval.")?;
    let path = marker(server, account, project, &version, "approved")?;
    let approved = if skill_scripts::approved(&path) || confirm(&version)? {
        save(&path, b"yes")?;
        true
    } else {
        false
    };
    let message = if approved {
        "Approved this version of the scripts. Run `thencee pull` or `thencee sync` to install the skill.\n"
    } else {
        "The scripts are still held.\n"
    };
    Ok(Output::new(
        message,
        json!({"id":version.id,"approved":approved}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Target;

    #[test]
    fn approval_tracks_scripts_across_both_skill_copies_and_ignores_prose() {
        let unit = |path: &str, docs: &str, script: &str| Unit {
            kind: Kind::Skill,
            resource_id: Some("id".into()),
            title: "skill".into(),
            path: path.into(),
            folder: true,
            review: false,
            files: vec![
                Target {
                    path: format!("{path}/SKILL.md"),
                    hash: docs.into(),
                    executable: false,
                },
                Target {
                    path: format!("{path}/test.py"),
                    hash: script.into(),
                    executable: false,
                },
            ],
        };
        let before = version(&unit(".agents/skills/skill", "before", "script")).unwrap();
        let prose = version(&unit(".claude/skills/skill", "after", "script")).unwrap();
        let changed = version(&unit(".claude/skills/skill", "after", "different script")).unwrap();
        assert_eq!(before.scripts, ["test.py"]);
        assert_eq!(before.fingerprint, prose.fingerprint);
        assert_ne!(before.fingerprint, changed.fingerprint);
        let manifest = skill_scripts::manifest([
            ("scripts/readme.md", "a", false),
            ("command.txt", "b", true),
            ("SKILL.md", "c", false),
        ]);
        assert_eq!(
            manifest.keys().copied().collect::<Vec<_>>(),
            ["command.txt", "scripts/readme.md"]
        );
    }
}
