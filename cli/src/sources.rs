//! Which project and repository source a checkout belongs to. Mirrors the
//! desktop app's `sources.rs` (`linked_keys`, `matches_pin`, `check_pin`,
//! `check_link`, `same_repository`, `checkout_source_match`) and
//! `onboarding::matching_source`. Service rows have no local folder, so the
//! rules that compare saved folder paths never apply here.

use crate::error::{Error, Result};
pub use orka_core::sources::is_active_source as is_active;
use orka_core::sources::{has_repository, key_for_remote, linked_keys, matches_pin};
use serde_json::Value;
use std::path::Path;

/// Mirrors `onboarding::project_review`'s filter: projects a checkout can use.
pub fn available(project: &Value) -> bool {
    project["archivedAt"].is_null()
        && project["deletedAt"].is_null()
        && project["purged"] != true
        && project["revoked"] != true
        && project["detachedAt"].is_null()
}

/// Mirrors `sources::check_pin`, as a yes or no.
fn pin_matches(source: &Value, remotes: &Result<Vec<String>>) -> bool {
    let Some(pinned) = source["remoteKey"].as_str() else {
        return true;
    };
    remotes
        .as_ref()
        .is_ok_and(|keys| matches_pin(pinned, &source["repository"], keys))
}

/// Mirrors `sources::check_link`, as a yes or no.
fn link_matches(repository: &Value, remotes: &Result<Vec<String>>) -> bool {
    let Some(url) = repository["cloneUrl"].as_str() else {
        return true;
    };
    let Ok(keys) = remotes else {
        return false;
    };
    key_for_remote(url).is_some() && linked_keys(repository).iter().any(|key| keys.contains(key))
}

/// Mirrors `sources::same_repository`.
pub fn same_repository(source: &Value, remotes: &Result<Vec<String>>) -> bool {
    has_repository(source)
        && pin_matches(source, remotes)
        && link_matches(&source["repository"], remotes)
}

/// Whether a project is a candidate for a checkout: the project's own remote
/// key, as `onboarding::project_review` suggests, or one of its repositories.
pub fn matches_checkout(
    project: &Value,
    primary: Option<&str>,
    remotes: &Result<Vec<String>>,
) -> bool {
    (primary.is_some() && project["remoteKey"].as_str() == primary)
        || project["sources"].as_array().is_some_and(|sources| {
            sources
                .iter()
                .any(|source| is_active(source) && same_repository(source, remotes))
        })
}

pub struct SourceMatch<'a> {
    pub source: Option<&'a Value>,
    pub remote_mismatch: bool,
}

/// Like `matching_source`, but when the checkout's Git remote doesn't match
/// the team's repository it falls back to a uniquely named or single active
/// source with `remote_mismatch: true` so linking warns instead of blocking.
pub fn matching_source_or_mismatch<'a>(
    project: &'a Value,
    root: &Path,
    remotes: &Result<Vec<String>>,
) -> Result<SourceMatch<'a>> {
    match matching_source(project, root, remotes) {
        Ok(source) => Ok(SourceMatch {
            source,
            remote_mismatch: false,
        }),
        Err(error) => {
            if remotes.is_err() {
                return Err(error);
            }
            let Some(sources) = project["sources"].as_array() else {
                return Err(error);
            };
            let active: Vec<&Value> = sources.iter().filter(|source| is_active(source)).collect();
            if active.iter().any(|source| same_repository(source, remotes)) {
                return Err(error);
            }
            let name = root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut named = active
                .iter()
                .filter(|source| source["name"] == name.as_str() && source["path"].is_null());
            if let (Some(source), None) = (named.next(), named.next()) {
                if has_repository(source) {
                    return Ok(SourceMatch {
                        source: Some(source),
                        remote_mismatch: true,
                    });
                }
            }
            if let [only] = active.as_slice() {
                if has_repository(only) {
                    return Ok(SourceMatch {
                        source: Some(only),
                        remote_mismatch: true,
                    });
                }
            }
            Err(error)
        }
    }
}

/// The project source a checkout belongs to, as `onboarding::matching_source`
/// picks it. `None` means the project has no repository sources at all.
pub fn matching_source<'a>(
    project: &'a Value,
    root: &Path,
    remotes: &Result<Vec<String>>,
) -> Result<Option<&'a Value>> {
    let Some(sources) = project["sources"].as_array() else {
        return Ok(None);
    };
    let active: Vec<&Value> = sources.iter().filter(|source| is_active(source)).collect();
    if active.is_empty() {
        return Ok(None);
    }
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let project_name = project["name"].as_str().unwrap_or("this project");
    let mut repository = active
        .iter()
        .filter(|source| same_repository(source, remotes));
    if let Some(source) = repository.next() {
        return match repository.next() {
            Some(_) => Err(Error::failed(format!(
                "Several repositories in {project_name} match this checkout. Ask a project owner to remove the duplicate in Orka."
            ))),
            None => Ok(Some(source)),
        };
    }
    let mut named = active
        .iter()
        .filter(|source| source["name"] == name.as_str() && source["path"].is_null());
    match (named.next(), named.next()) {
        (Some(_), Some(_)) => Err(Error::failed(format!(
            "Several repositories in {project_name} are named “{name}”, and none matches this checkout's Git remote."
        ))),
        (Some(source), None) if has_repository(source) => Err(Error::failed(format!(
            "“{name}” in {project_name} points to a different Git repository than this checkout."
        ))),
        (Some(source), None) => Ok(Some(source)),
        (None, _) => {
            let mut remaining = sources.iter().filter(|source| source["removedAt"].is_null());
            match (remaining.next(), remaining.next()) {
                (Some(source), None)
                    if source["remoteKey"].is_null() && source["repository"].is_null() =>
                {
                    Ok(Some(source))
                }
                _ => Err(Error::failed(format!(
                    "This checkout doesn't match any repository in {project_name}. A project owner can add it as a source in Orka."
                ))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(url: &str) -> String {
        key_for_remote(url).unwrap()
    }

    #[test]
    fn repositories_match_by_remote() {
        let remotes = Ok(vec![key("git@github.com:org/app.git")]);
        let pinned = json!({"id":"a","name":"app","remoteKey":key("https://github.com/org/app")});
        let linked = json!({"id":"b","name":"web","repository":{"cloneUrl":"https://github.com/org/web.git","previousCloneUrls":["https://github.com/org/app.git"]}});
        let other = json!({"id":"c","name":"api","remoteKey":key("https://github.com/org/api")});
        assert!(same_repository(&pinned, &remotes));
        assert!(same_repository(&linked, &remotes));
        assert!(!same_repository(&other, &remotes));
        assert!(!same_repository(&pinned, &Err(Error::failed("unreadable"))));
        assert!(!same_repository(
            &json!({"id":"d","name":"plain"}),
            &remotes
        ));
    }

    #[test]
    fn sources_resolve_like_onboarding() {
        let remotes = Ok(vec![key("https://github.com/org/app")]);
        let root = Path::new("/code/app");
        let project = json!({"name":"Team","sources":[
            {"id":"old","name":"app","remoteKey":key("https://github.com/org/app"),"removedAt":"2026-01-01"},
            {"id":"api","name":"api","remoteKey":key("https://github.com/org/api")},
            {"id":"app","name":"app","remoteKey":key("https://github.com/org/app")},
        ]});
        assert_eq!(
            matching_source(&project, root, &remotes).unwrap().unwrap()["id"],
            "app"
        );

        // A source with no repository and the checkout's folder name.
        let named = json!({"name":"Team","sources":[{"id":"n","name":"app"},{"id":"api","name":"api","remoteKey":key("https://github.com/org/api")}]});
        assert_eq!(
            matching_source(&named, root, &remotes).unwrap().unwrap()["id"],
            "n"
        );

        // The only source, with no repository, whatever its name.
        let single = json!({"name":"Team","sources":[{"id":"s","name":"other"}]});
        assert_eq!(
            matching_source(&single, root, &remotes).unwrap().unwrap()["id"],
            "s"
        );

        let unmatched = json!({"name":"Team","sources":[{"id":"api","name":"api","remoteKey":key("https://github.com/org/api")}]});
        assert!(matching_source(&unmatched, root, &remotes).is_err());

        let different = json!({"name":"Team","sources":[{"id":"x","name":"app","remoteKey":key("https://github.com/org/other")},{"id":"y","name":"y"}]});
        assert!(matching_source(&different, root, &remotes)
            .unwrap_err()
            .message
            .contains("different Git repository"));

        assert!(matching_source(&json!({"sources":[]}), root, &remotes)
            .unwrap()
            .is_none());
    }

    #[test]
    fn candidates_use_project_and_source_keys() {
        let primary = key("https://github.com/org/app");
        let remotes = Ok(vec![primary.clone()]);
        let by_project = json!({"remoteKey":primary,"sources":[]});
        let by_source = json!({"remoteKey":null,"sources":[{"id":"s","remoteKey":primary}]});
        let removed = json!({"sources":[{"id":"s","remoteKey":primary,"removedAt":"2026-01-01"}]});
        assert!(matches_checkout(&by_project, Some(&primary), &remotes));
        assert!(matches_checkout(&by_source, Some(&primary), &remotes));
        assert!(!matches_checkout(&removed, Some(&primary), &remotes));
        assert!(available(&json!({"id":"p"})));
        assert!(!available(&json!({"archivedAt":"2026-01-01"})));
    }

    #[test]
    fn mismatch_fallback_preserves_duplicate_and_unreadable_guards() {
        let app_key = key("https://github.com/org/app");
        let fork_key = key("https://github.com/member/fork");
        let root = Path::new("/code/app");

        // Duplicate active sources matching the checkout's remote must still error.
        let duplicates = json!({"name":"Team","sources":[
            {"id":"a","name":"app","remoteKey":app_key},
            {"id":"b","name":"app-dup","remoteKey":app_key},
        ]});
        assert!(
            matching_source_or_mismatch(&duplicates, root, &Ok(vec![app_key.clone()])).is_err()
        );

        // Unreadable Git remotes must never fall back to remote_mismatch.
        let single = json!({"name":"Team","sources":[{"id":"a","name":"app","remoteKey":app_key}]});
        assert!(
            matching_source_or_mismatch(&single, root, &Err(Error::failed("unreadable"))).is_err()
        );

        // Exact match returns remote_mismatch: false.
        let exact = matching_source_or_mismatch(&single, root, &Ok(vec![app_key.clone()])).unwrap();
        assert!(!exact.remote_mismatch);
        assert_eq!(exact.source.unwrap()["id"], "a");

        // Mismatched remote on a single-source project returns remote_mismatch: true.
        let mismatched =
            matching_source_or_mismatch(&single, Path::new("/code/other"), &Ok(vec![fork_key]))
                .unwrap();
        assert!(mismatched.remote_mismatch);
        assert_eq!(mismatched.source.unwrap()["id"], "a");
    }
}
