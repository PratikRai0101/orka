#[cfg(not(target_os = "linux"))]
use crate::db;
use crate::db::Result;
use serde_json::{json, Value};
#[cfg(not(target_os = "linux"))]
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(not(target_os = "linux"))]
pub fn classify(path: &Path, home: &Path) -> (bool, Option<&'static str>) {
    let s = path.to_string_lossy();
    if s.contains("/AppTranslocation/") {
        return (false, Some("translocated"));
    }
    if path.starts_with("/Volumes") {
        return (false, Some("dmg"));
    }
    let valid = [PathBuf::from("/Applications"), home.join("Applications")]
        .iter()
        .any(|root| {
            path.strip_prefix(root).is_ok_and(|p| {
                p.components()
                    .next()
                    .is_some_and(|c| c.as_os_str().to_string_lossy().ends_with(".app"))
            })
        });
    (valid, if valid { None } else { Some("other") })
}
#[cfg(target_os = "linux")]
pub fn location() -> Result<Value> {
    let path = crate::host::get()
        .executable()
        .map_err(|error| error.to_string())?;
    let installed = crate::linux_platform::installed(&path);
    let development = cfg!(debug_assertions) || crate::host::get().profile() != "default";
    let reason = (!installed).then_some("other");
    let installed_copy = installed.then_some(&path);
    Ok(
        json!({"ok":installed || development,"path":path,"reason":reason,"installedCopy":installed_copy}),
    )
}

#[cfg(not(target_os = "linux"))]
pub fn location() -> Result<Value> {
    let path = crate::host::get().executable().map_err(|e| e.to_string())?;
    let (ok, reason) = classify(&path, &db::home()?);
    let skip = cfg!(debug_assertions)
        || std::env::var_os("ORKA_TEST_HOME").is_some()
        || crate::host::get().profile() != "default";
    let name = path
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .and_then(|p| p.file_name())
        .unwrap_or(std::ffi::OsStr::new("Orka.app"));
    let installed = [
        PathBuf::from("/Applications").join(name),
        db::home()?.join("Applications").join(name),
    ]
    .into_iter()
    .find(|p| p.is_dir());
    Ok(json!({"ok":ok || skip,"path":path,"reason":reason,"installedCopy":installed}))
}
pub fn open_settings(kind: &str) -> Result<Value> {
    let url = match kind {
        "login" => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
        "privacy" => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        "claude" => "https://code.claude.com/docs/en/overview",
        "codex" => "https://developers.openai.com/codex/cli/",
        _ => return Err("Unknown setup destination".into()),
    };
    #[cfg(target_os = "linux")]
    {
        if matches!(kind, "login" | "privacy") {
            return Err("This setting is managed by the Linux desktop session.".into());
        }
        crate::native::open_default(url)?;
    }
    #[cfg(not(target_os = "linux"))]
    if !Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .map_err(|e| e.to_string())?
        .success()
    {
        return Err("Couldn’t open this page. Open System Settings from the Apple menu.".into());
    }
    Ok(json!({"ok":true}))
}
