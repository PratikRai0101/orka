//! Integration with a logged-in Linux desktop session.
use std::path::Path;

const INSTALLED_BINARY: &str = env!("ORKA_LINUX_PLUGIN_BRIDGE");

pub(crate) fn installed(executable: &Path) -> bool {
    std::fs::canonicalize(executable).is_ok_and(|path| path == Path::new(INSTALLED_BINARY))
}

pub(crate) mod background {
    use super::{installed, Path};
    use crate::{db::Result, session_launcher};
    use std::{process::Command, time::Duration};

    const SERVICE: &str = "/usr/lib/systemd/user/orka-sync@.service";
    const SESSION: &str = "graphical-session.target";

    fn systemctl(args: &[&str]) -> bool {
        let mut command = Command::new("/usr/bin/systemctl");
        command.arg("--user").args(args);
        session_launcher::output(&mut command, Duration::from_secs(20))
            .is_ok_and(|output| output.status.success())
    }

    fn unit() -> String {
        format!("orka-sync@{}.service", crate::host::get().profile())
    }

    fn package_installed() -> bool {
        !(cfg!(debug_assertions) && std::env::var_os("ORKA_TEST_HOME").is_some())
            && Path::new(SERVICE).is_file()
            && std::env::current_exe().is_ok_and(|path| installed(&path))
    }

    pub(crate) fn configure(enabled: bool) -> Result<()> {
        if !package_installed() {
            return if enabled {
                Err("Install the Thencee package to enable background sync.".into())
            } else {
                Ok(())
            };
        }
        let unit = unit();
        if !enabled {
            return systemctl(&["disable", "--now", &unit])
                .then_some(())
                .ok_or_else(|| {
                    "Couldn’t disable Thencee background sync for this login session.".into()
                });
        }
        if !systemctl(&["is-active", "--quiet", SESSION]) {
            return Err("Sign in to a graphical Linux desktop to enable background sync.".into());
        }
        let was_enabled = systemctl(&["is-enabled", "--quiet", &unit]);
        if systemctl(&["enable", &unit]) && systemctl(&["restart", &unit]) {
            return Ok(());
        }
        if !was_enabled {
            let _ = systemctl(&["disable", "--now", &unit]);
        }
        Err("Couldn’t start Thencee background sync in this login session.".into())
    }

    pub(crate) fn start_registered() -> bool {
        let unit = unit();
        package_installed()
            && systemctl(&["is-enabled", "--quiet", &unit])
            && systemctl(&["is-active", "--quiet", SESSION])
            && systemctl(&["start", &unit])
    }
}

pub(crate) mod terminal {
    use super::Path;
    use crate::{db::Result, session_launcher};
    use std::{os::unix::fs::PermissionsExt, process::Command, time::Duration};

    const TERMINAL: &str = "/usr/bin/gnome-terminal";

    pub(crate) fn available() -> bool {
        std::fs::metadata(TERMINAL)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    pub(crate) fn open(script: &Path, root: &Path) -> Result<()> {
        if !available() {
            return Err("Install GNOME Terminal to open sessions here.".into());
        }
        let mut terminal = Command::new(TERMINAL);
        terminal
            .arg("--working-directory")
            .arg(root)
            .args(["--", "/bin/sh"])
            .arg(script);
        if !session_launcher::output(&mut terminal, Duration::from_secs(10))?
            .status
            .success()
        {
            return Err(
                "Couldn’t open GNOME Terminal. Check that the desktop session is available.".into(),
            );
        }
        Ok(())
    }
}

pub(crate) mod active_files {
    use super::Path;
    use crate::session_launcher;
    use std::{io::ErrorKind, path::PathBuf, process::Command, time::Duration};

    pub(crate) fn within(root: &Path) -> bool {
        match root.metadata() {
            Ok(metadata) if metadata.is_dir() => {
                let mut command = lsof();
                command.arg("+D").arg(root);
                may_be_open(&mut command)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            _ => true,
        }
    }

    pub(crate) fn any(paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        let mut command = lsof();
        command.arg("--").args(paths);
        may_be_open(&mut command)
    }

    fn lsof() -> Command {
        let mut command = Command::new("/usr/bin/lsof");
        // A desktop integration only inspects native history held by its own UID.
        command.args(["-t", "-a", "-u"]);
        command.arg(unsafe { libc::geteuid() }.to_string());
        command
    }

    fn may_be_open(command: &mut Command) -> bool {
        match session_launcher::output(command, Duration::from_secs(2)) {
            Ok(output) => {
                !output.stdout.is_empty()
                    || !output.stderr.is_empty()
                    || !matches!(output.status.code(), Some(0 | 1))
            }
            Err(_) => true,
        }
    }
}

pub(crate) fn rename_directory(from: &Path, to: &Path, flags: libc::c_uint) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // Both paths are live C strings and the call does not retain their pointers.
    let renamed = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if renamed != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::rename_directory;
    use std::fs;

    #[test]
    fn exchanges_nonempty_skill_directories_and_preserves_them_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("Old skill");
        let stage = root.path().join("Nouveau");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(old.join("SKILL.md"), "original").unwrap();
        fs::write(stage.join("SKILL.md"), "updated").unwrap();

        rename_directory(&stage, &old, libc::RENAME_EXCHANGE).unwrap();
        assert_eq!(fs::read_to_string(old.join("SKILL.md")).unwrap(), "updated");
        assert_eq!(
            fs::read_to_string(stage.join("SKILL.md")).unwrap(),
            "original"
        );

        assert!(
            rename_directory(&root.path().join("missing"), &old, libc::RENAME_EXCHANGE).is_err()
        );
        assert_eq!(fs::read_to_string(old.join("SKILL.md")).unwrap(), "updated");
    }
}
