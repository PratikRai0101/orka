//! Repository identity shared by desktop and checkout sync.

use crate::digest;
use serde_json::Value;
use url::Url;

pub fn normalize_remote(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_end_matches('/').trim_end_matches(".git");
    let url = if raw.contains("://") {
        Url::parse(raw).ok()?
    } else {
        let (host, path) = raw.split_once(':')?;
        Url::parse(&format!("ssh://{}/{}", host.rsplit('@').next()?, path)).ok()?
    };
    if !["https", "http", "ssh", "git"].contains(&url.scheme()) {
        return None;
    }
    let mut host = url.host_str()?.to_lowercase();
    let path = url.path().trim_matches('/').trim_end_matches(".git");
    let path = if host == "github.com" {
        path.to_lowercase()
    } else {
        path.to_string()
    };
    if let Some(port) = url
        .port()
        .filter(|port| !matches!((url.scheme(), *port), ("ssh", 22) | ("git", 9418)))
    {
        host = format!("{host}:{port}");
    }
    if path.is_empty() {
        return None;
    }
    Some(format!("{host}/{path}"))
}

pub fn key_for_remote(url: &str) -> Option<String> {
    normalize_remote(url).map(|value| digest(format!("orka-remote-v1:{value}").as_bytes()))
}

pub fn linked_keys(repository: &Value) -> Vec<String> {
    repository["cloneUrl"]
        .as_str()
        .into_iter()
        .chain(
            repository["previousCloneUrls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .filter_map(key_for_remote)
        .collect()
}

pub fn matches_pin(pinned: &str, repository: &Value, keys: &[String]) -> bool {
    if repository["cloneUrl"].is_string() {
        let linked = linked_keys(repository);
        linked.iter().any(|key| key == pinned) && linked.iter().any(|key| keys.contains(key))
    } else {
        keys.iter().any(|key| key == pinned)
    }
}

pub fn has_repository(source: &Value) -> bool {
    source["remoteKey"].is_string() || source["repository"]["cloneUrl"].is_string()
}

pub fn is_active_source(source: &Value) -> bool {
    source["removedAt"].is_null() && source["mergedIntoSourceId"].is_null()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renamed_repository_requires_the_pin_and_checkout_to_match_the_same_link() {
        let repository = json!({
            "cloneUrl": "https://github.com/Example/NewName",
            "previousCloneUrls": ["https://github.com/Example/OldName"],
        });
        let old = key_for_remote("git@github.com:example/oldname.git").unwrap();
        let new = key_for_remote("ssh://git@github.com:22/example/newname.git").unwrap();
        let unrelated = key_for_remote("https://github.com/Example/Unrelated").unwrap();
        assert!(matches_pin(&old, &repository, std::slice::from_ref(&new)));
        assert!(!matches_pin(
            &old,
            &repository,
            std::slice::from_ref(&unrelated)
        ));
        assert!(!matches_pin(&unrelated, &repository, &[new]));
    }
}
