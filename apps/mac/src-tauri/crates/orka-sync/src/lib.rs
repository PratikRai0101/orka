//! Sync operations shared by the desktop engine and the thencee CLI.

pub mod compact_session;
pub mod native_session;
pub mod session_redaction;
pub mod skill_scripts;

pub const BLOB_VERIFICATION_ERROR: &str = "Downloaded blob failed verification";

/// A response or cache entry can supply a blob only if its exact bytes match
/// the manifest. The caller controls transport, read limits and file storage.
pub fn blob_matches(bytes: &[u8], hash: &str, size: u64) -> bool {
    bytes.len() as u64 == size && orka_core::digest(bytes) == hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_requires_both_size_and_digest() {
        let hash = orka_core::digest(b"note");
        assert!(blob_matches(b"note", &hash, 4));
        assert!(!blob_matches(b"note", &hash, 5));
        assert!(!blob_matches(b"edit", &hash, 4));
    }
}
