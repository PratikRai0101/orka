use crate::db::{self, Result};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

static CURRENT: OnceLock<String> = OnceLock::new();

pub fn validate(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 48
        || !name.as_bytes()[0].is_ascii_lowercase()
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(
            "Use 1–48 lowercase letters, numbers or hyphens, starting with a letter".into(),
        );
    }
    Ok(())
}

pub fn initialize(args: &mut Vec<String>) -> Result<()> {
    let mut selected = None;
    let mut index = 1;
    while index < args.len() {
        if args[index] == "--profile" {
            if selected.is_some() || index + 1 == args.len() {
                return Err("Pass --profile followed by one profile name".into());
            }
            args.remove(index);
            selected = Some(args.remove(index));
        } else {
            index += 1;
        }
    }
    let name = selected
        .or_else(|| std::env::var("ORKA_PROFILE").ok())
        .unwrap_or_else(|| "default".into());
    validate(&name)?;
    CURRENT
        .set(name)
        .map_err(|_| "Profile is already selected".into())
}

pub fn current() -> &'static str {
    CURRENT.get().map(String::as_str).unwrap_or("default")
}

/// Tells the engine where Orka keeps its data and where the selected
/// profile's data lives. Call once at startup, after `initialize`.
pub fn set_data_roots() {
    if let Some(path) = db::default_base_root() {
        db::set_base_root(path);
    }
    if let Ok(path) = root(current()) {
        db::set_root(path);
    }
}

pub fn root(name: &str) -> Result<PathBuf> {
    validate(name)?;
    let base = db::base_root()?;
    Ok(if name == "default" {
        base
    } else {
        base.join("profiles").join(name)
    })
}

fn prepare(name: &str) -> Result<PathBuf> {
    let path = root(name)?;
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Profile directory cannot be a symlink".into());
    }
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    crate::compat::set_permissions_owner_rwx(&path)?;
    Ok(path)
}

pub fn label() -> String {
    if current() == "default" {
        "com.orka.v1".into()
    } else {
        format!("com.orka.v1.profile.{}", current())
    }
}

pub fn credential_service() -> Result<String> {
    #[cfg(debug_assertions)]
    if current() == "default" && std::env::var_os("ORKA_TEST_HOME").is_some() {
        return Ok(format!(
            "com.orka.v1.test.{}",
            db::digest(db::root()?.to_string_lossy().as_bytes())
        ));
    }
    let isolated = current() != "default"
        || cfg!(debug_assertions) && std::env::var_os("ORKA_TEST_HOME").is_some();
    Ok(if isolated {
        format!(
            "com.orka.v1.profile.{}",
            db::digest(db::root()?.to_string_lossy().as_bytes())
        )
    } else {
        "com.orka.v1".into()
    })
}

pub fn instance_lock(name: &str) -> Result<fs::File> {
    let path = prepare(name)?.join("ui.lock");
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| e.to_string())
}

pub fn acquire_instance() -> Result<Option<fs::File>> {
    let lock = instance_lock(current())?;
    match lock.try_lock_exclusive() {
        Ok(()) => Ok(Some(lock)),
        Err(e) if crate::compat::lock_is_contended(&e) => {
            db::atomic(&root(current())?.join("focus"), b"")?;
            Ok(None)
        }
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub fn profile_list() -> Result<Value> {
    let mut names = vec!["default".to_string()];
    let directory = db::base_root()?.join("profiles");
    if directory.exists() {
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if validate(&name).is_ok() && entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                names.push(name);
            }
        }
    }
    names.push(current().into());
    names.sort();
    names.dedup();
    Ok(json!({"current":current(),"names":names}))
}

#[tauri::command]
pub fn open_profile(name: String) -> Result<()> {
    let lock = instance_lock(&name)?;
    match lock.try_lock_exclusive() {
        Ok(()) => {
            FileExt::unlock(&lock).map_err(|e| e.to_string())?;
            let mut child = Command::new(crate::updates::executable().map_err(|e| e.to_string())?)
                .args(["--profile", &name])
                .spawn()
                .map_err(|e| e.to_string())?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(e) if crate::compat::lock_is_contended(&e) => {
            db::atomic(&root(&name)?.join("focus"), b"")
        }
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub fn route_auth_callback(callback: String) -> Result<()> {
    let name = crate::auth::callback_profile(&callback)?;
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    deliver_auth_callback(&name, &callback, current())
}

pub fn deliver_auth_callback(name: &str, callback: &str, receiving_profile: &str) -> Result<()> {
    queue_callback_for(name, callback)?;
    if name != receiving_profile {
        open_profile(name.into())?;
    }
    Ok(())
}

#[tauri::command]
pub fn route_plugin_callback(callback: String) -> Result<()> {
    let (name, _, _) = crate::plugin_connection::callback(&callback)?;
    queue_callback_for(&name, &callback)?;
    if name != current() {
        open_profile(name)?;
    }
    Ok(())
}

fn callback_lock(root: &Path) -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("auth-callback.lock"))
        .map_err(|e| e.to_string())?;
    FileExt::lock_exclusive(&file).map_err(|e| e.to_string())?;
    Ok(file)
}

pub fn queue_callback(callback: &str) -> Result<String> {
    let name = crate::auth::callback_profile(callback)?;
    queue_callback_for(&name, callback)?;
    Ok(name)
}

fn queue_callback_for(name: &str, callback: &str) -> Result<()> {
    let root = root(name)?;
    if !root.is_dir() {
        return Err("The window that requested this sign-in is unavailable".into());
    }
    write_opened_link(&root, "auth-callback.json", callback)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn queue_navigation_link(link: &tauri::Url) -> Result<()> {
    let root = prepare(current())?;
    write_opened_link(&root, "navigation-link.json", link.as_str())
}

fn write_opened_link(root: &Path, name: &str, callback: &str) -> Result<()> {
    let _lock = callback_lock(root)?;
    db::atomic(
        &root.join(name),
        &serde_json::to_vec(
            &json!({"url":callback,"expiresAt":chrono::Utc::now().timestamp()+600}),
        )
        .map_err(|e| e.to_string())?,
    )
}

pub fn take_callback() -> Result<Option<String>> {
    let root = db::root()?;
    let _lock = callback_lock(&root)?;
    if let Some(callback) = read_opened_link(&root.join("auth-callback.json"))? {
        return Ok(Some(callback));
    }
    #[cfg(not(target_os = "macos"))]
    return read_opened_link(&root.join("navigation-link.json"));
    #[cfg(target_os = "macos")]
    Ok(None)
}

fn read_opened_link(path: &Path) -> Result<Option<String>> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    fs::remove_file(path).map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    Ok(value["url"]
        .as_str()
        .filter(|_| value["expiresAt"].as_i64().unwrap_or(0) >= chrono::Utc::now().timestamp())
        .map(str::to_string))
}

fn take_focus_request(root: &std::path::Path) -> bool {
    fs::remove_file(root.join("focus")).is_ok()
}

pub fn watch_focus_requests(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if db::root().is_ok_and(|root| {
            let connector = fs::remove_file(root.join("connector-focus")).is_ok()
                && crate::plugin_connection::has_first_pending_consent().unwrap_or(false);
            take_focus_request(&root) || connector
        }) {
            let _ = crate::menu_bar::open_main(&app);
        }
    });
}

#[tauri::command]
pub fn profile_events(app: tauri::AppHandle) -> Result<Option<String>> {
    let focus = take_focus_request(&db::root()?);
    let callback = take_callback()?;
    if focus || callback.is_some() {
        let _ = crate::menu_bar::open_main(&app);
    }
    Ok(callback)
}

#[cfg(test)]
mod tests {
    use crate::db;
    use std::path::{Path, PathBuf};

    /// Runs `case` of `data_roots_case` in a new test process, since each
    /// process sets its data folders once.
    fn in_a_fresh_process(case: &str, test_home: Option<&Path>) {
        let module = module_path!().split_once("::").map_or("", |(_, path)| path);
        let home = tempfile::tempdir().unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", &format!("{module}::data_roots_case")])
            .args(["--ignored", "--test-threads=1"])
            .env("ORKA_DATA_ROOTS_CASE", case)
            .env("HOME", home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("ORKA_PROFILE")
            .env_remove("ORKA_TEST_HOME");
        if let Some(test_home) = test_home {
            command.env("ORKA_TEST_HOME", test_home);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{case}: {stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore = "Runs in a fresh process started by the data folder tests"]
    fn data_roots_case() {
        let Ok(case) = std::env::var("ORKA_DATA_ROOTS_CASE") else {
            return;
        };
        let work = || {
            super::initialize(&mut vec!["orka".into(), "--profile".into(), "work".into()]).unwrap();
            super::set_data_roots();
        };
        let test_home = || PathBuf::from(std::env::var_os("ORKA_TEST_HOME").unwrap()).join("orka");
        match case.as_str() {
            "named profile" => {
                work();
                let base = db::default_base_root().unwrap();
                assert_eq!(db::base_root().unwrap(), base);
                assert_eq!(db::root().unwrap(), base.join("profiles").join("work"));
            }
            "named profile in a test home" => {
                work();
                assert_eq!(db::base_root().unwrap(), test_home());
                assert_eq!(
                    db::root().unwrap(),
                    test_home().join("profiles").join("work")
                );
            }
            "profile root over a test home" => {
                let base = std::env::temp_dir().join("orka-base");
                db::set_base_root(base.clone());
                db::set_root(base.join("profiles").join("work"));
                assert_eq!(db::base_root().unwrap(), test_home());
                assert_eq!(db::root().unwrap(), base.join("profiles").join("work"));
            }
            "base root only" => {
                db::set_base_root(std::env::temp_dir().join("orka-base"));
                assert_eq!(
                    db::root().unwrap_err(),
                    "Set the profile's data folder before reading Thencee data"
                );
            }
            _ => panic!("Unknown case: {case}"),
        }
    }

    #[test]
    fn a_host_that_sets_only_the_base_root_cannot_read_profile_data() {
        in_a_fresh_process("base root only", None);
    }

    #[test]
    fn a_named_profile_keeps_its_own_folder_under_the_base_or_test_home() {
        in_a_fresh_process("named profile", None);
        let home = tempfile::tempdir().unwrap();
        in_a_fresh_process("named profile in a test home", Some(home.path()));
        in_a_fresh_process("profile root over a test home", Some(home.path()));
    }

    #[test]
    fn a_focus_request_is_taken_once() {
        let root = tempfile::tempdir().unwrap();
        assert!(!super::take_focus_request(root.path()));
        std::fs::write(root.path().join("focus"), b"").unwrap();
        assert!(super::take_focus_request(root.path()));
        assert!(!root.path().join("focus").exists());
        assert!(!super::take_focus_request(root.path()));
    }

    #[test]
    fn profile_names_cannot_escape_storage_or_arguments() {
        for name in ["default", "alice", "wt-feature-123"] {
            assert!(super::validate(name).is_ok());
        }
        for name in [
            "",
            "..",
            "../alice",
            "/tmp/alice",
            "ALICE",
            "-flag",
            "a b",
            "a.b",
            &"a".repeat(49),
        ] {
            assert!(super::validate(name).is_err(), "{name}");
        }
    }
}
