use crate::{
    db::{self, Result},
    private_cloud, sync,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::io::{Read, Write};

const FORMAT: &str = "orka-transcript-v1";
const PATH: &str = "transcript.json.gz";
const LIMIT: usize = 32_000_000;

pub(crate) fn compact(resource: &Value) -> bool {
    resource["sessionFormat"] == FORMAT
}

pub(crate) fn prepare(resource: &mut Value, records: &[Value], include_tools: bool) -> Result<()> {
    let source = resource["source"]
        .as_str()
        .ok_or("Missing session provider")?;
    let content = private_cloud::transcript(records, source, include_tools)?;
    let bytes = serde_json::to_vec(&content).map_err(|error| error.to_string())?;
    if bytes.len() > LIMIT {
        return Err("This conversation exceeds the limit for compact team sharing.".into());
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&bytes)
        .map_err(|error| error.to_string())?;
    let encoded = encoder.finish().map_err(|error| error.to_string())?;
    if let Some(title) = resource["title"].as_str() {
        resource["title"] = json!(crate::session_redaction::SessionRedactor::text(title));
    }
    resource["sessionFormat"] = json!(FORMAT);
    resource["files"] = json!([{
        "path": PATH, "size": encoded.len(), "hash": db::blob(&encoded)?, "executable": false,
    }]);
    Ok(())
}

fn content(encoded: &[u8], provider: &Value) -> Result<Value> {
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

fn blob(resource: &Value, read: &impl Fn(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let file = &resource["files"][0];
    if file["path"] != PATH || file["size"].as_u64().is_none_or(|size| size > LIMIT as u64) {
        return Err("Missing compact session transcript.".into());
    }
    let bytes = read(
        file["hash"]
            .as_str()
            .ok_or("Missing compact transcript hash")?,
    )?;
    if file["size"].as_u64() != Some(bytes.len() as u64) {
        return Err("Invalid compact transcript size.".into());
    }
    Ok(bytes)
}

pub(crate) fn records(
    resource: &Value,
    read: &impl Fn(&str) -> Result<Vec<u8>>,
) -> Result<Vec<Value>> {
    let bytes = blob(resource, read)?;
    let transcript = content(&bytes, &resource["source"])?;
    let turns = transcript["turns"]
        .as_array()
        .ok_or("Missing conversation")?;
    let mut records = Vec::new();
    // Project into the existing reader's historical message model. These are
    // display records, with no session identity or provider resume metadata.
    for turn in turns {
        let role = turn["role"]
            .as_str()
            .filter(|role| matches!(*role, "user" | "assistant"))
            .ok_or("Invalid conversation role")?;
        let text = turn["text"].as_str().ok_or("Invalid conversation text")?;
        let mut parts = vec![json!({"type":"text","text":text})];
        let mut results = Vec::new();
        for (index, tool) in turn["tools"].as_array().into_iter().flatten().enumerate() {
            let id = format!("compact-{}-{index}", records.len());
            let input = tool["input"].as_str().unwrap_or("");
            parts.push(json!({"type":"tool_use","id":id,"name":tool["name"],
                "input":serde_json::from_str::<Value>(input).unwrap_or_else(|_| json!(input))}));
            results.push(json!({"type":"tool_result","tool_use_id":id,"content":tool["output"],"is_error":tool["isError"]}));
        }
        records.push(json!({"type":role,"message":{"role":role,"content":parts}}));
        if !results.is_empty() {
            records.push(json!({"type":"user","message":{"role":"user","content":results}}));
        }
    }
    Ok(records)
}

pub(crate) fn needs_replacement(resource: &Value, include_tools: bool) -> Result<bool> {
    if !compact(resource) {
        return Ok(true);
    }
    if include_tools {
        return Ok(false);
    }
    let bytes = blob(resource, &db::blob_read)?;
    Ok(content(&bytes, &resource["source"])?["includeToolCalls"] == true)
}

pub(crate) async fn stage(owner: &str, origin: &str, change: &Value, selected: bool) -> Result<()> {
    let resource = &change["resource"];
    let bytes = blob(resource, &db::blob_read)?;
    let transcript = content(&bytes, &resource["source"])?;
    let mut input = json!({
        "projectId":change["projectId"],"deviceId":change["deviceId"],
        "requestId":change["id"],"resourceId":resource["resourceId"],
        "title":resource["title"],"contentEncoding":"gzip-v1","content":STANDARD.encode(bytes),
    });
    if resource["sourceId"].is_string() {
        input["sourceId"] = resource["sourceId"].clone();
    }
    if selected && transcript["includeToolCalls"] == true {
        input["toolDetailsConsent"] = json!("selected");
    }
    let receipt = sync::api_at(
        owner,
        origin,
        "POST",
        "/v2/cloud/team-session-blobs",
        Some(&input),
    )
    .await?;
    if receipt["sessionFormat"] != FORMAT || receipt["file"] != resource["files"][0] {
        return Err("The service returned a different compact session snapshot.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_team_session_round_trips_readable_history_and_has_no_native_identity() {
        let contents = json!({"format":FORMAT,"provider":"codex","turns":[
            {"role":"user","text":"Help verify this"},
            {"role":"assistant","text":"Context verified"},
        ]});
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(contents.to_string().as_bytes()).unwrap();
        let encoded = encoder.finish().unwrap();
        let resource = json!({"sessionFormat":FORMAT,"source":"codex","files":[
            {"path":PATH,"size":encoded.len(),"hash":db::digest(&encoded),"executable":false}
        ]});
        let records = records(&resource, &|_| Ok(encoded.clone())).unwrap();
        let turns = crate::session_presentation::conversation_messages(&records);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].text, "Help verify this");
        assert_eq!(turns[1].text, "Context verified");
        assert!(crate::history::session_identity("codex", &records).is_err());
        let mut corrupt = encoded.clone();
        corrupt.push(0);
        assert!(content(&corrupt, &json!("codex")).is_err());
    }
}
