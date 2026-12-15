//! Detects the Orka desktop app without touching its locks or files. When
//! it's installed it owns sync on this machine, so thencee doesn't write into
//! folders.

use crate::error::{Error, Result};
use crate::paths::{self, display};
use std::path::{Path, PathBuf};

/// The desktop app's name on this platform.
pub const APP: &str = if cfg!(target_os = "macos") {
    "Orka for Mac"
} else {
    "Orka"
};

/// A sign of the desktop app on this machine.
pub struct Found {
    pub path: PathBuf,
    /// False when only the app's data folder is there, as after uninstalling.
    pub app: bool,
}

impl Found {
    /// Why `link` and `pull` don't write here.
    pub fn reason(&self) -> String {
        let path = display(&self.path);
        if self.app {
            format!("{APP} is installed on this machine ({path}), so it keeps this checkout in sync. Connect the folder in the app instead; thencee won't write into folders here.")
        } else {
            format!("{APP}'s data folder is on this machine ({path}), so thencee treats {APP} as installed and won't write into folders here. {}", self.uninstalled())
        }
    }

    /// The installed entry point. On Mac, check the bundle version without
    /// invoking the binary: releases before guarded sync could open a window
    /// in response to an unknown flag, including the version probe itself.
    pub fn headless_binary(&self) -> Result<PathBuf> {
        if !self.app {
            return Err(Error::desktop(self.reason()));
        }
        let binary = match std::env::consts::OS {
            "macos" => {
                let plist = self.path.join("Contents/Info.plist");
                let supported = std::process::Command::new("/usr/libexec/PlistBuddy")
                    .args(["-c", "Print:CFBundleShortVersionString"])
                    .arg(plist)
                    .output()
                    .ok()
                    .filter(|result| result.status.success())
                    .and_then(|result| String::from_utf8(result.stdout).ok())
                    .is_some_and(|version| guarded_release(version.trim()));
                if !supported {
                    return Err(Error::desktop(format!(
                        "Update {APP} before running guarded sync."
                    )));
                }
                self.path.join("Contents/MacOS/portable-workspace-mac")
            }
            "windows" => self.path.with_file_name("portable-workspace-mac.exe"),
            _ => self.path.clone(),
        };
        if !binary.is_file() {
            return Err(Error::desktop(format!(
                "Can't find {APP}'s executable. Open or repair the app and try again."
            )));
        }
        Ok(binary)
    }

    /// What to do when the app is gone but its data folder isn't.
    pub fn uninstalled(&self) -> String {
        format!("If you've uninstalled {APP} and don't need its data, removing that folder lets thencee write here.")
    }
}

/// 0.3.35 is the last release before the guarded sync contract. The contract
/// is also probed after this bundle-only check, so the version alone never
/// authorizes delegation.
fn guarded_release(version: &str) -> bool {
    let mut parts = version.split('.');
    let core = (parts.next(), parts.next(), parts.next());
    if let (Some(major), Some(minor), Some(patch)) = core {
        if let (Ok(major), Ok(minor), Ok(patch)) = (
            major.parse::<u32>(),
            minor.parse::<u32>(),
            patch.parse::<u32>(),
        ) {
            return parts.next().is_none() && (major, minor, patch) >= (0, 3, 36);
        }
    }
    false
}

/// The first sign of the desktop app, if any: the app itself, or else its
/// data folder.
pub fn installed() -> Option<Found> {
    let (system, home, data, local_app_data) = match paths::test_home() {
        Some(test) => (
            test.join("system"),
            test.clone(),
            Some(test.join("data")),
            Some(test.join("data")),
        ),
        None => (
            PathBuf::from("/"),
            paths::home().ok()?,
            dirs::data_local_dir(),
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        ),
    };
    let (apps, data) = candidates(&system, &home, data.as_deref(), local_app_data.as_deref());
    let found = |path: &PathBuf| path.exists();
    apps.into_iter()
        .find(found)
        .map(|path| Found { path, app: true })
        .or_else(|| data.filter(found).map(|path| Found { path, app: false }))
}

/// Where the desktop app is installed on this platform, and its data folder.
fn candidates(
    system: &Path,
    home: &Path,
    data: Option<&Path>,
    local_app_data: Option<&Path>,
) -> (Vec<PathBuf>, Option<PathBuf>) {
    let mut found = Vec::new();
    if cfg!(target_os = "macos") {
        for application in ["Applications/Thencee.app", "Applications/Orka.app"] {
            found.push(system.join(application));
            found.push(home.join(application));
        }
    }
    if cfg!(target_os = "linux") {
        // The Debian package installs the app's `mainBinaryName`.
        found.push(system.join("usr/bin/orka"));
    }
    if cfg!(windows) {
        // The NSIS installer runs per user and installs into %LOCALAPPDATA%\<productName>.
        found.extend(local_app_data.map(|path| path.join("Orka").join("uninstall.exe")));
    }
    // The app's data root, from `db::default_base_root`.
    (found, data.map(|path| path.join("com.orka.v1")))
}

/// Refuses commands that write into folders when the desktop app is installed.
pub fn refuse_writes() -> Result<()> {
    match installed() {
        Some(found) => Err(Error::desktop(found.reason())),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_root_counts_on_every_platform() {
        let (found, data) = candidates(
            Path::new("/"),
            Path::new("/home/me"),
            Some(Path::new("/data")),
            None,
        );
        assert_eq!(data, Some(PathBuf::from("/data/com.orka.v1")));
        if cfg!(target_os = "macos") {
            assert!(found.contains(&PathBuf::from("/Applications/Orka.app")));
            assert!(found.contains(&PathBuf::from("/home/me/Applications/Orka.app")));
        }
        if cfg!(target_os = "linux") {
            assert!(found.contains(&PathBuf::from("/usr/bin/orka")));
        }
    }
}
