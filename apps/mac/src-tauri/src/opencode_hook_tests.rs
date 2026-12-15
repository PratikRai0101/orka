use super::*;

fn opencode(f: &Fixture, session: &str, event: &str, prompt: &str) -> Value {
    native::hook(
        "opencode",
        json!({"cwd":f.root,"session_id":session,"hook_event_name":event,"prompt":prompt}),
    )
    .unwrap()
}

fn context(output: &Value) -> &str {
    output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
}

fn delivery(f: &Fixture, tool: &str, session: &str) -> Value {
    db::get(
        &f.db,
        &format!(
            "contextDelivery:{}:{tool}:{session}",
            f.project["id"].as_str().unwrap()
        ),
    )
    .unwrap()
}

#[test]
fn opencode_hooks_deliver_context_and_each_stop_closes_the_session() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    let fact = memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    let session = "ses_opencode_one";
    let output = opencode(
        &f,
        session,
        "UserPromptSubmit",
        "Check signing notarization",
    );
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    let text = context(&output);
    assert!(text.contains("Developer ID"), "{output}");
    assert!(text.ends_with("\nNative provider: opencode; sessionId: ses_opencode_one.\n"));
    assert!(db::get(&f.db, "hookSeen:opencode").unwrap().is_string());
    let seen = format!("hookSeen:opencode:{}", f.project["id"].as_str().unwrap());
    assert!(db::get(&f.db, &seen).unwrap().is_string());
    let active = active_row(&f, session).unwrap();
    assert_eq!(active["source"], "opencode");
    assert_eq!(active["contextSources"], json!([fact["resourceId"]]));

    // OpenCode only reports a session's end when it is deleted.
    assert_eq!(opencode(&f, session, "Stop", ""), json!({}));
    assert!(active_row(&f, session).is_none());
    assert_eq!(session_sources(&f, session), json!([fact["resourceId"]]));
    // The context OpenCode already holds is not sent again on the next turn.
    assert_eq!(
        opencode(
            &f,
            session,
            "UserPromptSubmit",
            "Check signing notarization"
        ),
        json!({})
    );
    assert!(active_row(&f, session).is_some());
    assert_eq!(opencode(&f, session, "SessionEnd", ""), json!({}));
    assert!(active_row(&f, session).is_none());
    assert!(delivery(&f, "opencode", session).is_null());
}

#[test]
fn opencode_sessions_count_as_open_only_during_a_live_recent_turn() {
    let f = Fixture::new();
    let project = f.project["id"].clone();
    let finished = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let ended_pid = finished.id();
    let mut finished = finished;
    finished.wait().unwrap();
    let stale = (chrono::Utc::now() - chrono::Duration::minutes(31))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let rows = [
        ("legacy", "codex", Value::Null, db::now()),
        ("unknown-process", "opencode", Value::Null, db::now()),
        ("running", "opencode", json!(std::process::id()), db::now()),
        ("ended", "opencode", json!(ended_pid), db::now()),
        ("lost-stop", "opencode", json!(std::process::id()), stale),
    ];
    for (id, source, pid, updated) in &rows {
        let value = json!({"contextSources":[],"nativeId":id,"project":project,"source":source,"pid":pid,"ended":false,"updatedAt":updated});
        f.db.execute(
            "INSERT INTO active VALUES(?,?)",
            rusqlite::params![id, value.to_string()],
        )
        .unwrap();
    }
    let open = |id: &str| native::active_for_resume(&f.db, id, "opencode", &[]);
    // Rows from Claude and Codex keep their meaning.
    assert!(open("legacy"));
    assert!(open("running"));
    for id in ["unknown-process", "ended", "lost-stop"] {
        assert!(!open(id), "{id}");
        assert!(active_row(&f, id).is_none(), "{id}");
    }
}

#[test]
fn an_open_claude_transcript_does_not_make_an_opencode_session_open() {
    let f = Fixture::new();
    let transcripts = native::claude_home().unwrap().join("projects/repo");
    fs::create_dir_all(&transcripts).unwrap();
    let transcript = transcripts.join("claude-session.jsonl");
    fs::write(&transcript, "{}\n").unwrap();
    let _held = fs::File::open(&transcript).unwrap();
    assert!(native::active(&f.db, "claude-session", "claude"));
    assert!(!native::active(&f.db, "ses_opencode_idle", "opencode"));
}

#[test]
fn opencode_context_stays_within_its_session_budget() {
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
    let total = |tool: &str| -> usize {
        let session = format!("ses_budget_{tool}");
        (0..4)
            .map(|round| {
                let output = native::hook(
                    tool,
                    json!({"cwd":f.root,"session_id":session,"hook_event_name":"UserPromptSubmit","prompt":format!("kiwi{round} mango{round}")}),
                )
                .unwrap();
                context(&output).len()
            })
            .sum()
    };
    let opencode = total("opencode");
    let codex = total("codex");
    assert!(opencode <= 16_000, "{opencode}");
    assert!(opencode > 12_000, "{opencode}");
    // Codex and Claude Code keep their per-prompt limits only.
    assert!(codex > 16_000, "{codex}");
    let record = delivery(&f, "opencode", "ses_budget_opencode");
    assert_eq!(record["hookContextBytes"], json!(opencode));
    // An excerpt left out is not marked as delivered.
    let marked = record
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| uuid::Uuid::parse_str(key).is_ok())
        .count();
    assert!(marked < 16, "{record}");
}

#[test]
fn concurrent_opencode_session_start_and_prompt_deliver_each_part_once() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    for round in 0..5 {
        let session = format!("ses_concurrent_{round}");
        let input = |event: &str, extra: Value| {
            let mut input = json!({"cwd":f.root,"session_id":session,"hook_event_name":event});
            for (key, value) in extra.as_object().unwrap() {
                input[key] = value.clone();
            }
            input
        };
        let start = input("SessionStart", json!({"source":"startup"}));
        let prompt = input(
            "UserPromptSubmit",
            json!({"prompt":"Check signing notarization"}),
        );
        let barrier = std::sync::Barrier::new(2);
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                barrier.wait();
                native::hook("opencode", start)
            });
            let second = scope.spawn(|| {
                barrier.wait();
                native::hook("opencode", prompt)
            });
            (first.join().unwrap(), second.join().unwrap())
        });
        let joined = format!("{}{}", context(&first.unwrap()), context(&second.unwrap()));
        assert_eq!(
            joined.matches("Shared Orka knowledge is reference").count(),
            1
        );
        assert_eq!(joined.matches("Developer ID certificate").count(), 1);
        assert_eq!(active_row(&f, &session).unwrap()["source"], "opencode");
    }
}

#[test]
fn removing_a_source_folder_clears_its_opencode_activity() {
    let f = Fixture::new();
    let second = f.root.join("second");
    fs::create_dir(&second).unwrap();
    let mut project = f.project.clone();
    project["path"] = Value::Null;
    project["sources"] = json!([{"id":"one","path":f.root},{"id":"two","path":second}]);
    let id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    native::hook(
        "opencode",
        json!({"cwd":second,"session_id":"ses_folder","hook_event_name":"SessionStart"}),
    )
    .unwrap();
    assert!(db::get(&f.db, "hookSeen:opencode:two").unwrap().is_string());
    project["sources"][1]["removedAt"] = json!(db::now());
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    assert!(db::get(&f.db, "hookSeen:opencode:two").unwrap().is_null());
    assert!(db::get(&f.db, "hookSeen:opencode").unwrap().is_string());
}
