//! Create and publish a Windows native copy relative to verified folder handles.

use std::{
    ffi::{c_void, OsStr},
    fs::{File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf},
    ptr::{self, null, null_mut},
};
use uuid::Uuid;
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FileDispositionInformation, FileRenameInformation, NtCreateFile, NtSetInformationFile,
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_INFORMATION, FILE_INFORMATION_CLASS,
            FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT,
            FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_DISPOSITION,
            NTCREATEFILE_CREATE_OPTIONS,
        },
    },
    Win32::{
        Foundation::{
            RtlNtStatusToDosError, NTSTATUS, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING,
        },
        Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ACCESS_RIGHTS,
            FILE_ADD_FILE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE,
            FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

const DIRECTORY_ACCESS: FILE_ACCESS_RIGHTS =
    FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES;
const SHARED: FILE_SHARE_MODE = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

fn status(result: NTSTATUS) -> io::Result<()> {
    if result >= 0 {
        Ok(())
    } else {
        // SAFETY: RtlNtStatusToDosError maps any NTSTATUS value to a Win32 code.
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32,
        ))
    }
}

fn name(component: &OsStr) -> io::Result<Vec<u16>> {
    let name = component.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    if name.contains('/') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    crate::files::validate_windows_name(name).map_err(|_| io::ErrorKind::InvalidInput)?;
    Ok(component.encode_wide().collect())
}

fn open_at(
    parent: &File,
    component: &OsStr,
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
) -> io::Result<File> {
    let mut wide = name(component)?;
    let length =
        u16::try_from(wide.len() * size_of::<u16>()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut handle = null_mut();
    let mut io_status = IO_STATUS_BLOCK::default();
    // SAFETY: The pointers refer to initialized structures and the UTF-16
    // buffer stays valid for the call. The resulting handle is synchronous.
    status(unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attributes,
            &mut io_status,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    })?;
    // SAFETY: A successful NtCreateFile gives us ownership of this handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn verify_directory(directory: &File) -> io::Result<()> {
    let info = directory.metadata()?;
    if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(
            "the session folder traverses a reparse point",
        ));
    }
    Ok(())
}

fn directory(path: &Path, create: bool) -> io::Result<File> {
    let mut parts = path.components().peekable();
    let (Some(Component::Prefix(prefix)), Some(root @ Component::RootDir)) =
        (parts.next(), parts.next())
    else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut volume = PathBuf::from(prefix.as_os_str());
    volume.push(root.as_os_str());
    let mut current = OpenOptions::new()
        .access_mode(DIRECTORY_ACCESS)
        .share_mode(SHARED)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(volume)?;
    verify_directory(&current)?;
    while let Some(component) = parts.next() {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut access = DIRECTORY_ACCESS;
        if create && parts.peek().is_none() {
            access |= FILE_ADD_FILE;
        }
        let folder = match open_at(
            &current,
            name,
            access,
            SHARED,
            FILE_OPEN,
            FILE_DIRECTORY_FILE,
        ) {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => open_at(
                &current,
                name,
                access,
                SHARED,
                FILE_OPEN_IF,
                FILE_DIRECTORY_FILE,
            )?,
            opened => opened?,
        };
        verify_directory(&folder)?;
        current = folder;
    }
    Ok(current)
}

fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle is borrowed from a live File and info is initialized.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn set_information(
    file: &File,
    data: *const c_void,
    size: usize,
    class: FILE_INFORMATION_CLASS,
) -> io::Result<()> {
    let mut io_status = IO_STATUS_BLOCK::default();
    // SAFETY: Callers pass a buffer of the requested size and information class.
    // The file was opened synchronously and the buffer outlives this call.
    status(unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut io_status,
            data,
            size as u32,
            class,
        )
    })
}

struct Staged {
    file: File,
    published: bool,
}

impl Staged {
    fn publish(&mut self, parent: &File, destination: &OsStr) -> io::Result<()> {
        let target = name(destination)?;
        let bytes = target.len() * size_of::<u16>();
        let size = (offset_of!(FILE_RENAME_INFORMATION, FileName) + bytes)
            .max(size_of::<FILE_RENAME_INFORMATION>());
        // usize aligns the rename structure's pointer field. The zeroed union
        // sets ReplaceIfExists=false for this no-clobber publication.
        let mut buffer = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let rename = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        // SAFETY: The aligned buffer has space for the fixed fields and exactly
        // the allocated UTF-16 name, which does not need a terminator.
        unsafe {
            (*rename).RootDirectory = parent.as_raw_handle();
            (*rename).FileNameLength = bytes as u32;
            ptr::copy_nonoverlapping(
                target.as_ptr(),
                ptr::addr_of_mut!((*rename).FileName).cast(),
                target.len(),
            );
        }
        set_information(&self.file, rename.cast(), size, FileRenameInformation)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.published {
            let disposition = FILE_DISPOSITION_INFORMATION { DeleteFile: true };
            let _ = set_information(
                &self.file,
                ptr::from_ref(&disposition).cast(),
                size_of::<FILE_DISPOSITION_INFORMATION>(),
                FileDispositionInformation,
            );
        }
    }
}

fn context(stage: &'static str) -> impl FnOnce(io::Error) -> io::Error {
    move |error| io::Error::new(error.kind(), format!("{stage}: {error}"))
}

pub fn save(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let destination = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = directory(folder, true).map_err(context("opening the session folder"))?;
    let temporary = format!(".thencee-{}.partial", Uuid::new_v4());
    let mut staged = Staged {
        file: open_at(
            &parent,
            OsStr::new(&temporary),
            FILE_GENERIC_WRITE | DELETE,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
        )
        .map_err(context("creating a staged session"))?,
        published: false,
    };
    write(&mut staged.file).map_err(context("writing the staged session"))?;
    staged
        .file
        .sync_all()
        .map_err(context("flushing the staged session"))?;

    let current = directory(folder, false).map_err(context("rechecking the session folder"))?;
    if identity(&parent).map_err(context("identifying the session folder"))?
        != identity(&current).map_err(context("identifying the current session folder"))?
    {
        return Err(io::Error::other("the session folder was moved"));
    }
    staged
        .publish(&parent, destination)
        .map_err(context("publishing the session copy"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, process::Command};

    #[test]
    fn publishes_with_a_writable_ancestor_and_keeps_existing_sessions() {
        let root = tempfile::tempdir().unwrap();
        let _writer = OpenOptions::new()
            .access_mode(FILE_ADD_FILE)
            .share_mode(SHARED)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(root.path())
            .unwrap();
        let path = root.path().join("provider/sessions/native.jsonl");
        save(&path, |file| file.write_all(b"original")).unwrap();
        let error = save(&path, |file| file.write_all(b"replacement")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn rejects_a_junction_in_a_provider_path() {
        let root = tempfile::tempdir().unwrap();
        let junction = root.path().join("provider");
        let unrelated = root.path().join("unrelated");
        fs::create_dir(&unrelated).unwrap();
        let setup = Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&unrelated)
            .output()
            .unwrap();
        assert!(
            setup.status.success(),
            "{}",
            String::from_utf8_lossy(&setup.stderr)
        );
        let result = save(&junction.join("sessions/native.jsonl"), |_file| {
            panic!("junction was followed");
        });
        assert!(result
            .unwrap_err()
            .to_string()
            .starts_with("opening the session folder:"));
        assert_eq!(fs::read_dir(&unrelated).unwrap().count(), 0);
    }
}
