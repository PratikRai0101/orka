//! Where pulled items go in a checkout. Each rule mirrors the desktop app's
//! layout (`sync::project_memory`, `sync::materialize_install`,
//! `plans::destination`, `indexer::source_memory_index`) with `.orka/`
//! renamed to `.thencee/`.

use crate::error::{Error, Result};
use crate::files::{is_env_path, is_os_metadata, safe_relative};
use crate::memory;
use crate::paths;
use crate::resources::{plan_unknown_source, validate_plan_manifest};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub const INSTRUCTION_NAMES: [&str; 3] = ["AGENTS.md", "AGENTS.override.md", "CLAUDE.md"];
pub const SKILL_FOLDERS: [&str; 2] = [".agents/skills", ".claude/skills"];
pub const INCOMING_SKILLS: &str = ".thencee/incoming/skills";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Memory,
    Instruction,
    Skill,
    Plan,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Memory => "Memory",
            Kind::Instruction => "Instructions",
            Kind::Skill => "Skills",
            Kind::Plan => "Plans",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Kind::Memory => "memory",
            Kind::Instruction => "instructions",
            Kind::Skill => "skills",
            Kind::Plan => "plans",
        }
    }
}

/// One file to write, by its path relative to the checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub hash: String,
    pub executable: bool,
}

/// Files written and kept together: one file, or one copy of a skill folder.
#[derive(Clone, Debug)]
pub struct Unit {
    pub kind: Kind,
    pub resource_id: Option<String>,
    pub title: String,
    /// The file, or the folder for a skill copy, relative to the checkout.
    pub path: String,
    pub folder: bool,
    pub files: Vec<Target>,
    /// Stage the incoming version and never write the destination, as the app
    /// does for instruction files in a governed project until someone reviews them.
    pub review: bool,
}

impl Unit {
    /// Where a version the CLI couldn't write goes: next to the file, or for a
    /// skill folder, inside `.thencee/incoming/skills/` so tools don't load it.
    pub fn incoming(&self) -> String {
        if self.folder {
            let name = self.path.rsplit('/').next().unwrap_or_default();
            format!("{INCOMING_SKILLS}/{name}")
        } else {
            format!("{}.incoming", self.path)
        }
    }

    pub fn incoming_files(&self) -> Vec<Target> {
        let incoming = self.incoming();
        self.files
            .iter()
            .map(|file| Target {
                path: if self.folder {
                    format!("{incoming}{}", &file.path[self.path.len()..])
                } else {
                    incoming.clone()
                },
                ..file.clone()
            })
            .collect()
    }
}

/// Where a file staged at `path` goes when you take its copy, with the
/// place it goes in: `X` for `X.incoming`, and for a file of a skill's copy
/// in `INCOMING_SKILLS`, the same file in each skill folder of its name.
pub fn taken_places(path: &str) -> Vec<(String, String)> {
    match path
        .strip_prefix(&format!("{INCOMING_SKILLS}/"))
        .and_then(|rest| rest.split_once('/'))
    {
        Some((name, file)) => SKILL_FOLDERS
            .iter()
            .map(|folder| {
                (
                    format!("{folder}/{name}"),
                    format!("{folder}/{name}/{file}"),
                )
            })
            .collect(),
        None => path
            .strip_suffix(".incoming")
            .map(|place| (place.to_owned(), place.to_owned()))
            .into_iter()
            .collect(),
    }
}

/// An item the CLI won't write, with the reason.
#[derive(Clone, Debug)]
pub struct Skipped {
    pub resource_id: String,
    pub title: String,
    pub reason: String,
}

pub struct Plan {
    pub units: Vec<Unit>,
    pub skipped: Vec<Skipped>,
}

/// Turns the project's current items into units for one checkout and source.
pub fn plan(root: &Path, resources: &[Value], source_id: &Value, governed: bool) -> Plan {
    let mut plan = Plan {
        units: Vec::new(),
        skipped: Vec::new(),
    };
    let mut claimed = BTreeSet::new();
    let mut add = |plan: &mut Plan, resource: &Value, result: Result<Vec<Unit>>| {
        let units = result.and_then(|units| {
            if units.iter().any(|unit| claimed.contains(&unit.path)) {
                return Err(Error::failed("Another shared item uses the same path"));
            }
            Ok(units)
        });
        match units {
            Ok(units) => {
                claimed.extend(units.iter().map(|unit| unit.path.clone()));
                plan.units.extend(units);
            }
            Err(error) => plan.skipped.push(Skipped {
                resource_id: resource["resourceId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                title: title(resource),
                reason: error.message,
            }),
        }
    };
    for resource in memory::stored(resources, source_id, governed) {
        add(
            &mut plan,
            resource,
            memory_unit(resource, governed).map(|unit| vec![unit]),
        );
    }
    let current = resources.iter().filter(|r| {
        r["deleted"] == false && &r["sourceId"] == source_id && r["access"]["mode"] != "hidden"
    });
    for resource in current {
        let result = match resource["kind"].as_str() {
            Some("memory") if is_instruction(resource) => {
                instruction_unit(resource, governed).map(|unit| vec![unit])
            }
            Some("skill") => skill_units(resource),
            // Mirrors `sync::materialize_install`, which leaves such a plan
            // alone without an error.
            Some("plan") if plan_unknown_source(resource) => continue,
            Some("plan") => plan_unit(root, resource).map(|unit| vec![unit]),
            _ => continue,
        };
        add(&mut plan, resource, result);
    }
    plan
}

fn title(resource: &Value) -> String {
    resource["title"]
        .as_str()
        .or(resource["logicalPath"].as_str())
        .unwrap_or("Untitled")
        .to_owned()
}

fn single(resource: &Value) -> Result<&Value> {
    match resource["files"].as_array().map(Vec::as_slice) {
        Some([file]) if file["hash"].is_string() => Ok(file),
        _ => Err(Error::failed("The shared item has no single file")),
    }
}

fn target(path: String, file: &Value) -> Result<Target> {
    let hash = file["hash"].as_str().ok_or("Missing hash")?;
    Ok(Target {
        path,
        hash: hash.to_owned(),
        executable: file["executable"] == true,
    })
}

fn memory_unit(resource: &Value, governed: bool) -> Result<Unit> {
    let path = memory::target(resource, governed)?;
    Ok(Unit {
        kind: Kind::Memory,
        resource_id: resource["resourceId"].as_str().map(str::to_owned),
        title: title(resource),
        files: vec![target(path.clone(), single(resource)?)?],
        path,
        folder: false,
        review: false,
    })
}

fn is_instruction(resource: &Value) -> bool {
    resource["source"] == "shared"
        && resource["logicalPath"]
            .as_str()
            .is_some_and(|path| path.starts_with("instructions/"))
}

/// Mirrors the `shared` branch of `sync::project_memory`: an instruction file
/// goes to its place in the checkout. A governed project reviews it first.
fn instruction_unit(resource: &Value, governed: bool) -> Result<Unit> {
    let relative = resource["logicalPath"]
        .as_str()
        .and_then(|path| path.strip_prefix("instructions/"))
        .ok_or("Invalid instruction path")?;
    let path = safe_relative(relative)?;
    if !memory::instruction_path(&path)
        || !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| INSTRUCTION_NAMES.contains(&name))
    {
        return Err(Error::failed("Invalid instruction path"));
    }
    Ok(Unit {
        kind: Kind::Instruction,
        resource_id: resource["resourceId"].as_str().map(str::to_owned),
        title: title(resource),
        files: vec![target(relative.to_owned(), single(resource)?)?],
        path: relative.to_owned(),
        folder: false,
        review: governed,
    })
}

/// Mirrors the skill branch of `sync::materialize_install`: the whole package
/// in both `.agents/skills/<name>` and `.claude/skills/<name>`, but for any
/// operating-system metadata that the revision still holds.
fn skill_units(resource: &Value) -> Result<Vec<Unit>> {
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing skill path")?;
    let name = safe_relative(logical)?;
    if name.components().count() != 1 || logical.starts_with('.') {
        return Err(Error::failed("Skill must have a single folder name"));
    }
    let files = resource["files"].as_array().ok_or("Missing files")?;
    if files
        .iter()
        .any(|file| file["path"].as_str().is_some_and(is_env_path))
    {
        return Err(Error::failed(crate::files::ENV_FILE_ERROR));
    }
    if !files.iter().any(|file| file["path"] == "SKILL.md") {
        return Err(Error::failed("Skill is missing SKILL.md"));
    }
    SKILL_FOLDERS
        .iter()
        .map(|folder| {
            let path = format!("{folder}/{logical}");
            let targets = files
                .iter()
                .filter(|file| !file["path"].as_str().is_some_and(is_os_metadata))
                .map(|file| {
                    let relative = file["path"].as_str().ok_or("Missing file path")?;
                    safe_relative(relative)?;
                    target(format!("{path}/{relative}"), file)
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Unit {
                kind: Kind::Skill,
                resource_id: resource["resourceId"].as_str().map(str::to_owned),
                title: logical.to_owned(),
                path,
                folder: true,
                files: targets,
                review: false,
            })
        })
        .collect()
}

fn plan_unit(root: &Path, resource: &Value) -> Result<Unit> {
    validate_plan_manifest(resource)?;
    let path = plan_destination(root, resource)?;
    Ok(Unit {
        kind: Kind::Plan,
        resource_id: resource["resourceId"].as_str().map(str::to_owned),
        title: title(resource),
        files: vec![target(path.clone(), single(resource)?)?],
        path,
        folder: false,
        review: false,
    })
}

/// Mirrors `plans::destination`, relative to the checkout.
pub fn plan_destination(root: &Path, resource: &Value) -> Result<String> {
    let source = resource["source"].as_str().ok_or("Missing plan source")?;
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing plan path")?;
    if let Some(relative) = logical
        .strip_prefix(&format!("{source}/files/"))
        .filter(|_| matches!(source, "codex" | "claude"))
    {
        safe_relative(relative)?;
        return Ok(format!("{}/{relative}", plan_directory(root, source)?));
    }
    safe_relative(logical)?;
    Ok(format!(".thencee/plans/{logical}"))
}

/// Mirrors `plans::project_directory`, relative to the checkout: Codex plans
/// live in `.codex/plans`, Claude plans in `.claude/plans` or its `plansDirectory`.
/// It reads the settings files with `settings_file`, not `fs::read`.
pub fn plan_directory(root: &Path, source: &str) -> Result<String> {
    if source == "codex" {
        return Ok(".codex/plans".into());
    }
    if source != "claude" {
        return Err(Error::failed("Unknown plan source"));
    }
    let mut directory = ".claude/plans".to_owned();
    for settings in [
        claude_home()?.join("settings.json"),
        root.join(".claude/settings.json"),
        root.join(".claude/settings.local.json"),
    ] {
        let Some(bytes) = settings_file(&settings)? else {
            continue;
        };
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::failed(format!("Can't read {}", paths::display(&settings))))?;
        if let Some(custom) = value["plansDirectory"].as_str() {
            let custom = custom.trim_start_matches("./");
            safe_relative(custom)?;
            directory = custom.trim_end_matches('/').to_owned();
        }
    }
    Ok(directory)
}

/// The most of a Claude settings file thencee reads.
const SETTINGS_LIMIT: u64 = 1024 * 1024;

/// A Claude settings file's bytes, or `None` when it can't be opened. This
/// deliberately differs from the app's `plans::project_directory`, which uses
/// `fs::read`: a checkout can hold a link to a pipe, which would block, or to
/// a device, which would fill memory. thencee reads only a regular file,
/// through any links, of at most 1 MiB. Anything else is refused before it
/// is opened, as opening a device can do something, and so is a folder,
/// which Windows can't open. The file it opened is checked again, in case
/// the path changed in between: a pipe put there opens without waiting, and
/// a terminal doesn't become thencee's controlling terminal.
fn settings_file(path: &Path) -> Result<Option<Vec<u8>>> {
    let refused = || {
        Error::failed(format!(
            "Can't read {}: it isn't a regular file of at most 1 MiB",
            paths::display(path)
        ))
    };
    let Ok(metadata) = fs::metadata(path) else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(refused());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NONBLOCK | libc::O_NOCTTY,
    );
    let Ok(file) = options.open(path) else {
        return Ok(None);
    };
    if !file
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= SETTINGS_LIMIT)
    {
        return Err(refused());
    }
    let mut bytes = Vec::new();
    file.take(SETTINGS_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::failed(format!("Can't read {}: {error}", paths::display(path))))?;
    if bytes.len() as u64 > SETTINGS_LIMIT {
        return Err(refused());
    }
    Ok(Some(bytes))
}

/// Mirrors `native::claude_home`.
pub fn claude_home() -> Result<PathBuf> {
    Ok(match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(path) => PathBuf::from(path),
        None => paths::home()?.join(".claude"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn settings_files_are_read_only_when_regular_and_small() {
        let folder = tempfile::tempdir().unwrap();
        let refused = |path: &Path| settings_file(path).unwrap_err().message;
        let device = folder.path().join("device.json");
        std::os::unix::fs::symlink("/dev/zero", &device).unwrap();
        assert!(refused(&device).ends_with("isn't a regular file of at most 1 MiB"));
        let large = folder.path().join("large.json");
        fs::write(&large, vec![b' '; SETTINGS_LIMIT as usize + 1]).unwrap();
        assert!(refused(&large).ends_with("isn't a regular file of at most 1 MiB"));
        let linked = folder.path().join("linked.json");
        fs::write(folder.path().join("dotfiles.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(folder.path().join("dotfiles.json"), &linked).unwrap();
        assert_eq!(settings_file(&linked).unwrap(), Some(b"{}".to_vec()));
        assert_eq!(
            settings_file(&folder.path().join("missing.json")).unwrap(),
            None
        );
    }

    /// A folder is refused too. Windows can't open one, so it was skipped
    /// there without a word.
    #[test]
    fn a_folder_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let settings = folder.path().join("settings.json");
        fs::create_dir(&settings).unwrap();
        assert!(settings_file(&settings)
            .unwrap_err()
            .message
            .ends_with("isn't a regular file of at most 1 MiB"));
    }

    /// A pipe or a device, also through a link, is refused before it is
    /// opened: a writer waiting for the pipe's first reader keeps waiting.
    #[cfg(unix)]
    #[test]
    fn special_files_are_refused_without_being_opened() {
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::mpsc;
        use std::time::Duration;
        let folder = tempfile::tempdir().unwrap();
        let pipe = folder.path().join("pipe.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap();
        assert!(made.success());
        let piped = folder.path().join("piped.json");
        std::os::unix::fs::symlink(&pipe, &piped).unwrap();
        let device = folder.path().join("device.json");
        std::os::unix::fs::symlink("/dev/null", &device).unwrap();

        let (opened, writer_opened) = mpsc::channel();
        let writing = pipe.clone();
        let writer = std::thread::spawn(move || {
            let file = fs::OpenOptions::new().write(true).open(&writing);
            let _ = opened.send(());
            file
        });
        // Time for the writer to start waiting.
        std::thread::sleep(Duration::from_millis(200));
        for path in [pipe.clone(), piped, PathBuf::from("/dev/null"), device] {
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                sender.send(settings_file(&path).map_err(|error| error.message))
            });
            let read = receiver
                .recv_timeout(Duration::from_secs(10))
                .expect("reading a pipe waited for a writer");
            assert!(read
                .unwrap_err()
                .ends_with("isn't a regular file of at most 1 MiB"));
        }
        assert!(
            writer_opened
                .recv_timeout(Duration::from_millis(200))
                .is_err(),
            "thencee opened the pipe"
        );
        // Lets the writer go.
        let reader = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
            .unwrap();
        writer.join().unwrap().unwrap();
        drop(reader);
    }

    fn file(hash: &str) -> Value {
        json!([{"path":"content.md","hash":hash,"size":1,"executable":false}])
    }

    #[test]
    fn duplicate_destinations_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        let plans = [
            json!({"resourceId":"a","kind":"plan","source":"codex","logicalPath":"codex/files/x.md","files":file("h1"),"deleted":false}),
            json!({"resourceId":"b","kind":"plan","source":"codex","logicalPath":"codex/files/x.md","files":file("h2"),"deleted":false}),
        ];
        let plan = plan(root.path(), &plans, &Value::Null, false);
        assert_eq!(plan.units.len(), 1);
        assert_eq!(plan.units[0].path, ".codex/plans/x.md");
        assert_eq!(plan.skipped[0].resource_id, "b");
    }

    #[test]
    fn plans_from_other_assistants_stay_in_the_thencee_folder() {
        let root = tempfile::tempdir().unwrap();
        let plans = [
            json!({"resourceId":"o","kind":"plan","source":"opencode","logicalPath":"opencode/files/plans/migration.md","files":file("h1"),"deleted":false}),
            json!({"resourceId":"u","kind":"plan","source":"cursor","logicalPath":"cursor/files/idea.md","files":file("h2"),"deleted":false}),
        ];
        let plan = plan(root.path(), &plans, &Value::Null, false);
        assert_eq!(plan.units.len(), 1);
        assert_eq!(
            plan.units[0].path,
            ".thencee/plans/opencode/files/plans/migration.md"
        );
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn skills_with_env_files_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        let skill = json!({"resourceId":"s","kind":"skill","source":"shared","logicalPath":"deploy","deleted":false,
            "files":[{"path":"SKILL.md","hash":"h","size":1,"executable":false},{"path":"config/.env","hash":"e","size":1,"executable":false}]});
        let plan = plan(root.path(), &[skill], &Value::Null, false);
        assert!(plan.units.is_empty());
        assert_eq!(plan.skipped[0].reason, crate::files::ENV_FILE_ERROR);
    }

    #[test]
    fn skill_incoming_copies_stay_out_of_tool_folders() {
        let unit = Unit {
            kind: Kind::Skill,
            resource_id: None,
            title: "review".into(),
            path: ".claude/skills/review".into(),
            folder: true,
            files: vec![Target {
                path: ".claude/skills/review/scripts/run.sh".into(),
                hash: "h".into(),
                executable: true,
            }],
            review: false,
        };
        assert_eq!(unit.incoming(), ".thencee/incoming/skills/review");
        assert_eq!(
            unit.incoming_files()[0].path,
            ".thencee/incoming/skills/review/scripts/run.sh"
        );
    }
}
