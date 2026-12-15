use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Component, Path, Prefix},
    process::Command,
    ptr::null,
};
use tempfile::NamedTempFile;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    Storage::FileSystem::{
        FindClose, FindFirstFileW, GetDriveTypeW, GetFileInformationByHandle,
        GetVolumeInformationByHandleW, MoveFileExW, SetFileAttributesW, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, WIN32_FIND_DATAW,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, WaitForSingleObject, CREATE_NEW_CONSOLE, PROCESS_SYNCHRONIZE},
        WindowsProgramming::DRIVE_FIXED,
    },
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub(crate) fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Embedded NUL"));
    }
    units.push(0);
    Ok(units)
}

pub(crate) fn is_reparse_point(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn fixed_drive(path: &Path) -> io::Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Use a local drive",
        ));
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Use a local drive",
        ));
    };
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // The drive root is a fixed four-unit, NUL-terminated Windows path.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Use a fixed local drive",
        ));
    }
    Ok(())
}

fn validate_relative_path(relative: &str) -> io::Result<()> {
    orka_core::paths::validate_windows_name(relative)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

pub(crate) fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    let path = std::path::absolute(path)?;
    fixed_drive(&path)?;
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    opened_file_identity(&file)
}

pub(crate) fn opened_file_identity(file: &File) -> io::Result<(u64, u64)> {
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The borrowed handle remains open for both synchronous calls.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Reparse points are unsupported",
        ));
    }
    let mut filesystem = [0u16; 32];
    if unsafe {
        GetVolumeInformationByHandleW(
            handle,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // The volume serial and 64-bit file index identify an NTFS file for its lifetime.
    if !filesystem.starts_with(&[b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0]) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Use a directory on a local NTFS drive",
        ));
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

fn check_destination(path: &Path, name: &OsStr) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if is_reparse_point(&metadata) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Destination is a reparse point",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let path = wide(path.as_os_str())?;
    let mut data = WIN32_FIND_DATAW::default();
    // The exact, wildcard-free path and output buffer remain available for the call.
    let search = unsafe { FindFirstFileW(path.as_ptr(), &mut data) };
    if search == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // This search handle owns a single result. Close it even if the name differs.
    unsafe { FindClose(search) };
    let actual = data.cFileName.into_iter().take_while(|unit| *unit != 0);
    if !actual.eq(name.encode_wide()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Windows path collides with an existing file name",
        ));
    }
    Ok(())
}

pub(crate) fn check_existing_name(path: &Path) -> io::Result<()> {
    prepared_destination(path).map(|_| ())
}

fn prepared_destination(destination: &Path) -> io::Result<std::path::PathBuf> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing parent"))?;
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing file name"))?;
    let text = name.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unsupported file name encoding",
        )
    })?;
    validate_relative_path(text)?;
    // Canonicalize the parent for Windows extended paths. Keep the final name literal.
    let destination = fs::canonicalize(parent)?.join(name);
    fixed_drive(&destination)?;
    check_destination(&destination, name)?;
    Ok(destination)
}

fn write_through_move(source: &[u16], destination: &Path, replace: bool) -> io::Result<()> {
    let target = wide(destination.as_os_str())?;
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    // Both terminated paths remain allocated until the same-volume move returns.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn persist_file(staged: NamedTempFile, destination: &Path) -> io::Result<()> {
    let destination = prepared_destination(destination)?;
    let mut staged = staged.into_temp_path();
    let source = wide(fs::canonicalize(&staged)?.as_os_str())?;
    // Remove tempfile's temporary file attribute before publishing persistent bytes.
    if unsafe { SetFileAttributesW(source.as_ptr(), FILE_ATTRIBUTE_NORMAL) } == 0 {
        return Err(io::Error::last_os_error());
    }
    write_through_move(&source, &destination, true)?;
    staged.disable_cleanup(true);
    Ok(())
}

pub(crate) fn publish_new_directory(
    staged: tempfile::TempDir,
    destination: &Path,
) -> io::Result<()> {
    let destination = prepared_destination(destination)?;
    let source = wide(fs::canonicalize(staged.path())?.as_os_str())?;
    write_through_move(&source, &destination, false)?;
    let _ = staged.keep();
    Ok(())
}

fn cli_in_paths(
    tool: &str,
    directories: impl Iterator<Item = std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    let name = format!("{tool}.exe");
    let mut seen = std::collections::HashSet::new();
    // A direct PE executable keeps process arguments out of a command interpreter.
    directories
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(&name))
        .filter(|candidate| candidate.is_file() && seen.insert(candidate.clone()))
        .collect()
}

pub(crate) fn installed_clis(tool: &str, home: &Path) -> Vec<std::path::PathBuf> {
    let path = std::env::var_os("PATH");
    let local_data = dirs::data_local_dir();
    let package_links = local_data.map(|local| local.join("Microsoft/WinGet/Links"));
    // OpenCode's installer keeps its own copy here, as on macOS and Linux.
    let installer = (tool == "opencode").then(|| home.join(".opencode/bin"));
    cli_in_paths(
        tool,
        installer
            .into_iter()
            .chain(std::iter::once(home.join(".local/bin")))
            .chain(path.as_ref().into_iter().flat_map(std::env::split_paths))
            .chain(package_links),
    )
}

pub(crate) fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // Request only wait access. An inaccessible process is treated conservatively.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32);
    }
    let state = unsafe { WaitForSingleObject(process, 0) };
    unsafe { CloseHandle(process) };
    state != WAIT_OBJECT_0
}

pub(crate) fn hook_parent_pid(tool: &str) -> Option<u32> {
    hook_ancestor(tool, std::process::id(), &process_snapshot())
}

fn process_snapshot() -> HashMap<u32, (u32, String)> {
    let mut processes = HashMap::new();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return processes;
    }
    // The snapshot handle is uniquely owned and closes with CloseHandle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut present = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while present != 0 {
        let end = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        processes.insert(
            entry.th32ProcessID,
            (
                entry.th32ParentProcessID,
                String::from_utf16_lossy(&entry.szExeFile[..end]),
            ),
        );
        present = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    processes
}

fn hook_ancestor(tool: &str, mut pid: u32, processes: &HashMap<u32, (u32, String)>) -> Option<u32> {
    for _ in 0..8 {
        let &(parent, _) = processes.get(&pid)?;
        if parent == 0 || parent == pid {
            break;
        }
        let (_, executable) = processes.get(&parent)?;
        if hook_executable(tool, executable) {
            return Some(parent);
        }
        pid = parent;
    }
    None
}

fn hook_executable(tool: &str, executable: &str) -> bool {
    let basename = executable.to_ascii_lowercase();
    let name = basename.strip_suffix(".exe").unwrap_or(&basename);
    name == tool
        || matches!(
            (tool, name),
            (
                "codex",
                "codex-x86_64-pc-windows-msvc" | "codex-aarch64-pc-windows-msvc"
            ) | (
                "antigravity",
                "agy"
                    | "language_server"
                    | "language_server_windows_x64"
                    | "language_server_windows_amd64"
                    | "language_server_windows_arm64"
            )
        )
}

pub(crate) fn launch_console(command: &mut Command) -> io::Result<()> {
    let mut child = command.creation_flags(CREATE_NEW_CONSOLE).spawn()?;
    // The new terminal belongs to its user and can remain open when Orka closes.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(crate) fn open_default(target: &OsStr) -> io::Result<()> {
    let target = wide(target)?;
    // Pass the target as a shell item. No executable arguments or command interpreter.
    let outcome = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if outcome > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows could not open the requested item (code {outcome})"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn running_process_is_observable() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(0));
    }

    #[test]
    fn process_snapshot_includes_current_process() {
        assert!(process_snapshot().contains_key(&std::process::id()));
    }

    #[test]
    fn hook_ancestor_uses_nearest_matching_executable_basename() {
        let processes = HashMap::from([
            (1, (2, "Orka.exe".into())),
            (2, (3, "powershell.exe".into())),
            (3, (4, "codex-wrapper.exe".into())),
            (4, (5, "CODEX-X86_64-PC-WINDOWS-MSVC.EXE".into())),
            (5, (0, "codex.exe".into())),
        ]);
        assert_eq!(hook_ancestor("codex", 1, &processes), Some(4));
        assert_eq!(hook_ancestor("claude", 1, &processes), None);
        assert_eq!(hook_ancestor("codex", 6, &processes), None);
        assert!(hook_executable(
            "antigravity",
            "language_server_windows_x64.exe"
        ));
        assert!(hook_executable("antigravity", "agy.exe"));
        assert!(!hook_executable("pi", "node.exe"));
    }

    #[test]
    fn hook_ancestry_has_a_bounded_walk() {
        let mut processes: HashMap<_, _> = (1..=9)
            .map(|pid| (pid, (pid + 1, "cmd.exe".into())))
            .collect();
        processes.insert(10, (0, "claude.exe".into()));
        assert_eq!(hook_ancestor("claude", 1, &processes), None);
        assert_eq!(hook_ancestor("claude", 2, &processes), Some(10));
        processes.insert(9, (1, "cmd.exe".into()));
        assert_eq!(hook_ancestor("claude", 2, &processes), None);
    }

    #[test]
    fn direct_cli_lookup_ignores_shell_wrappers() {
        let directory = tempfile::tempdir().unwrap();
        let wrapper = directory.path().join("fixture.cmd");
        fs::write(&wrapper, b"wrapper").unwrap();
        let directories = || std::iter::once(directory.path().to_path_buf());
        assert!(cli_in_paths("fixture", directories()).is_empty());

        let executable = directory.path().join("fixture.exe");
        fs::write(&executable, b"placeholder").unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let second_executable = second_directory.path().join("fixture.exe");
        fs::write(&second_executable, b"placeholder").unwrap();
        let directories = [
            directory.path().to_path_buf(),
            directory.path().to_path_buf(),
            second_directory.path().to_path_buf(),
        ];
        assert_eq!(
            cli_in_paths("fixture", directories.into_iter()),
            vec![executable, second_executable]
        );
    }

    #[test]
    fn the_opencode_installer_folder_is_searched_first_for_opencode_only() {
        let home = tempfile::tempdir().unwrap();
        let installer = home.path().join(".opencode/bin");
        let local = home.path().join(".local/bin");
        for directory in [&installer, &local] {
            fs::create_dir_all(directory).unwrap();
            for tool in ["opencode", "fixture"] {
                fs::write(directory.join(format!("{tool}.exe")), b"placeholder").unwrap();
            }
        }
        let found = installed_clis("opencode", home.path());
        assert_eq!(
            found[..2],
            [installer.join("opencode.exe"), local.join("opencode.exe")]
        );
        // Other tools are not looked up in OpenCode's folder.
        let found = installed_clis("fixture", home.path());
        assert_eq!(found.first(), Some(&local.join("fixture.exe")));
        assert!(!found.contains(&installer.join("fixture.exe")));
    }

    #[test]
    fn ntfs_identity_survives_edits_case_changes_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("résumé initial.txt");
        fs::write(&original, b"a").unwrap();
        let identity = file_identity(&original).unwrap();
        fs::write(&original, b"changed bytes\r\n").unwrap();
        assert_eq!(file_identity(&original).unwrap(), identity);
        let renamed = directory.path().join("RÉSUMÉ INITIAL.txt");
        fs::rename(&original, &renamed).unwrap();
        let file = File::open(&renamed).unwrap();
        assert_eq!(opened_file_identity(&file).unwrap(), identity);
        assert_eq!(file_identity(&renamed).unwrap(), identity);

        let replacement = directory.path().join("replacement");
        fs::write(&replacement, b"other file").unwrap();
        assert_ne!(file_identity(&replacement).unwrap(), identity);
        drop(file);
        fs::rename(replacement, &renamed).unwrap();
        assert_ne!(file_identity(&renamed).unwrap(), identity);
    }

    #[test]
    fn rejects_windows_device_aliases_and_alternate_stream_names() {
        for invalid in [
            "folder/NUL.txt",
            "LPT²",
            "folder/test:stream",
            "folder/name.",
            "dir//file",
            "dir/trailing ",
        ] {
            assert!(validate_relative_path(invalid).is_err(), "{invalid}");
        }
        validate_relative_path("folder/résumé draft.md").unwrap();
    }

    #[test]
    fn publish_directory_preserves_any_existing_path() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("Initial Skill");
        let create_stage = || {
            let stage = tempfile::tempdir_in(directory.path()).unwrap();
            fs::write(stage.path().join("SKILL.md"), b"stage bytes").unwrap();
            stage
        };
        publish_new_directory(create_stage(), &destination).unwrap();
        assert_eq!(
            fs::read(destination.join("SKILL.md")).unwrap(),
            b"stage bytes"
        );
        let second = create_stage();
        fs::write(second.path().join("SKILL.md"), b"different bytes").unwrap();
        assert!(publish_new_directory(second, &destination).is_err());
        assert_eq!(
            fs::read(destination.join("SKILL.md")).unwrap(),
            b"stage bytes"
        );
    }

    #[test]
    fn atomic_replace_preserves_bytes_while_destination_denies_delete() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("résumé cache");
        fs::write(&target, b"initial").unwrap();
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
            .open(&target)
            .unwrap();
        let stage = |bytes: &[u8]| {
            let mut file = NamedTempFile::new_in(directory.path()).unwrap();
            file.write_all(bytes).unwrap();
            file.as_file().sync_all().unwrap();
            file
        };
        assert!(persist_file(stage(b"first"), &target).is_err());
        drop(locked);
        assert_eq!(fs::read(&target).unwrap(), b"initial");
        let alias = directory.path().join("RÉSUMÉ CACHE");
        assert!(persist_file(stage(b"case collision"), &alias).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"initial");
        persist_file(stage(b"second"), &target).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"second");
    }
}
