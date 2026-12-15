use crate::db::Result;
use std::{
    fs::{self, Metadata},
    io,
    path::Path,
};

pub(crate) fn lock_is_contended(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
        || cfg!(windows) && error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

pub fn path_identity(path: &Path, metadata: &Metadata) -> std::io::Result<(u64, u64)> {
    #[cfg(windows)]
    {
        let _ = metadata;
        crate::windows_platform::file_identity(path)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok((metadata.dev(), metadata.ino()))
    }
}

pub fn opened_identity(file: &fs::File, metadata: &Metadata) -> std::io::Result<(u64, u64)> {
    #[cfg(windows)]
    {
        let _ = metadata;
        crate::windows_platform::opened_file_identity(file)
    }
    #[cfg(unix)]
    {
        let _ = file;
        path_identity(Path::new(""), metadata)
    }
}

pub fn meta_mode(meta: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.mode()
    }
    #[cfg(not(unix))]
    {
        if meta.permissions().readonly() {
            0o444
        } else {
            0o644
        }
    }
}

pub fn meta_ctime(meta: &Metadata) -> (i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (meta.ctime(), meta.ctime_nsec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.last_write_time() as i64, 0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = meta;
        (0, 0)
    }
}

pub fn set_permissions_owner_rwx(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[allow(dead_code)]
pub fn set_permissions_owner_rw(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs2::FileExt;

    #[test]
    fn classifies_native_file_lock_contention() {
        let lock = tempfile::NamedTempFile::new().unwrap();
        let first = lock.as_file();
        let second = lock.reopen().unwrap();
        FileExt::try_lock_exclusive(first).unwrap();

        for result in [
            FileExt::try_lock_shared(&second),
            FileExt::try_lock_exclusive(&second),
        ] {
            let error = result.unwrap_err();
            #[cfg(windows)]
            assert_eq!(error.raw_os_error(), Some(33));
            assert!(lock_is_contended(&error), "{error}");
        }

        FileExt::unlock(first).unwrap();
        FileExt::try_lock_exclusive(&second).unwrap();
        assert!(!lock_is_contended(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
    }
}
