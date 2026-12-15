//! Private cache for verified downloads, partitioned by server, account and project.

use crate::{api::MAX_BLOB, files, paths};
use std::{fs, io::Read, path::PathBuf, time::SystemTime};

const LIMIT: u64 = 256 * 1024 * 1024;

pub struct Cache(PathBuf);

pub fn blob_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl Cache {
    pub fn open(server: &str, account: &str, project: &str) -> Option<Self> {
        let root = paths::state_root().ok()?;
        let home = root.parent()?;
        let scope = serde_json::json!([server, account, project]).to_string();
        let cache = root
            .join("blob-cache")
            .join(files::digest(scope.as_bytes()));
        files::safe_directory(home, &cache).ok()?;
        Some(Self(cache))
    }

    pub fn read(&self, hash: &str, size: u64) -> Option<Vec<u8>> {
        if !blob_hash(hash) || size > MAX_BLOB {
            return None;
        }
        let file = self.0.join(hash);
        let metadata = fs::symlink_metadata(&file).ok()?;
        if !metadata.is_file() || metadata.len() != size {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(&file)
            .ok()?
            .take(size + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        orka_sync::blob_matches(&bytes, hash, size).then_some(bytes)
    }

    pub fn write(&self, hash: &str, bytes: &[u8]) {
        if blob_hash(hash) && bytes.len() as u64 <= MAX_BLOB {
            let _ = paths::write_private(&self.0.join(hash), bytes);
        }
    }

    pub fn trim(&self) {
        let Ok(children) = fs::read_dir(&self.0) else {
            return;
        };
        let mut files = children
            .filter_map(|child| {
                let child = child.ok()?;
                if !blob_hash(child.file_name().to_str()?) {
                    return None;
                }
                let metadata = child.metadata().ok()?;
                metadata.is_file().then(|| {
                    (
                        metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                        metadata.len(),
                        child.path(),
                    )
                })
            })
            .collect::<Vec<_>>();
        let mut total = files
            .iter()
            .map(|(_, size, _)| *size)
            .fold(0_u64, u64::saturating_add);
        if total <= LIMIT {
            return;
        }
        files.sort_unstable();
        for (_, size, path) in files {
            if total <= LIMIT {
                break;
            }
            if fs::remove_file(path).is_ok() {
                total = total.saturating_sub(size);
            }
        }
    }
}
