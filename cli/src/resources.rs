//! Identifiers, hashes and payloads that the service and the desktop app depend
//! on. Each function mirrors the app function named in its comment byte for byte.
//! serde_json is built without `preserve_order`, as in the app, so objects
//! serialize with sorted keys and the hashes match.

use crate::error::{Error, Result};
use crate::files::digest;
use serde_json::{json, Value};
use uuid::Uuid;

/// Mirrors `indexer::resource_id`.
pub fn resource_id(namespace: &str, kind: &str, path: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("orka:{namespace}:{kind}:{path}").as_bytes(),
    )
    .to_string()
}

/// The namespace `sources::resource_id` uses: the project, or the project and
/// source when they differ.
pub fn namespace(project: &str, source: Option<&str>) -> String {
    source
        .filter(|source| *source != project)
        .map(|source| format!("{project}:{source}"))
        .unwrap_or_else(|| project.to_owned())
}

/// Mirrors `governance::protected`: skills and instruction files.
pub fn protected(resource: &Value) -> bool {
    resource["kind"] == "skill"
        || (resource["kind"] == "memory"
            && resource["logicalPath"]
                .as_str()
                .is_some_and(|path| path.starts_with("instructions/")))
}

/// Mirrors `memory_upload_review::learned` for a selected share: a memory that
/// isn't an instruction file and isn't a deletion.
pub fn learned(resource: &Value) -> bool {
    resource["kind"] == "memory" && !protected(resource) && resource["deleted"] != true
}

/// Mirrors the new-promotion branch of `context_sharing::publication_id`. The
/// app also reuses ids from its local drafts, which the CLI never has.
pub fn publication_id(project: &str, resource: &Value) -> String {
    let original = resource["resourceId"].as_str().unwrap_or_default();
    if resource["kind"] == "memory" && resource["source"] != "shared" {
        return Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!(
                "selected-memory:{}:{}",
                json!(project),
                resource["resourceId"]
            )
            .as_bytes(),
        )
        .to_string();
    }
    original.to_owned()
}

/// Mirrors `context_sharing::publication_resource`: a tool's own memory is
/// shared as curated knowledge with its own identity.
pub fn publication_resource(project: &str, resource: &Value) -> Value {
    let id = publication_id(project, resource);
    let mut resource = resource.clone();
    if resource["kind"] == "memory" && resource["source"] != "shared" {
        resource["memory"] = json!({"topic":resource["title"].as_str().unwrap_or("Shared memory").chars().take(160).collect::<String>(),"scope":"","provider":resource["source"],"supersedes":[]});
        resource["resourceId"] = json!(id);
        if let Some(sources) = resource["contextSources"].as_array_mut() {
            sources.retain(|source| source != &id);
        }
        resource["source"] = json!("shared");
        resource["logicalPath"] = json!(format!("knowledge/{id}.md"));
    }
    resource
}

/// Mirrors the change id in `selective_sharing::preview_from_local_with_progress`.
/// Retrying an unchanged snapshot reuses it, so the service sees one request.
pub fn change_id(
    account: &str,
    service: &str,
    project: &str,
    resource: &Value,
    base: u64,
) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        json!({"account":account,"service":service,"project":project,"resource":resource,"base":base})
            .to_string()
            .as_bytes(),
    )
    .to_string()
}

/// Mirrors the change in `selective_sharing::preview_from_local_with_progress`.
pub fn change(id: &str, project: &str, device: &str, base: u64, resource: &Value) -> Value {
    json!({"version":2,"id":id,"projectId":project,"deviceId":device,"baseRevision":base,"resource":resource})
}

/// Mirrors `db::payload_hash` without the legacy review branch,
/// which only applies to shares the app queued before reviews existed.
pub fn payload_hash(change: &Value, require_approval: bool) -> String {
    if require_approval {
        digest(
            json!(["submit-for-approval", change])
                .to_string()
                .as_bytes(),
        )
    } else {
        digest(change.to_string().as_bytes())
    }
}

/// Mirrors `plans::MAX_SIZE`.
pub const PLAN_MAX_SIZE: u64 = 1_000_000;

/// Mirrors `plans::title`.
pub fn plan_title(text: &str, fallback: &str) -> String {
    text.lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("# ")
                .map(str::trim)
                .filter(|title| !title.is_empty())
        })
        .unwrap_or(fallback)
        .chars()
        .take(256)
        .collect()
}

/// Mirrors `plans::content`: the manifest entry for a plan's bytes.
pub fn plan_content(bytes: &[u8]) -> Result<Value> {
    if bytes.len() as u64 > PLAN_MAX_SIZE
        || std::str::from_utf8(bytes).is_err()
        || bytes.contains(&0)
    {
        return Err(Error::failed(
            "Plans must be UTF-8 Markdown of at most 1 MB",
        ));
    }
    Ok(json!({"path":"content.md","hash":digest(bytes),"size":bytes.len(),"executable":false}))
}

/// Mirrors `plans::SOURCES`: the assistants whose shared plans the app reads.
pub const PLAN_SOURCES: [&str; 5] = ["codex", "claude", "pi", "opencode", "antigravity"];

/// Mirrors `plans::unknown_source`: a plan from an assistant the app doesn't
/// know. The app keeps it without writing a file or recording an error, so a
/// later version can install it. A deletion always applies.
pub fn plan_unknown_source(resource: &Value) -> bool {
    resource["deleted"] != true
        && resource["source"]
            .as_str()
            .is_some_and(|source| !PLAN_SOURCES.contains(&source))
}

/// Mirrors `plans::validate_manifest`.
pub fn validate_plan_manifest(resource: &Value) -> Result<()> {
    let files = resource["files"].as_array().ok_or("Missing plan files")?;
    // A deletion writes nothing, so it settles a plan whatever its source or path.
    if resource["deleted"] == true {
        return if files.is_empty() {
            Ok(())
        } else {
            Err(Error::failed("Invalid plan deletion"))
        };
    }
    let source = resource["source"].as_str().ok_or("Missing plan source")?;
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing plan path")?;
    crate::files::safe_relative(logical)?;
    if !PLAN_SOURCES.contains(&source)
        || !logical.starts_with(&format!("{source}/"))
        || !logical.to_ascii_lowercase().ends_with(".md")
    {
        return Err(Error::failed("Invalid plan source or path"));
    }
    if files.len() != 1
        || files[0]["path"] != "content.md"
        || files[0]["executable"] != false
        || files[0]["size"]
            .as_u64()
            .is_none_or(|size| size > PLAN_MAX_SIZE)
    {
        return Err(Error::failed("Invalid plan manifest"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
    const SOURCE: &str = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";

    #[test]
    fn resource_ids_follow_the_source_namespace() {
        assert_eq!(namespace(PROJECT, None), PROJECT);
        assert_eq!(namespace(PROJECT, Some(PROJECT)), PROJECT);
        assert_eq!(
            namespace(PROJECT, Some(SOURCE)),
            format!("{PROJECT}:{SOURCE}")
        );
        let id = resource_id(&namespace(PROJECT, Some(SOURCE)), "skill", "review");
        assert_eq!(
            id,
            Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("orka:{PROJECT}:{SOURCE}:skill:review").as_bytes()
            )
            .to_string()
        );
    }

    #[test]
    fn instruction_files_are_protected() {
        assert!(protected(
            &json!({"kind":"memory","logicalPath":"instructions/AGENTS.md"})
        ));
        assert!(protected(&json!({"kind":"skill","logicalPath":"review"})));
        assert!(!protected(
            &json!({"kind":"memory","logicalPath":"knowledge/x.md"})
        ));
        assert!(learned(
            &json!({"kind":"memory","logicalPath":"claude/a.md","deleted":false})
        ));
    }

    #[test]
    fn plan_titles_use_the_first_heading() {
        assert_eq!(plan_title("intro\n#  Ship it \n", "fallback"), "Ship it");
        assert_eq!(plan_title("no heading", "fallback"), "fallback");
        assert!(plan_content(b"bad\0bytes").is_err());
        assert!(validate_plan_manifest(
            &json!({"source":"claude","logicalPath":"codex/files/a.md","files":[],"deleted":false})
        )
        .is_err());
    }

    #[test]
    fn plans_from_other_assistants_follow_the_app() {
        let content = json!([{"path":"content.md","hash":"h","size":1,"executable":false}]);
        let plan = |source: &str, logical: &str, deleted: bool| json!({"source":source,"logicalPath":logical,"files":if deleted { json!([]) } else { content.clone() },"deleted":deleted});
        assert!(validate_plan_manifest(&plan("pi", "pi/plans/release.md", false)).is_ok());
        assert!(!plan_unknown_source(&plan(
            "pi",
            "pi/plans/release.md",
            false
        )));
        // An assistant the app doesn't know is left alone, not reported.
        let cursor = plan("cursor", "cursor/files/idea.md", false);
        assert!(plan_unknown_source(&cursor));
        assert!(validate_plan_manifest(&cursor).is_err());
        // A deletion settles a plan whatever its source or path.
        let deleted = plan("cursor", "elsewhere.txt", true);
        assert!(!plan_unknown_source(&deleted));
        assert!(validate_plan_manifest(&deleted).is_ok());
    }
}
