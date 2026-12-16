use super::*;

struct Seed(u64);
impl Seed {
    fn pick<'a, T>(&mut self, options: &'a [T]) -> &'a T {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        &options[(self.0 % options.len() as u64) as usize]
    }
}

fn expected(db: &rusqlite::Connection, resource: &Value) -> (Value, Value) {
    let id = resource["resourceId"].as_str().unwrap();
    let fork = crate::session_forks::info(db, id).unwrap();
    if !fork.is_null() {
        return (fork, Value::Null);
    }
    let child = crate::session_forks::resumable(db, resource).unwrap();
    (
        Value::Null,
        child.map_or(Value::Null, |child| child["resourceId"].clone()),
    )
}

#[test]
fn listing_sessions_finds_the_same_local_fork_as_resuming_each_one() {
    let mut found = 0;
    for round in 1..=16u64 {
        let f = Fixture::new();
        let user = db::get(&f.db, "user").unwrap();
        let projects = [f.project["id"].as_str().unwrap().to_owned(), "other".into()];
        let ids: Vec<String> = (0..80)
            .map(|n| {
                if n % 5 == 0 {
                    uuid::Uuid::new_v4().to_string().to_uppercase()
                } else {
                    uuid::Uuid::new_v4().to_string()
                }
            })
            .collect();
        let mut seed = Seed(round.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        for id in &ids {
            let project = seed
                .pick(&[&projects[0], &projects[0], &projects[1]])
                .to_string();
            let source = *seed.pick(&["claude", "codex"]);
            let parent = seed.pick(&ids[..6]).clone();
            let path_parent = if *seed.pick(&[true, false]) {
                parent.to_uppercase()
            } else {
                parent.clone()
            };
            let path_source = *seed.pick(&[source, source, "CLAUDE", "codex"]);
            let logical_path = seed
                .pick(&[
                    format!("{path_source}/forks/{path_parent}/desktop/{id}"),
                    format!("{path_source}/forks/{path_parent}"),
                    format!("{path_source}/forks/{path_parent}x/terminal/{id}"),
                    format!("{source}/{id}"),
                ])
                .clone();
            let mut resource = json!({
                "resourceId":id,"projectId":project,"kind":"session","source":source,
                "logicalPath":logical_path,"revision":1,"files":[],
                "owner":seed.pick(&[user.clone(), user.clone(), json!("someone-else")]).clone(),
                "updatedAt":*seed.pick(&["2026-11-01T00:00:00Z","2026-11-02T00:00:00Z","2026-11-02T00:00:00Z"]),
            });
            if let Some(deleted) = seed.pick(&[Some(false), Some(false), Some(true), None]) {
                resource["deleted"] = json!(deleted);
            }
            if let Some(source_id) = seed.pick(&[None, None, Some(""), Some("a")]) {
                resource["sourceId"] = json!(source_id);
            }
            db::upsert(&f.db, "resources", id, &project, &resource).unwrap();
            if *seed.pick(&[true, false, false]) {
                db::set(
                    &f.db,
                    &format!("sessionFork:{id}"),
                    &json!({"parentId":seed.pick(&ids[..6]),"createdAt":*seed.pick(&["2026-10-01T00:00:00Z","2026-12-01T00:00:00Z"])}),
                )
                .unwrap();
            }
            if let Some(native) = seed.pick(&[None, Some(Value::Null), Some(json!("native"))]) {
                db::upsert(
                    &f.db,
                    "bindings",
                    id,
                    &project,
                    &json!({"nativeId":native,"paths":[]}),
                )
                .unwrap();
            }
        }
        let mut resources = db::rows(&f.db, "SELECT value FROM resources", &[]).unwrap();
        let oracle: Vec<_> = resources.iter().map(|r| expected(&f.db, r)).collect();
        crate::session_forks::annotate(&f.db, &mut resources).unwrap();
        found += oracle.iter().filter(|(_, child)| !child.is_null()).count();
        for (resource, (fork, child)) in resources.iter().zip(oracle) {
            assert_eq!(resource["fork"], fork, "round {round}: {resource}");
            assert_eq!(resource["localForkId"], child, "round {round}: {resource}");
        }
    }
    assert!(found >= 8, "only {found} sessions had a local fork");
}
