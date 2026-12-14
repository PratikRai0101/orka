//! A project's current items, read with the desktop app's pull protocol
//! (`sync::pull` and `sync::apply_event`). thencee keeps no cursor between
//! runs, so every read starts from the beginning.

use crate::api::{self, Api};
use crate::config::Session;
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub struct Snapshot {
    /// Every item the sign-in can read, deleted ones included, by resource ID.
    pub resources: Vec<Value>,
    pub governed: bool,
    pub held_memory: BTreeSet<String>,
}

pub fn fetch(api: &Api, project: &str, session: Option<&Session>) -> Result<Snapshot> {
    let mut resources = BTreeMap::new();
    let mut cursor = 0;
    let mut policy = -1;
    let mut held_memory = BTreeSet::new();
    let governed = loop {
        let path = format!(
            "/v2/sync/pull?projectId={project}&cursor={cursor}&governance=1&policyRevision={policy}"
        );
        let reply = api
            .send(reqwest::Method::GET, &path, None)
            .map_err(|(_, error)| error)?;
        if !(200..300).contains(&reply.status) {
            if let Some(session) = session {
                crate::hook_context::observe(session, Some(project), &reply)?;
            }
            return Err(api::failure(reply.status, &reply.body));
        }
        let page = reply.body;
        // A reset carries every item the account can read now.
        if page["reset"] == true {
            resources.clear();
        }
        for event in page["events"].as_array().ok_or("Invalid event feed")? {
            apply_event(&mut resources, event)?;
        }
        policy = page["policyRevision"].as_i64().unwrap_or(-1);
        if let Some(held) = page["heldMemoryIds"].as_array() {
            held_memory = held
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        if page["hasMore"] != true {
            break page["governed"] == true;
        }
        let next = page["cursor"].as_i64().ok_or("Invalid event feed")?;
        if next <= cursor {
            return Err(Error::failed("The service returned the same updates twice"));
        }
        cursor = next;
    };
    Ok(Snapshot {
        resources: resources.into_values().collect(),
        governed,
        held_memory,
    })
}

/// Mirrors `sync::apply_event` for the item table: an equal or newer revision
/// replaces the stored item, and related events apply the same way.
fn apply_event(resources: &mut BTreeMap<String, Value>, event: &Value) -> Result<()> {
    let resource = &event["resource"];
    let id = resource["resourceId"]
        .as_str()
        .ok_or("Invalid event feed")?;
    if resources.get(id).is_none_or(|current| {
        current["revision"].as_u64().unwrap_or(0) <= resource["revision"].as_u64().unwrap_or(0)
    }) {
        let mut next = resource.clone();
        if next["access"].is_null() {
            if let Some(access) = resources
                .get(id)
                .and_then(|current| current.get("access"))
                .filter(|access| !access.is_null())
            {
                next["access"] = access.clone();
            }
        }
        resources.insert(id.to_owned(), next);
    }
    if let Some(related) = event["related"].as_array() {
        for event in related {
            apply_event(resources, &json!({"resource":event["resource"]}))?;
        }
    }
    Ok(())
}

impl Snapshot {
    /// Mirrors `indexer::scoped_resource_id`: an existing item with the same
    /// kind, path and source keeps its ID.
    pub fn existing_id(&self, kind: &str, path: &str, source: Option<&str>) -> Option<String> {
        self.resources
            .iter()
            .find(|resource| {
                resource["kind"] == kind
                    && resource["logicalPath"] == path
                    && resource["sourceId"].as_str().unwrap_or("") == source.unwrap_or("")
            })
            .and_then(|resource| resource["resourceId"].as_str().map(str::to_owned))
    }

    pub fn get(&self, id: &str) -> Option<&Value> {
        self.resources
            .iter()
            .find(|resource| resource["resourceId"] == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_revisions_win_and_related_events_apply() {
        let mut resources = BTreeMap::new();
        apply_event(
            &mut resources,
            &json!({"resource":{"resourceId":"a","revision":2,"title":"two"}}),
        )
        .unwrap();
        apply_event(
            &mut resources,
            &json!({"resource":{"resourceId":"a","revision":1,"title":"one"},
                "related":[{"resource":{"resourceId":"b","revision":1}}]}),
        )
        .unwrap();
        assert_eq!(resources["a"]["title"], "two");
        assert!(resources.contains_key("b"));
        assert!(apply_event(&mut resources, &json!({"resource":{}})).is_err());
    }
}
