use super::*;

/// One hook call as Antigravity sends it, for a top-level conversation.
fn antigravity(f: &Fixture, conversation: &str, event: &str, extra: Value) -> Value {
    let mut input = json!({
        "conversationId": conversation,
        "rootConversationId": conversation,
        "hookEventName": event,
        "cwd": f.root,
        "workspacePaths": [f.root],
        "transcriptPath": f.root.join("transcript_full.jsonl"),
        "modelName": "gemini-3.1-pro-preview",
        "lastUserInput": "",
    });
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    native::hook("antigravity", input).unwrap()
}

/// The first model call of a turn.
fn turn(f: &Fixture, conversation: &str, prompt: &str) -> Value {
    antigravity(
        f,
        conversation,
        "PreInvocation",
        json!({"invocationNum":0,"initialNumSteps":1,"lastUserInput":prompt}),
    )
}

fn stop(f: &Fixture, conversation: &str, fully_idle: bool) -> Value {
    antigravity(
        f,
        conversation,
        "Stop",
        json!({"terminationReason":"NO_TOOL_CALL","fullyIdle":fully_idle,"continuationActive":false}),
    )
}

/// The system messages a hook injects.
fn injected(output: &Value) -> Vec<&str> {
    output["injectSteps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| step["systemMessage"]["systemMessage"].as_str().unwrap())
        .collect()
}

fn delivery(f: &Fixture, conversation: &str) -> Value {
    db::get(
        &f.db,
        &format!(
            "contextDelivery:{}:antigravity:{conversation}",
            f.project["id"].as_str().unwrap()
        ),
    )
    .unwrap()
}

#[test]
fn antigravity_hooks_inject_new_context_and_each_stop_ends_the_turn() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    let fact = memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    let id = "0b6f6a43-0f5c-4d9f-9d3c-7d7b2c4e1a01";
    // A new conversation learns how to ask Orka for more.
    let started = antigravity(&f, id, "SessionStart", json!({}));
    let steps = injected(&started);
    assert_eq!(steps.len(), 1, "{started}");
    assert!(steps[0].contains("--orka-context"), "{started}");
    assert!(!steps[0].contains("Developer ID"), "{started}");
    assert!(delivery(&f, id).is_object());

    let output = turn(&f, id, "Check signing notarization");
    let steps = injected(&output);
    assert_eq!(steps.len(), 1, "{output}");
    assert!(steps[0].contains("Developer ID"), "{output}");
    assert!(steps[0].ends_with(&format!(
        "\nNative provider: antigravity; sessionId: {id}.\n"
    )));
    assert_eq!(output.as_object().unwrap().len(), 1);
    assert!(db::get(&f.db, "hookSeen:antigravity").unwrap().is_string());
    let seen = format!("hookSeen:antigravity:{}", f.project["id"].as_str().unwrap());
    assert!(db::get(&f.db, &seen).unwrap().is_string());
    let active = active_row(&f, id).unwrap();
    assert_eq!(active["source"], "antigravity");
    assert_eq!(active["contextSources"], json!([fact["resourceId"]]));

    // Later model calls in the turn answer before Orka reads anything.
    let later =
        json!({"invocationNum":1,"initialNumSteps":5,"lastUserInput":"Check signing notarization"});
    assert_eq!(antigravity(&f, id, "PreInvocation", later), json!({}));
    assert_eq!(active_row(&f, id).unwrap(), active);
    // The turn goes on while the conversation waits for a subagent.
    assert_eq!(stop(&f, id, false), json!({}));
    assert_eq!(active_row(&f, id).unwrap(), active);

    assert_eq!(stop(&f, id, true), json!({}));
    assert!(active_row(&f, id).is_none());
    assert_eq!(session_sources(&f, id), json!([fact["resourceId"]]));
    // Antigravity keeps what it was given, so the next turn adds nothing.
    assert_eq!(turn(&f, id, "Check signing notarization"), json!({}));
    assert!(active_row(&f, id).is_some());
    assert!(delivery(&f, id).is_object());
}

#[test]
fn a_conversation_orka_has_not_reached_gets_resume_context_once() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    memory(
        &f,
        "Ingestion",
        &crate::memory_context::format_decision(
            "Keep async ingestion and cap parallelism",
            "Unbounded workers exhausted the pool",
        ),
    );
    memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    // Resumed with `agy --conversation`, which runs no SessionStart, or
    // started before Orka's plugin was installed.
    let id = "5f0c3b0e-2a7d-4c1b-8f1e-3a9d6b2c7e02";
    let output = turn(&f, id, "Check signing notarization");
    let steps = injected(&output);
    assert_eq!(steps.len(), 2, "{output}");
    assert!(steps[0].contains("Keep async ingestion and cap parallelism"));
    assert!(!steps[0].contains("Developer ID"));
    assert!(steps[1].contains("Developer ID"));
    assert!(!steps[1].contains("Keep async ingestion"));

    stop(&f, id, true);
    let output = turn(&f, id, "What does signing notarization need?");
    assert!(
        injected(&output)
            .iter()
            .all(|step| !step.contains("Keep async ingestion")),
        "{output}"
    );
}

#[test]
fn a_resumed_conversation_gets_its_resume_context_when_the_prompt_step_fails() {
    let f = Fixture::new();
    memory(
        &f,
        "Ingestion",
        &crate::memory_context::format_decision(
            "Keep async ingestion and cap parallelism",
            "Unbounded workers exhausted the pool",
        ),
    );
    // A memory the prompt matches that Orka can't name a path for, which
    // fails the prompt's step after the resume step recorded its delivery.
    let mut broken = memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    broken["logicalPath"] = json!("../outside.md");
    let id = broken["resourceId"].as_str().unwrap().to_owned();
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &broken,
    )
    .unwrap();

    let conversation = "5f0c3b0e-2a7d-4c1b-8f1e-3a9d6b2c7e03";
    let output = native::hook(
        "antigravity",
        json!({
            "conversationId": conversation,
            "rootConversationId": conversation,
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "cwd": f.root,
            "lastUserInput": "Check signing notarization",
        }),
    )
    .unwrap();
    let steps = injected(&output);
    assert_eq!(steps.len(), 1, "{output}");
    assert!(steps[0].contains("Keep async ingestion and cap parallelism"));
    assert_ne!(delivery(&f, conversation), Value::Null);
}

#[test]
fn subagents_and_incomplete_calls_get_nothing() {
    let f = Fixture::new();
    set_lifecycle(&f, json!({"governed":true}));
    memory(
        &f,
        "Signing notarization",
        "Signing notarization requires the Developer ID certificate.",
    );
    let parent = "395ed4ac-fd35-46aa-a012-402313e81dbe";
    let subagent = "6956fc84-5633-40e8-af14-cd190d99d67e";
    let child = json!({"rootConversationId":parent,"lastUserInput":"Check signing notarization"});
    for (event, extra) in [
        ("SessionStart", json!({})),
        (
            "PreInvocation",
            json!({"invocationNum":0,"initialNumSteps":0}),
        ),
        ("Stop", json!({"fullyIdle":true})),
    ] {
        let mut input = child.clone();
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(
            antigravity(&f, subagent, event, input),
            json!({}),
            "{event}"
        );
    }
    assert!(active_row(&f, subagent).is_none());
    assert!(delivery(&f, subagent).is_null());
    assert!(db::get(&f.db, "hookSeen:antigravity").unwrap().is_null());

    // Without a conversation, a known event, or a call number, nothing runs.
    let prompt = json!({"invocationNum":0,"lastUserInput":"Check signing notarization"});
    for (id, event, extra) in [
        ("", "PreInvocation", prompt.clone()),
        (parent, "PostInvocation", prompt.clone()),
        (
            parent,
            "PreInvocation",
            json!({"lastUserInput":"Check signing notarization"}),
        ),
    ] {
        assert_eq!(antigravity(&f, id, event, extra), json!({}), "{event}");
    }
    assert!(db::get(&f.db, "hookSeen:antigravity").unwrap().is_null());

    // A workspace stands in for an empty working folder.
    let output = turn(&f, parent, "Check signing notarization");
    assert!(output.to_string().contains("Developer ID"), "{output}");
    let fallback = "9d0b1f7e-1b0e-4f55-9a52-3c3c8e0a7d03";
    let output = antigravity(
        &f,
        fallback,
        "PreInvocation",
        json!({"cwd":"","invocationNum":0,"lastUserInput":"Check signing notarization"}),
    );
    assert!(output.to_string().contains("Developer ID"), "{output}");
}

#[test]
fn antigravity_turns_count_as_open_only_while_live_and_recent() {
    let f = Fixture::new();
    let project = f.project["id"].clone();
    let mut finished = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let ended = finished.id();
    finished.wait().unwrap();
    let stale = (chrono::Utc::now() - chrono::Duration::minutes(31))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let rows = [
        ("running", json!(std::process::id()), db::now()),
        // No Antigravity found above the hook, as Orka recorded every
        // Antigravity turn before.
        ("unknown-process", Value::Null, db::now()),
        ("ended", json!(ended), db::now()),
        ("lost-stop", json!(std::process::id()), stale),
    ];
    for (id, pid, updated) in &rows {
        let value = json!({"contextSources":[],"nativeId":id,"project":project,"source":"antigravity","pid":pid,"ended":false,"updatedAt":updated});
        f.db.execute(
            "INSERT INTO active VALUES(?,?)",
            rusqlite::params![id, value.to_string()],
        )
        .unwrap();
    }
    assert!(native::active_for_resume(
        &f.db,
        "running",
        "antigravity",
        &[]
    ));
    for id in ["unknown-process", "ended", "lost-stop"] {
        assert!(!native::active(&f.db, id, "antigravity"), "{id}");
        assert!(active_row(&f, id).is_none(), "{id}");
    }
}

#[test]
fn antigravity_context_stays_within_its_session_budget() {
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
    let id = "c2d6e1f0-7a3b-4c5d-9e8f-0a1b2c3d4e5f";
    let size = |output: &Value| {
        injected(output)
            .iter()
            .map(|step| step.len())
            .sum::<usize>()
    };
    let started = size(&antigravity(&f, id, "SessionStart", json!({})));
    let total: usize = started
        + (0..4)
            .map(|round| {
                let output = turn(&f, id, &format!("kiwi{round} mango{round}"));
                stop(&f, id, true);
                size(&output)
            })
            .sum::<usize>();
    assert!(total <= 16_000, "{total}");
    assert!(total > 12_000, "{total}");
    assert_eq!(delivery(&f, id)["hookContextBytes"], json!(total));
}

#[test]
fn antigravity_hooks_record_hook_seen_and_removing_the_folder_clears_it() {
    let f = Fixture::new();
    let second = f.root.join("second");
    fs::create_dir(&second).unwrap();
    let mut project = f.project.clone();
    project["path"] = Value::Null;
    project["sources"] = json!([{"id":"one","path":f.root},{"id":"two","path":second}]);
    let id = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    antigravity(
        &f,
        "8e1f4c2a-3b5d-4e6f-a7b8-c9d0e1f2a3b4",
        "SessionStart",
        json!({"cwd":second}),
    );
    assert!(db::get(&f.db, "hookSeen:antigravity").unwrap().is_string());
    assert!(db::get(&f.db, "hookSeen:antigravity:two")
        .unwrap()
        .is_string());
    project["sources"][1]["removedAt"] = json!(db::now());
    db::upsert(&f.db, "projects", id, "", &project).unwrap();
    assert!(db::get(&f.db, "hookSeen:antigravity:two")
        .unwrap()
        .is_null());
    assert!(db::get(&f.db, "hookSeen:antigravity").unwrap().is_string());
}
