use super::*;

fn pi(f: &Fixture, session: &str, event: &str, extra: Value) -> Value {
    let mut input = json!({"cwd":f.root,"session_id":session,"hook_event_name":event,"transcript_path":f.root.join("session.jsonl")});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    native::hook("pi", input).unwrap()
}

fn prompt(f: &Fixture, session: &str, text: &str) -> Value {
    pi(f, session, "UserPromptSubmit", json!({"prompt":text}))
}

fn context(output: &Value) -> &str {
    output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
}

fn delivery(f: &Fixture, session: &str) -> Value {
    db::get(
        &f.db,
        &format!(
            "contextDelivery:{}:pi:{session}",
            f.project["id"].as_str().unwrap()
        ),
    )
    .unwrap()
}

fn insert_active(f: &Fixture, id: &str, pid: Value) {
    let value = json!({"contextSources":[],"nativeId":id,"project":f.project["id"],"source":"pi","pid":pid,"ended":false,"updatedAt":db::now()});
    f.db.execute(
        "INSERT INTO active VALUES(?,?)",
        rusqlite::params![id, value.to_string()],
    )
    .unwrap();
}

#[test]
fn pi_hooks_record_hook_seen_and_removing_the_folder_clears_it() {
    let f = Fixture::new();
    let second = f.root.join("second");
    fs::create_dir(&second).unwrap();
    let mut project = f.project.clone();
    project["path"] = Value::Null;
    project["sources"] = json!([{"id":"one","path":f.root},{"id":"two","path":second}]);
    let id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    native::hook(
        "pi",
        json!({"cwd":second,"session_id":"pi-folder","hook_event_name":"SessionStart","source":"startup"}),
    )
    .unwrap();
    assert!(db::get(&f.db, "hookSeen:pi").unwrap().is_string());
    assert!(db::get(&f.db, "hookSeen:pi:two").unwrap().is_string());
    project["sources"][1]["removedAt"] = json!(db::now());
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    assert!(db::get(&f.db, "hookSeen:pi:two").unwrap().is_null());
    assert!(db::get(&f.db, "hookSeen:pi").unwrap().is_string());
}

#[test]
fn a_pi_stop_only_refreshes_an_open_session_and_keeps_its_process() {
    let f = Fixture::new();
    // Hooks run by this test find no Pi above them, like a Stop that Pi
    // outlived.
    let running = json!(std::process::id());
    insert_active(&f, "pi-open", running.clone());
    for event in ["Stop", "UserPromptSubmit", "Stop"] {
        pi(&f, "pi-open", event, json!({"prompt":"hello"}));
        assert_eq!(
            active_row(&f, "pi-open").unwrap()["pid"],
            running,
            "{event}"
        );
    }
    assert!(native::active_for_resume(&f.db, "pi-open", "pi", &[]));

    // Stop and SessionEnd race. A Stop that arrives after SessionEnd doesn't
    // bring the ended session back.
    pi(&f, "pi-open", "SessionEnd", json!({"reason":"quit"}));
    assert!(active_row(&f, "pi-open").is_none());
    assert_eq!(pi(&f, "pi-open", "Stop", json!({})), json!({}));
    assert!(active_row(&f, "pi-open").is_none());
    assert!(!native::active_for_resume(&f.db, "pi-open", "pi", &[]));
}

#[test]
fn a_pi_session_counts_as_open_only_while_its_process_runs() {
    let f = Fixture::new();
    let mut finished = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let ended = finished.id();
    finished.wait().unwrap();
    insert_active(&f, "pi-running", json!(std::process::id()));
    insert_active(&f, "pi-ended", json!(ended));
    // Pi reports no end when it is interrupted or crashes.
    insert_active(&f, "pi-unknown", Value::Null);
    assert!(native::active_for_resume(&f.db, "pi-running", "pi", &[]));
    for id in ["pi-ended", "pi-unknown"] {
        assert!(!native::active(&f.db, id, "pi"), "{id}");
        assert!(active_row(&f, id).is_none(), "{id}");
    }
}

#[test]
fn pi_keeps_what_it_was_given_across_session_end() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    let session = "pi-resumed";
    pi(&f, session, "SessionStart", json!({"source":"startup"}));
    let first = prompt(&f, session, "Check signing notarization");
    assert!(context(&first).contains("Developer ID"), "{first}");
    assert!(context(&first).ends_with("\nNative provider: pi; sessionId: pi-resumed.\n"));
    let delivered = delivery(&f, session);
    pi(&f, session, "SessionEnd", json!({"reason":"quit"}));
    assert_eq!(delivery(&f, session), delivered);

    // Resuming opens the history that already holds it.
    assert_eq!(
        pi(&f, session, "SessionStart", json!({"source":"resume"})),
        json!({})
    );
    assert_eq!(prompt(&f, session, "Check signing notarization"), json!({}));
    assert!(active_row(&f, session).is_some());
}

#[test]
fn pi_context_stays_within_its_session_budget() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    for round in 0..4 {
        for entry in 0..4 {
            let filler: String = (0..120)
                .map(|word| format!("r{round}e{entry}w{word} "))
                .collect();
            memory(
                &f,
                &format!("Topic {round} {entry}"),
                &format!("Kiwi{round} mango{round} {filler}"),
            );
        }
    }
    let total: usize = (0..4)
        .map(|round| {
            context(&prompt(
                &f,
                "pi-budget",
                &format!("kiwi{round} mango{round}"),
            ))
            .len()
        })
        .sum();
    assert!(total <= 16_000, "{total}");
    assert!(total > 12_000, "{total}");
    assert_eq!(delivery(&f, "pi-budget")["hookContextBytes"], json!(total));
}
