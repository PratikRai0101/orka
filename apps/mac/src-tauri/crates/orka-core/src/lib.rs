//! Portable rules for identifying and validating the data Orka syncs.

pub mod checkout;
pub mod paths;
pub mod sources;

use sha2::{Digest, Sha256};

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
