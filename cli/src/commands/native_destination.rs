//! Publish a private, complete native copy without replacing an existing file.

#[cfg(unix)]
use std::{fs::File, io, path::Path};

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::{
        fs::{linkat, mkdirat, open, openat, unlinkat, AtFlags, Mode, OFlags},
        io::Errno,
        process::geteuid,
    };
    use std::{os::unix::fs::MetadataExt, path::Component};
    use uuid::Uuid;

    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const PRIVATE_DIR: Mode = Mode::RWXU;
    const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
    const STAGED_FILE: &str = "copy";

    fn directory(path: &Path, create: bool) -> io::Result<File> {
        let mut parts = path.components();
        if parts.next() != Some(Component::RootDir) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut parent = open("/", DIRECTORY, Mode::empty())?;
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            parent = match openat(&parent, name, DIRECTORY, Mode::empty()) {
                Err(Errno::NOENT) if create => {
                    match mkdirat(&parent, name, PRIVATE_DIR) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(error) => return Err(error.into()),
                    }
                    openat(&parent, name, DIRECTORY, Mode::empty())?
                }
                opened => opened?,
            };
        }
        Ok(parent.into())
    }

    struct Stage<'a> {
        parent: &'a File,
        directory: File,
        name: String,
    }

    impl Drop for Stage<'_> {
        fn drop(&mut self) {
            let _ = unlinkat(&self.directory, STAGED_FILE, AtFlags::empty());
            let entry = openat(self.parent, self.name.as_str(), DIRECTORY, Mode::empty())
                .ok()
                .and_then(|file| File::from(file).metadata().ok());
            if let (Ok(held), Some(entry)) = (self.directory.metadata(), entry) {
                if (held.dev(), held.ino()) == (entry.dev(), entry.ino()) {
                    let _ = unlinkat(self.parent, self.name.as_str(), AtFlags::REMOVEDIR);
                }
            }
        }
    }

    pub fn save(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
        let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let parent = directory(folder, true)?;
        let identity = parent.metadata()?;
        if identity.uid() != geteuid().as_raw() || identity.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the session folder must be owned by you and writable only by you",
            ));
        }
        let stage_name = format!(".thencee-{}", Uuid::new_v4());
        mkdirat(&parent, stage_name.as_str(), PRIVATE_DIR)?;
        let stage = Stage {
            parent: &parent,
            directory: openat(&parent, stage_name.as_str(), DIRECTORY, Mode::empty())?.into(),
            name: stage_name,
        };
        let stage_metadata = stage.directory.metadata()?;
        if stage_metadata.uid() != geteuid().as_raw() || stage_metadata.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut file: File = openat(
            &stage.directory,
            STAGED_FILE,
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW,
            PRIVATE_FILE,
        )?
        .into();
        write(&mut file)?;
        file.sync_all()?;

        let current = directory(folder, false)?.metadata()?;
        if (identity.dev(), identity.ino()) != (current.dev(), current.ino()) {
            return Err(io::Error::other("the session folder was moved"));
        }
        // Rechecking is for error reporting. The actual publication is still
        // relative to the original descriptors, even if an ancestor moves.
        linkat(
            &stage.directory,
            STAGED_FILE,
            &parent,
            name,
            AtFlags::empty(),
        )?;
        Ok(())
    }
}

#[cfg(windows)]
#[path = "native_destination_windows.rs"]
mod platform;

pub use platform::save;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, io::Write, os::unix::fs::symlink};

    #[test]
    fn replaced_provider_ancestor_never_receives_the_copy() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let provider = root.join("provider");
        let old = root.join("old");
        let unrelated = root.join("unrelated");
        fs::create_dir_all(unrelated.join("sessions")).unwrap();
        let path = provider.join("sessions/new.jsonl");
        let result = save(&path, |file| {
            fs::rename(&provider, &old)?;
            symlink(&unrelated, &provider)?;
            file.write_all(b"local copy")
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(unrelated.join("sessions")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(old.join("sessions")).unwrap().count(), 0);
    }

    #[test]
    fn existing_native_history_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().canonicalize().unwrap();
        let path = directory.join("existing.jsonl");
        fs::write(&path, b"existing session").unwrap();
        let result = save(&path, |file| file.write_all(b"different session"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"existing session");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    }
}
