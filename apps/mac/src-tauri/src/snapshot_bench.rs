use super::*;
use std::time::Instant;

fn seed(f: &Fixture, sessions: usize, memories: usize) {
    let project = f.project["id"].as_str().unwrap().to_owned();
    let user = db::get(&f.db, "user").unwrap();
    let tx = f.db.unchecked_transaction().unwrap();
    for i in 0..sessions + memories {
        let id = uuid::Uuid::new_v4().to_string();
        let session = i < sessions;
        let files: Vec<_> = (0..if session { 2 } else { 1 })
            .map(|n| json!({"path":format!("part-{n}.jsonl"),"hash":db::digest(format!("{id}{n}").as_bytes()),"size":4096,"executable":false}))
            .collect();
        let resource = json!({
            "resourceId":id,"projectId":project,"revision":3,
            "kind":if session {"session"} else {"memory"},
            "source":if session { if i % 2 == 0 {"claude"} else {"codex"} } else {"shared"},
            "sourceId":"",
            "logicalPath":if session { format!("claude/{id}") } else { format!("knowledge/{id}.md") },
            "title":format!("Synthetic resource {i} with a realistic title length"),
            "owner":user,"updatedBy":user,"deleted":false,
            "updatedAt":format!("2026-11-{:02}T00:00:00Z", 1 + i % 28),
            "files":files,
        });
        db::upsert(&tx, "resources", &id, &project, &resource).unwrap();
        if session {
            let binding = json!({"nativeId":uuid::Uuid::new_v4().to_string(),"paths":[format!("/tmp/{id}.jsonl")],
                "base":{"resourceId":id,"projectId":project,"source":"claude","revision":3}});
            db::upsert(&tx, "bindings", &id, &project, &binding).unwrap();
        }
    }
    tx.commit().unwrap();
}

fn time<T>(runs: u32, mut f: impl FnMut() -> T) -> (f64, T) {
    let mut last = f();
    let start = Instant::now();
    for _ in 0..runs {
        last = f();
    }
    (
        start.elapsed().as_secs_f64() * 1000.0 / f64::from(runs),
        last,
    )
}

#[test]
#[ignore = "native benchmark using disposable fixtures"]
fn snapshot_cost() {
    for (sessions, memories) in [(100, 50), (1000, 200), (5000, 500)] {
        let f = Fixture::new();
        seed(&f, sessions, memories);
        let runs = if sessions + memories > 2000 { 2 } else { 10 };
        let (open_ms, _) = time(runs, || db::open().unwrap());
        let (snapshot_ms, value) = time(runs, || crate::commands::snapshot().unwrap());
        let (encode_ms, bytes) = time(runs, || serde_json::to_vec(&value).unwrap().len());
        let (annotate_ms, _) = time(runs, || {
            let mut resources = db::rows(&f.db, "SELECT value FROM resources", &[]).unwrap();
            crate::session_forks::annotate(&f.db, &mut resources).unwrap();
        });
        let (rows_ms, _) = time(runs, || {
            db::rows(
                &f.db,
                "SELECT value FROM resources ORDER BY json_extract(value,'$.updatedAt') DESC",
                &[],
            )
            .unwrap()
        });
        let (progress_ms, _) = time(runs, || crate::commands::sync_progress().unwrap());
        let (menu_ms, _) = time(runs, || crate::menu_bar::menu_bar_snapshot().unwrap());
        eprintln!(
            "resources={:>5} snapshot={snapshot_ms:>7.2}ms payload={:>7}KB encode={encode_ms:>6.2}ms \
             db_open={open_ms:>5.2}ms resource_rows={rows_ms:>6.2}ms session_annotate={annotate_ms:>7.2}ms \
             sync_progress={progress_ms:>5.2}ms menu_bar={menu_ms:>5.2}ms",
            sessions + memories,
            bytes / 1024,
        );
    }
}
