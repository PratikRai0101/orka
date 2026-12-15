//! Compact Team session encoding shared by Orka and the thencee CLI.
use flate2::bufread::GzDecoder;
use serde_json::Value;
use std::io::Read;

pub const FORMAT: &str = "orka-transcript-v1";
pub const PATH: &str = "transcript.json.gz";
pub const LIMIT: usize = 32_000_000;

pub fn decode(encoded: &[u8], provider: &Value) -> Result<Value, String> {
    if encoded.len() > LIMIT {
        return Err("The compact session exceeds the supported size.".into());
    }
    let mut decoder = GzDecoder::new(encoded);
    let mut decoded = Vec::new();
    decoder
        .by_ref()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut decoded)
        .map_err(|_| "Invalid compact session compression")?;
    if decoded.len() > LIMIT || !decoder.into_inner().is_empty() {
        return Err("Invalid compact session size.".into());
    }
    let value: Value = serde_json::from_slice(&decoded).map_err(|_| "Invalid compact session")?;
    if value["format"] != FORMAT || value["provider"] != *provider || !value["turns"].is_array() {
        return Err("Invalid compact session manifest.".into());
    }
    Ok(value)
}
