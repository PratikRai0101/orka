use crate::{
    db::{self, Result},
    private_cloud, sync,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const FORMAT: &str = "orka-transcript-v1";
const PATH: &str = "transcript.json.gz";
const LIMIT: usize = 32_000_000;

pub(crate) fn compact(resource: &Value) -> bool {
    resource["sessionFormat"] == FORMAT
}

pub(crate) fn prepare(
    resource: &mut Value,
    records: &[Value],
    include_tools: bool,
    file_source: Option<(&rusqlite::Connection, &Value)>,
) -> Result<()> {
    let source = resource["source"]
        .as_str()
        .ok_or("Missing session provider")?;
    let mut content = private_cloud::transcript(records, source, include_tools)?;
    if let Some((db, project_source)) = file_source {
        let files = touched_files(db, project_source, records, source)?;
        if !files.is_empty() {
            content["files"] = json!(files);
        }
    }
    let bytes = transcript_bytes(content, LIMIT)?;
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

fn transcript_bytes(mut content: Value, limit: usize) -> Result<Vec<u8>> {
    let encode = |value: &Value| serde_json::to_vec(value).map_err(|error| error.to_string());
    let mut bytes = encode(&content)?;
    if bytes.len() > limit
        && content
            .as_object_mut()
            .and_then(|fields| fields.remove("files"))
            .is_some()
    {
        bytes = encode(&content)?;
    }
    if bytes.len() > limit {
        return Err("This conversation exceeds the limit for compact team sharing.".into());
    }
    Ok(bytes)
}

const FILE_LIMIT: usize = 1000;

fn checkout_root(db: &rusqlite::Connection, source: &Value, cwd: &Path) -> Option<PathBuf> {
    let root = Path::new(source["path"].as_str()?);
    if cwd.starts_with(root) {
        return Some(root.to_owned());
    }
    let sources = crate::worktrees::session_sources(db, source).ok()?;
    let home = crate::worktrees::home().ok()?;
    let scope = crate::worktrees::SessionScope::new(db, source, root, &sources, &home)
        .ok()?
        .read_only();
    let checkout = scope.checkout_scope(cwd)?;
    (!checkout.historical).then_some(checkout.scope)
}

// Only paths relative to a connected checkout belong in the shared file list.
fn touched_files(
    db: &rusqlite::Connection,
    source: &Value,
    records: &[Value],
    provider: &str,
) -> Result<Vec<String>> {
    let Some(cwd) = crate::session_translation::resume_cwd(provider, records) else {
        return Ok(Vec::new());
    };
    let Some(root) = checkout_root(db, source, &cwd) else {
        return Ok(Vec::new());
    };
    let mut files = Vec::<String>::new();
    for turn in crate::handoffs::transcript(records, true)? {
        for tool in turn.tools {
            for path in tool_paths(&tool.input) {
                let path = cwd.join(path);
                let Ok(relative) = path.strip_prefix(&root) else {
                    continue;
                };
                let Some(text) = relative.to_str() else {
                    continue;
                };
                if text.len() > 1024
                    || text.split('/').any(|part| matches!(part, "" | "." | ".."))
                    || crate::packages::safe_relative(text).is_err()
                    || crate::session_redaction::SessionRedactor::text(text) != text
                    || files.iter().any(|known| known == text)
                {
                    continue;
                }
                files.push(text.to_owned());
                if files.len() == FILE_LIMIT {
                    return Ok(files);
                }
            }
        }
    }
    Ok(files)
}

fn tool_paths(input: &str) -> Vec<String> {
    if let Ok(Value::Object(arguments)) = serde_json::from_str::<Value>(input) {
        return ["file_path", "path", "notebook_path"]
            .iter()
            .filter_map(|key| arguments.get(*key)?.as_str())
            .map(str::to_owned)
            .collect();
    }
    input
        .lines()
        .filter_map(|line| {
            ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
        })
        .map(|path| path.trim().to_owned())
        .collect()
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

pub(crate) fn needs_replacement(
    resource: &Value,
    include_tools: bool,
    include_files: bool,
) -> Result<bool> {
    if !compact(resource) {
        return Ok(true);
    }
    if include_tools && include_files {
        return Ok(false);
    }
    let bytes = blob(resource, &db::blob_read)?;
    let transcript = content(&bytes, &resource["source"])?;
    Ok((!include_tools && transcript["includeToolCalls"] == true)
        || (!include_files && transcript.get("files").is_some()))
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
    fn file_list_does_not_prevent_sharing_a_conversation_near_the_size_limit() {
        let conversation = json!({"turns":[{"role":"assistant","text":"Context verified"}]});
        let original = serde_json::to_vec(&conversation).unwrap();
        let mut with_files = conversation.clone();
        with_files["files"] = json!(["src/fixture.rs"]);
        assert_eq!(
            transcript_bytes(with_files.clone(), original.len()).unwrap(),
            original
        );
        assert!(transcript_bytes(with_files, original.len() - 1).is_err());
        assert_eq!(
            transcript_bytes(conversation, original.len()).unwrap(),
            original
        );
    }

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

    #[test]
    fn touched_files_stay_relative_to_the_checkout_without_tool_output() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let source = json!({"path":"/work/app"});
        let tool = |id: &str, name: &str, input: Value| {
            json!({"type":"assistant","sessionId":"s","cwd":"/work/app/sub","message":{"role":"assistant",
                "content":[{"type":"tool_use","id":id,"name":name,"input":input}]}})
        };
        let records = vec![
            json!({"type":"user","sessionId":"s","cwd":"/work/app/sub","message":{"role":"user","content":"Fix the parser"}}),
            tool("1", "Read", json!({"file_path":"/work/app/src/parse.rs"})),
            tool(
                "2",
                "Edit",
                json!({"file_path":"/work/app/src/parse.rs","old_string":"a","new_string":"b"}),
            ),
            tool(
                "3",
                "Read",
                json!({"file_path":"/Users/someone/.ssh/config"}),
            ),
            tool(
                "4",
                "Write",
                json!({"file_path":"../outside.txt","content":"x"}),
            ),
            tool(
                "5",
                "apply_patch",
                json!("*** Begin Patch\n*** Add File: tests/parse_test.rs\n+ok\n*** End Patch"),
            ),
            tool("6", "Bash", json!({"command":"cat /work/app/secret.env"})),
            tool("7", "Read", json!({"file_path":"broken\\path.rs"})),
            tool("8", "Read", json!({"file_path":"broken\npath.rs"})),
            tool("9", "Read", json!({"file_path":"src//invalid.rs"})),
            json!({"type":"assistant","sessionId":"s","cwd":"/work/app/sub","message":{"role":"assistant","content":"Done"}}),
        ];
        assert_eq!(
            touched_files(&db, &source, &records, "claude").unwrap(),
            vec!["src/parse.rs", "sub/tests/parse_test.rs"]
        );
        let mut resource = json!({"source":"claude","title":"Fix the parser"});
        prepare(&mut resource, &records, false, Some((&db, &source))).unwrap();
        let bytes = blob(&resource, &db::blob_read).unwrap();
        let shared = content(&bytes, &json!("claude")).unwrap();
        assert_eq!(
            shared["files"],
            json!(["src/parse.rs", "sub/tests/parse_test.rs"])
        );
        assert_eq!(shared["includeToolCalls"], false);
        assert!(!shared.to_string().contains("old_string"));
        assert!(needs_replacement(&resource, false, false).unwrap());
        assert!(!needs_replacement(&resource, false, true).unwrap());
        let mut older = json!({"source":"claude","title":"Fix the parser"});
        prepare(&mut older, &records, false, None).unwrap();
        let bytes = blob(&older, &db::blob_read).unwrap();
        assert!(content(&bytes, &json!("claude"))
            .unwrap()
            .get("files")
            .is_none());
    }
}
