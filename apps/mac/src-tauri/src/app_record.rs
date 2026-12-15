//! The record of where this app is installed. The Orka plugin's bridge and
//! thencee read it to run the app's headless commands, such as `--orka-sync`,
//! without searching for the app or starting its window.
#[cfg(any(test, target_os = "linux", windows))]
use std::path::Path;

/// The record's file name in the profile's data folder.
#[cfg(any(test, target_os = "linux", windows))]
const RECORD: &str = "plugin-bridge";

/// Records this app's executable, best effort, and only for a packaged app:
/// a development build would leave a path that stops working. macOS keeps
/// the record `libexec/orka-mcp` reads. Linux and Windows write the same
/// one-line record to the profile's data folder.
pub(crate) fn record() {
    #[cfg(unix)]
    crate::plugin_update::record_bridge();
    #[cfg(any(target_os = "linux", windows))]
    if let (Ok(executable), Ok(root)) = (std::env::current_exe(), crate::db::root()) {
        if installed(&executable) {
            let _ = write(&root, &executable);
        }
    }
}

/// The Debian package installs the app as `/usr/bin/orka`.
#[cfg(target_os = "linux")]
fn installed(executable: &Path) -> bool {
    crate::linux_platform::installed(executable)
}

#[cfg(windows)]
fn installed(executable: &Path) -> bool {
    nsis_installed(executable)
}

/// The NSIS installer puts its uninstaller beside the executable, in
/// whichever folder the user installed to.
#[cfg(any(test, windows))]
fn nsis_installed(executable: &Path) -> bool {
    executable.with_file_name("uninstall.exe").is_file()
}

/// Writes `executable` as one line to the record in `root`. It replaces the
/// record atomically and never writes through a symlink.
#[cfg(any(test, target_os = "linux", windows))]
fn write(root: &Path, executable: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let line = executable
        .to_str()
        .filter(|path| executable.is_absolute() && !path.contains(['\n', '\r', '\0']))
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let contents = format!("{line}\n");
    let record = root.join(RECORD);
    if std::fs::symlink_metadata(&record).is_ok_and(|metadata| metadata.is_file())
        && std::fs::read(&record).is_ok_and(|current| current == contents.as_bytes())
    {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(contents.as_bytes())?;
    file.persist(&record).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn records_the_executable_without_following_a_symlink() {
        let root = tempfile::tempdir().unwrap();
        let record = root.path().join("plugin-bridge");
        let app = Path::new("/usr/bin/orka");
        write(root.path(), app).unwrap();
        assert_eq!(fs::read_to_string(&record).unwrap(), "/usr/bin/orka\n");

        for bad in ["relative/orka", "/tmp/Orka\n/bin"] {
            assert!(write(root.path(), Path::new(bad)).is_err());
        }
        assert_eq!(fs::read_to_string(&record).unwrap(), "/usr/bin/orka\n");

        let outside = root.path().join("outside");
        fs::write(&outside, "keep").unwrap();
        fs::remove_file(&record).unwrap();
        std::os::unix::fs::symlink(&outside, &record).unwrap();
        write(root.path(), app).unwrap();
        assert!(fs::symlink_metadata(&record).unwrap().is_file());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
    }

    #[test]
    fn records_only_an_installed_windows_app() {
        let folder = tempfile::tempdir().unwrap();
        let executable = folder.path().join("Orka.exe");
        fs::write(&executable, "").unwrap();
        assert!(!nsis_installed(&executable));
        fs::write(folder.path().join("uninstall.exe"), "").unwrap();
        assert!(nsis_installed(&executable));
    }
}
