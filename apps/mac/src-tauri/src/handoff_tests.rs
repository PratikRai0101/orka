use super::*;
use crate::governance;
use crate::handoffs::{self, OUTPUT_OMITTED, PAYLOAD_LIMIT, TOOL_INPUT_LIMIT, TOOL_OUTPUT_LIMIT};
use std::{collections::HashSet, sync::Arc};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

type Requests = Arc<Mutex<Vec<(String, Value, Vec<u8>)>>>;
/// A status of 0 closes the connection after reading the request, like a lost acknowledgement.
const DROP: u16 = 0;
pub(super) type Hook = Box<dyn Fn(&str) + Send + Sync>;

/// A loopback Orka service that records each request before answering it.
/// Repeated routes answer in order; the last one keeps answering.
pub(super) struct Service {
    pub(super) url: String,
    requests: Requests,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Service {
    pub(super) async fn start(mut routes: Vec<(String, u16, Value)>, hook: Option<Hook>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Requests::default();
        let seen = requests.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let route = line.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
                let mut length = 0;
                loop {
                    line.clear();
                    if stream.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; length];
                stream.read_exact(&mut body).await.unwrap();
                seen.lock().unwrap().push((
                    route.clone(),
                    serde_json::from_slice(&body).unwrap_or_default(),
                    body,
                ));
                if let Some(hook) = &hook {
                    hook(&route);
                }
                let matching: Vec<_> = (0..routes.len())
                    .filter(|at| routes[*at].0 == route)
                    .collect();
                let (status, value) = match matching.first() {
                    None => (404, json!({"error":"Not found"})),
                    Some(&at) if matching.len() > 1 => {
                        let (_, status, value) = routes.remove(at);
                        (status, value)
                    }
                    Some(&at) => (routes[at].1, routes[at].2.clone()),
                };
                if status == DROP {
                    continue;
                }
                let payload = if status == 204 {
                    String::new()
                } else {
                    value.to_string()
                };
                let response = format!("HTTP/1.1 {status} Test\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}", payload.len());
                let _ = stream.get_mut().write_all(response.as_bytes()).await;
                let _ = stream.get_mut().shutdown().await;
            }
        });
        Self {
            url,
            requests,
            task,
        }
    }

    pub(super) fn routes(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|(route, ..)| route.clone())
            .collect()
    }

    fn raw_bodies(&self, route: &str) -> Vec<Vec<u8>> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(known, ..)| known == route)
            .map(|(.., raw)| raw.clone())
            .collect()
    }

    pub(super) fn body(&self, route: &str) -> Option<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .find(|(known, ..)| known == route)
            .map(|(_, body, _)| body.clone())
    }
}

/// Bind the fixture to a service before any blob is written: blobs are scoped by service.
pub(super) fn signed_in(f: &mut Fixture, url: &str) -> Value {
    db::set(&f.db, "config", &json!({"apiUrl":url})).unwrap();
    crate::test_support::install_memory_keychain();
    let owner = db::get(&f.db, "user").unwrap();
    crate::auth::test_session(&json!({
        "user":{"id":owner},"access_token":"handoff-test","refresh_token":"unused",
        "expires_at":chrono::Utc::now().timestamp() + 86400
    }))
    .unwrap();
    // Signing in moves the cache to this account's database.
    f.db = db::open().unwrap();
    db::set(&f.db, "user", &owner).unwrap();
    let project = f.project["id"].as_str().unwrap().to_owned();
    db::upsert(&f.db, "projects", &project, "", &f.project).unwrap();
    json!({"accountId":owner,"serviceOrigin":url})
}

fn save_project(f: &mut Fixture, governed: bool) {
    f.project["governed"] = json!(governed);
    f.project["role"] = json!("owner");
    f.project["sharing"] = json!({"memory":true,"skill":false,"plan":false,"session":true});
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
}

/// A synced session snapshot owned by this account, with its native identity.
fn stored_session(f: &Fixture, source: &str, records: &[Value]) -> (String, String) {
    stored_session_as(f, source, records, &uuid::Uuid::new_v4().to_string())
}

fn stored_session_as(f: &Fixture, source: &str, records: &[Value], id: &str) -> (String, String) {
    let native_id = match source {
        "codex" => records[0]["payload"]["id"].as_str(),
        "pi" | "opencode" | "antigravity" => records[0]["id"].as_str(),
        _ => records[0]["sessionId"].as_str(),
    }
    .unwrap()
    .to_owned();
    let bytes = native::encode(records);
    let hash = db::blob(&bytes).unwrap();
    let resource = json!({"resourceId":id,"projectId":f.project["id"],"kind":"session","source":source,"title":format!("{source} handoff session"),"logicalPath":format!("{source}/{id}"),"owner":db::get(&f.db,"user").unwrap(),"revision":1,"deleted":false,"files":[{"path":"session.jsonl","hash":hash,"size":bytes.len()}]});
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "resources", id, project, &resource).unwrap();
    db::upsert(
        &f.db,
        "bindings",
        id,
        project,
        &json!({"nativeId":native_id,"base":resource,"paths":[]}),
    )
    .unwrap();
    (id.to_owned(), native_id)
}

fn shared_memory(f: &Fixture, name: &str, content: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let hash = db::blob(content.as_bytes()).unwrap();
    let resource = json!({"resourceId":id,"projectId":f.project["id"],"kind":"memory","source":"shared","logicalPath":format!("knowledge/{name}"),"title":name,"files":[{"path":"content.md","hash":hash,"size":content.len()}],"deleted":false,"revision":3,"owner":db::get(&f.db,"user").unwrap(),"updatedAt":db::now(),"access":{"mode":"publish"}});
    db::upsert(
        &f.db,
        "resources",
        &id,
        f.project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
    id
}

fn claude_records(turns: &[Value]) -> (String, Vec<Value>) {
    let native_id = uuid::Uuid::new_v4().to_string();
    let records = turns
        .iter()
        .map(|turn| {
            let mut record = turn.clone();
            record["sessionId"] = json!(native_id);
            record["cwd"] = json!("/tmp/handoff-project");
            record
        })
        .collect();
    (native_id, records)
}

fn user(content: Value) -> Value {
    json!({"type":"user","message":{"role":"user","content":content}})
}

fn assistant(content: Value) -> Value {
    json!({"type":"assistant","message":{"role":"assistant","content":content}})
}

fn review(db: &rusqlite::Connection, input: &mut Value) {
    let candidates =
        handoffs::candidates_with(db, input["sessionId"].as_str().unwrap(), None, false).unwrap();
    select_preview(input, &candidates);
}

fn select_preview(input: &mut Value, candidates: &Value) {
    input["sessionSnapshot"] = candidates["sessionSnapshot"].clone();
    let mut versions = json!({});
    for id in input["memoryIds"].as_array().into_iter().flatten() {
        let memory = candidates["memories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == *id)
            .unwrap();
        versions[id.as_str().unwrap()] = memory["version"].clone();
    }
    input["memoryVersions"] = versions;
}

fn prepare(session: &str, options: Value) -> handoffs::Prepared {
    let mut input = options;
    input["sessionId"] = json!(session);
    let db = db::open().unwrap();
    review(&db, &mut input);
    handoffs::prepare_with(&db, &input).unwrap()
}

fn turns_of(prepared: &handoffs::Prepared) -> Vec<Value> {
    prepared.body["turns"].as_array().unwrap().clone()
}

#[test]
fn hook_memories_are_local_capped_and_never_feed_sync_or_exports() {
    let mut f = Fixture::new();
    save_project(&mut f, false);
    let project = f.project["id"].as_str().unwrap().to_owned();
    let memory = shared_memory(
        &f,
        "quartz.md",
        "Quartz cache uses a read-through adapter.\n",
    );
    let sessions = native::codex_home().unwrap().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(native::claude_home().unwrap().join("projects")).unwrap();
    let native_id = uuid::Uuid::new_v4().to_string();
    fs::write(sessions.join(format!("rollout-{native_id}.jsonl")), native::encode(&[
        json!({"type":"session_meta","payload":{"id":native_id,"cwd":f.root,"cli_version":"0.159.2","source":"cli"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Quartz cache question"}]}}),
    ])).unwrap();
    // Older sessions fill the local index up to its limit.
    let key = |session: &str| format!("handoffSessionMemories:{project}:{session}");
    let stale: Vec<String> = (0..crate::native::HANDOFF_MEMORIES_LIMIT)
        .map(|n| key(&format!("older-{n}")))
        .collect();
    for entry in &stale {
        db::set(&f.db, entry, &json!(["older-memory"])).unwrap();
    }
    db::set(&f.db, "handoffSessionMemoriesIndex", &json!(stale)).unwrap();

    let response = native::hook(
        "codex",
        json!({"cwd":f.root,"hook_event_name":"UserPromptSubmit","prompt":"Quartz cache adapter","session_id":native_id}),
    )
    .unwrap();
    assert!(
        response["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|context| context.contains("read-through adapter")),
        "{response}"
    );
    assert_eq!(db::get(&f.db, &key(&native_id)).unwrap(), json!([memory]));
    let index = db::get(&f.db, "handoffSessionMemoriesIndex").unwrap();
    assert_eq!(index.as_array().unwrap().len(), 500);
    assert_eq!(
        index.as_array().unwrap().last(),
        Some(&json!(key(&native_id)))
    );
    assert!(db::get(&f.db, &stale[0]).unwrap().is_null());
    assert_eq!(db::get(&f.db, &stale[1]).unwrap(), json!(["older-memory"]));
    // A repeated delivery keeps the same record without rewriting the index.
    native::hook(
        "codex",
        json!({"cwd":f.root,"hook_event_name":"UserPromptSubmit","prompt":"Quartz cache adapter","session_id":native_id}),
    )
    .unwrap();
    assert_eq!(db::get(&f.db, &key(&native_id)).unwrap(), json!([memory]));
    assert_eq!(
        db::get(&f.db, "handoffSessionMemoriesIndex").unwrap(),
        index
    );

    // Governed provenance stays empty for a non-governed project.
    assert!(
        db::get(&f.db, &format!("sessionSources:{project}:{native_id}"))
            .unwrap()
            .is_null()
    );
    assert_eq!(
        native::session_sources(&f.db, &project, &native_id).unwrap(),
        json!([])
    );
    for active in db::rows(&f.db, "SELECT value FROM active", &[]).unwrap() {
        assert_eq!(active["contextSources"], json!([]));
    }
    assert_eq!(
        native::handoff_session_memories(&f.db, &project, &native_id).unwrap(),
        vec![memory.clone()]
    );

    indexer::scan(&f.db, &f.project).unwrap();
    let catalog = crate::local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let session = catalog["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["source"] == "codex")
        .expect("discovered Codex session")
        .clone();
    assert!(!session["contextSources"].to_string().contains(&memory));
    for entry in f.outbox() {
        assert!(
            !entry["resource"]["contextSources"]
                .to_string()
                .contains(&memory),
            "{entry}"
        );
    }
    let zip = f._home.path().join("session.zip");
    bundles::export(&f.db, session["resourceId"].as_str().unwrap(), &zip).unwrap();
    let mut archive = zip::ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        assert!(
            !text.contains(&memory),
            "{}",
            file.name().unwrap_or_default()
        );
    }
}

#[test]
fn candidates_preselect_root_instructions_and_list_delivered_memories_next() {
    for governed in [false, true] {
        let mut f = Fixture::new();
        signed_in(&mut f, "https://handoffs.example");
        save_project(&mut f, governed);
        let project = f.project["id"].as_str().unwrap().to_owned();
        fs::write(f.root.join("AGENTS.md"), "Run the native checks.\n").unwrap();
        let delivered = shared_memory(&f, "orka-pr-workflow.md", "Open the full stack.\n");
        let other = shared_memory(&f, "release-notes.md", "Write release notes.\n");
        let secret = shared_memory(&f, "deploy.md", "DEPLOY_TOKEN=abc123\n");
        let empty = shared_memory(&f, "empty.md", "   \n");
        let hidden = shared_memory(&f, "hidden.md", "Hidden memory\n");
        let mut row = crate::governance::resource(&f.db, &hidden).unwrap();
        row["access"] = json!({"mode":"hidden"});
        db::upsert(&f.db, "resources", &hidden, &project, &row).unwrap();
        let (session, native_id) = stored_session(
            &f,
            "claude",
            &claude_records(&[
                user(json!("Ship the handoff")),
                assistant(
                    json!([{"type":"text","text":"Running"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]),
                ),
                user(json!([{"type":"tool_result","tool_use_id":"t1","content":"ok"}])),
                assistant(json!([{"type":"text","text":"Done"}])),
            ])
            .1,
        );
        let key = if governed {
            format!("sessionSources:{project}:{native_id}")
        } else {
            format!("handoffSessionMemories:{project}:{native_id}")
        };
        db::set(&f.db, &key, &json!([delivered])).unwrap();
        let result = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
        assert_eq!(result["session"]["id"], session);
        assert_eq!(result["session"]["source"], "claude");
        assert_eq!(result["session"]["title"], "claude handoff session");
        assert_eq!(result["session"]["messageCount"], 3);
        assert_eq!(result["session"]["toolCallCount"], 1);
        let memories = result["memories"].as_array().unwrap();
        let find = |test: &dyn Fn(&Value) -> bool| memories.iter().find(|m| test(m)).cloned();
        let instructions = find(&|m| m["title"] == "AGENTS.md").expect("root instructions");
        assert_eq!(instructions["preselected"], true, "governed={governed}");
        assert_eq!(instructions["slug"], "agents");
        let delivered = find(&|m| m["id"] == delivered).unwrap();
        // Hook deliveries matched whole prompts; they follow, unselected.
        assert_eq!(delivered["preselected"], false);
        assert_eq!(delivered["scope"], "shared");
        assert_eq!(delivered["slug"], "orka-pr-workflow");
        assert_eq!(find(&|m| m["id"] == other).unwrap()["preselected"], false);
        let secret = find(&|m| m["id"] == secret).unwrap();
        assert_eq!(secret["preselected"], false);
        assert_eq!(secret["redactionCount"], 1);
        assert_eq!(secret["byteSize"], 20);
        assert!(find(&|m| m["id"] == empty).is_none());
        assert!(find(&|m| m["id"] == hidden).is_none());
        // Preselected memories come first, then this session's deliveries.
        assert_eq!(memories[0]["title"], "AGENTS.md");
        assert_eq!(memories[1]["id"], delivered["id"]);
        assert_eq!(
            memories.iter().filter(|m| m["preselected"] == true).count(),
            1
        );
        assert!(!result.to_string().contains("abc123"));
    }
}

#[test]
fn codex_handoffs_preselect_cited_memories_without_codex_envelopes() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let project = f.project["id"].as_str().unwrap().to_owned();
    let by_name = shared_memory(
        &f,
        "2026-12-01T02-10-00-gCKX-browser_handoff.md",
        "Handoff summary\n",
    );
    let by_thread = shared_memory(
        &f,
        "thread-summary.md",
        "thread_id: 01a22f5d-b7da-75a2-8c56-121c6829ccd7\nupdated_at: 2026-12-01T00:00:00+00:00\n\nThread summary\n",
    );
    let delivered = shared_memory(&f, "alpha-testers.md", "Tester outreach\n");
    let copies = [
        shared_memory(&f, "guide-a.md", "Same guide\n"),
        shared_memory(&f, "guide-b.md", "Same guide\n"),
    ];
    let citation = "\n\n<oai-mem-citation>\n<citation_entries>\nrollout_summaries/2026-12-01T02-10-00-gCKX-browser_handoff.md:19-26|note=[used prior handoff context]\n</citation_entries>\n<rollout_ids>\n01A22F5D-B7DA-75A2-8C56-121C6829CCD7\n</rollout_ids>\n</oai-mem-citation>";
    let codex_id = uuid::Uuid::new_v4().to_string();
    let records = vec![
        json!({"type":"session_meta","payload":{"id":codex_id,"cwd":"/tmp/handoff-project"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Improve the handoff"}]}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<skill>\n<name>superorka</name>\n<path>/skills/superorka/SKILL.md</path>\nSkill body\n</skill>"}]}}),
        // Codex records the answer for display without its citation block, then as the response.
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","phase":"final_answer","content":[{"type":"Text","text":"Implemented it.\n\n"}]}}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":format!("Implemented it.{citation}")}]}}),
        json!({"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Implemented it."}}),
    ];
    let (session, native_id) = stored_session(&f, "codex", &records);
    db::set(
        &f.db,
        &format!("handoffSessionMemories:{project}:{native_id}"),
        &json!([delivered]),
    )
    .unwrap();
    let candidates = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
    let memories = candidates["memories"].as_array().unwrap();
    let ids: Vec<_> = memories.iter().map(|m| m["id"].as_str().unwrap()).collect();
    let preselected: HashSet<_> = memories
        .iter()
        .filter(|m| m["preselected"] == true)
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        preselected,
        HashSet::from([by_name.as_str(), by_thread.as_str()])
    );
    assert!(preselected.contains(ids[0]) && preselected.contains(ids[1]));
    assert_eq!(ids[2], delivered);
    // Identical content is offered once.
    assert_eq!(
        copies
            .iter()
            .filter(|id| ids.contains(&id.as_str()))
            .count(),
        1
    );
    assert_eq!(memories.len(), 4);
    for include_tools in [false, true] {
        let prepared = prepare(
            &session,
            json!({"memoryIds":[by_name, by_thread],"includeToolCalls":include_tools}),
        );
        let turns: Vec<_> = turns_of(&prepared)
            .into_iter()
            .filter(|t| t["text"] != "")
            .map(|t| (t["role"].clone(), t["text"].clone()))
            .collect();
        assert_eq!(
            turns,
            [
                (json!("user"), json!("Improve the handoff")),
                (json!("assistant"), json!("Implemented it.")),
            ],
            "includeToolCalls={include_tools}"
        );
        let text = prepared.body["turns"].to_string();
        for hidden in ["oai-mem-citation", "rollout_ids", "<skill>", "Skill body"] {
            assert!(!text.contains(hidden), "{hidden}");
        }
        assert_eq!(prepared.memories, 2);
    }
}

#[test]
fn messages_only_handoffs_strip_tools_and_setup_across_providers() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let (_, claude) = claude_records(&[
        user(json!(
            "<system-reminder>Injected context</system-reminder>\nFix the login bug"
        )),
        assistant(
            json!([{"type":"text","text":"Checking the handler"},{"type":"tool_use","id":"c1","name":"Read","input":{"file_path":"auth.rs"}}]),
        ),
        user(json!([{"type":"tool_result","tool_use_id":"c1","content":"fn login() {}"}])),
        assistant(json!([{"type":"text","text":"Fixed the handler"}])),
    ]);
    let codex_id = uuid::Uuid::new_v4().to_string();
    let codex = vec![
        json!({"type":"session_meta","payload":{"id":codex_id,"cwd":"/tmp/handoff-project"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Repair sync"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Repair sync"}]}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"cargo\",\"test\"]}","call_id":"x1"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"x1","output":"test result: ok"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Sync repaired"}]}}),
        json!({"type":"event_msg","payload":{"type":"agent_message","message":"Sync repaired"}}),
    ];
    let pi_id = uuid::Uuid::new_v4().to_string();
    let pi = vec![
        json!({"type":"session","version":3,"id":pi_id,"cwd":"/tmp/handoff-project"}),
        json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Tune the parser"}}),
        json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant","content":[{"type":"text","text":"Reading it"},{"type":"toolCall","id":"p1","name":"read","arguments":{"path":"parser.rs"}}]}}),
        json!({"type":"message","id":"c","parentId":"b","message":{"role":"toolResult","toolCallId":"p1","toolName":"read","content":[{"type":"text","text":"parser source"}],"isError":false}}),
        json!({"type":"message","id":"d","parentId":"c","message":{"role":"assistant","content":[{"type":"text","text":"Parser tuned"}]}}),
    ];
    for (source, records, expected) in [
        (
            "claude",
            claude,
            vec![
                ("user", "Fix the login bug"),
                ("assistant", "Checking the handler"),
                ("assistant", "Fixed the handler"),
            ],
        ),
        (
            "codex",
            codex,
            vec![("user", "Repair sync"), ("assistant", "Sync repaired")],
        ),
        (
            "pi",
            pi,
            vec![
                ("user", "Tune the parser"),
                ("assistant", "Reading it"),
                ("assistant", "Parser tuned"),
            ],
        ),
    ] {
        let (session, _) = stored_session(&f, source, &records);
        let prepared = prepare(&session, json!({}));
        let turns = turns_of(&prepared);
        assert_eq!(
            turns
                .iter()
                .map(|t| (t["role"].as_str().unwrap(), t["text"].as_str().unwrap()))
                .collect::<Vec<_>>(),
            expected,
            "{source}"
        );
        assert!(turns.iter().all(|turn| turn.get("tools").is_none()));
        assert_eq!(prepared.body["source"], source);
        assert_eq!(prepared.body["includeToolCalls"], false);
        assert_eq!(prepared.tools, 0);
        assert_eq!(prepared.messages, expected.len());
        let text = prepared.body.to_string();
        for hidden in [
            "Injected context",
            "environment_context",
            "fn login",
            "test result",
            "parser source",
        ] {
            assert!(!text.contains(hidden), "{source}: {hidden}");
        }
        // With tool calls, the same prose appears with each call and its output paired.
        let with_tools = prepare(&session, json!({"includeToolCalls":true}));
        let tool_turns = turns_of(&with_tools);
        let prose: Vec<_> = tool_turns
            .iter()
            .filter(|t| t["text"] != "")
            .map(|t| (t["role"].as_str().unwrap(), t["text"].as_str().unwrap()))
            .collect();
        assert_eq!(prose, expected, "{source}");
        assert_eq!(with_tools.tools, 1, "{source}");
        let tool = tool_turns
            .iter()
            .flat_map(|t| t["tools"].as_array().cloned().unwrap_or_default())
            .next()
            .unwrap();
        assert!(!tool["output"].as_str().unwrap().is_empty(), "{source}");
        assert_eq!(tool["isError"], false);
        assert_eq!(tool["truncated"], false);
    }
}

#[test]
fn tool_calls_stay_chronological_and_are_capped_head_and_tail() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let long_input = format!("{}{}", "I".repeat(6000), "J".repeat(6000));
    let long_output = format!("{}{}", "H".repeat(15000), "T".repeat(15000));
    let (_, records) = claude_records(&[
        user(json!("Investigate the cache")),
        assistant(
            json!([{"type":"tool_use","id":"a","name":"Bash","input":{"command":long_input}}]),
        ),
        user(
            json!([{"type":"tool_result","tool_use_id":"a","content":long_output,"is_error":true}]),
        ),
        assistant(json!([{"type":"text","text":"First finding"}])),
        assistant(
            json!([{"type":"tool_use","id":"b","name":"Read","input":{"file_path":"cache.rs"}}]),
        ),
        user(
            json!([{"type":"tool_result","tool_use_id":"b","content":[{"type":"text","text":"cache source"}]}]),
        ),
        assistant(json!([{"type":"text","text":"Second finding"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    let prepared = prepare(&session, json!({"includeToolCalls":true}));
    let turns = turns_of(&prepared);
    let shape: Vec<_> = turns
        .iter()
        .map(|t| {
            (
                t["role"].as_str().unwrap().to_owned(),
                t["text"].as_str().unwrap().to_owned(),
                t["tools"]
                    .as_array()
                    .map(|tools| tools.iter().map(|tool| tool["name"].clone()).collect())
                    .unwrap_or_else(Vec::new),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            ("user".into(), "Investigate the cache".into(), vec![]),
            ("assistant".into(), "".into(), vec![json!("Bash")]),
            (
                "assistant".into(),
                "First finding".into(),
                vec![json!("Read")]
            ),
            ("assistant".into(), "Second finding".into(), vec![]),
        ]
    );
    let first = &turns[1]["tools"][0];
    assert_eq!(first["isError"], true);
    assert_eq!(first["truncated"], true);
    let input = first["input"].as_str().unwrap();
    let output = first["output"].as_str().unwrap();
    assert!(input.len() <= TOOL_INPUT_LIMIT, "{}", input.len());
    assert!(input.contains("truncated"));
    assert!(output.len() <= TOOL_OUTPUT_LIMIT, "{}", output.len());
    let marker = format!(
        "\n\n… [truncated; {} bytes in the original] …\n\n",
        long_output.len()
    );
    let budget = TOOL_OUTPUT_LIMIT - marker.len();
    let head = budget * 65 / 100;
    assert_eq!(
        output,
        format!("{}{marker}{}", "H".repeat(head), "T".repeat(budget - head))
    );
    assert_eq!(turns[2]["tools"][0]["output"], "cache source");
    assert_eq!(turns[2]["tools"][0]["truncated"], false);

    // UTF-8 text is cut only on character boundaries.
    let (capped, truncated) = handoffs::cap(&"é".repeat(5000), 4096, 10000);
    assert!(truncated && capped.len() <= 4096);
}

fn tool_heavy(f: &Fixture, count: usize, request: &str) -> String {
    let mut turns = vec![user(json!(request))];
    for n in 0..count {
        turns.push(assistant(
            json!([{"type":"text","text":format!("Step {n}")},{"type":"tool_use","id":format!("t{n}"),"name":"Bash","input":{"command":format!("step {n}")}}]),
        ));
        turns.push(user(
            json!([{"type":"tool_result","tool_use_id":format!("t{n}"),"content":format!("{n}:{}", "o".repeat(9000))}]),
        ));
    }
    turns.push(assistant(json!([{"type":"text","text":"Final summary"}])));
    stored_session(f, "claude", &claude_records(&turns).1).0
}

fn outputs(prepared: &handoffs::Prepared) -> Vec<String> {
    turns_of(prepared)
        .iter()
        .flat_map(|t| t["tools"].as_array().cloned().unwrap_or_default())
        .map(|tool| tool["output"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn oversized_handoffs_shorten_older_tool_outputs_and_keep_conversation_text() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let request = format!("Keep this whole request {}", "r".repeat(100_000));
    let memory = shared_memory(&f, "conventions.md", &"m".repeat(20_000));

    // Shortening the oldest outputs to 2 KB is enough; recent ones keep 8 KB.
    let session = tool_heavy(&f, 500, &request);
    let prepared = prepare(
        &session,
        json!({"includeToolCalls":true,"memoryIds":[memory]}),
    );
    assert!(serde_json::to_vec(&prepared.body).unwrap().len() <= PAYLOAD_LIMIT);
    let turns = turns_of(&prepared);
    assert_eq!(turns[0]["text"], request.as_str());
    assert_eq!(turns.last().unwrap()["text"], "Final summary");
    assert_eq!(prepared.messages, 502);
    assert_eq!(prepared.tools, 500);
    assert_eq!(
        prepared.body["memories"][0]["content"],
        "m".repeat(20_000).as_str()
    );
    let kept = outputs(&prepared);
    assert!(kept[0].len() <= 2048 && kept[0].starts_with("0:ooo"));
    assert!(kept[499].len() > 2048 && kept[499].len() <= TOOL_OUTPUT_LIMIT);
    assert!(!kept.iter().any(|output| output == OUTPUT_OMITTED));

    // When 2 KB outputs still do not fit, the oldest are omitted.
    let session = tool_heavy(&f, 1800, &request);
    let prepared = prepare(
        &session,
        json!({"includeToolCalls":true,"memoryIds":[memory]}),
    );
    assert!(serde_json::to_vec(&prepared.body).unwrap().len() <= PAYLOAD_LIMIT);
    assert_eq!(turns_of(&prepared)[0]["text"], request.as_str());
    assert_eq!(prepared.messages, 1802);
    let kept = outputs(&prepared);
    assert_eq!(kept[0], OUTPUT_OMITTED);
    let last = kept.last().unwrap();
    assert!(last != OUTPUT_OMITTED && last.len() <= 2048 && last.starts_with("1799:"));
    assert!(turns_of(&prepared)
        .iter()
        .flat_map(|t| t["tools"].as_array().cloned().unwrap_or_default())
        .all(|tool| tool["truncated"] == true));

    // Conversation text that cannot fit is refused rather than dropped.
    let (_, huge) = claude_records(&[
        user(json!("x".repeat(PAYLOAD_LIMIT))),
        assistant(json!([{"type":"text","text":"ok"}])),
    ]);
    let (huge, _) = stored_session(&f, "claude", &huge);
    let mut input = json!({"sessionId":huge});
    review(&f.db, &mut input);
    let error = handoffs::prepare_with(&f.db, &input).err().unwrap();
    assert!(error.contains("too large"), "{error}");
}

#[test]
fn handoffs_redact_session_tool_and_memory_secrets() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let openai = format!("sk-{}", "a".repeat(32));
    let github = format!("ghp_{}", "b".repeat(36));
    let (_, records) = claude_records(&[
        user(json!(format!("Use {openai} for the request"))),
        assistant(
            json!([{"type":"text","text":"Calling it"},{"type":"tool_use","id":"s","name":"Bash","input":{"command":"curl","password":"hunter2-secret"}}]),
        ),
        user(
            json!([{"type":"tool_result","tool_use_id":"s","content":"API_KEY=plain-output-secret\nok"}]),
        ),
        assistant(json!([{"type":"text","text":"Done"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    let memory = shared_memory(
        &f,
        "credentials.md",
        &format!("Deploy with {github}\nSTRIPE_SECRET=memory-secret\n"),
    );
    let prepared = prepare(
        &session,
        json!({"includeToolCalls":true,"memoryIds":[memory],"handoffNote":format!("  Note with {openai}  ")}),
    );
    let text = serde_json::to_string(&prepared.body).unwrap();
    for secret in [
        openai.as_str(),
        github.as_str(),
        "hunter2-secret",
        "plain-output-secret",
        "memory-secret",
    ] {
        assert!(!text.contains(secret), "{secret}");
    }
    assert!(prepared.redactions >= 6, "{}", prepared.redactions);
    assert_eq!(prepared.body["handoffNote"], "Note with [REDACTED]");
    assert_eq!(prepared.memories, 1);
    assert_eq!(prepared.body["memories"][0]["scope"], "shared");
    assert_eq!(prepared.body["memories"][0]["slug"], "credentials");
    crate::session_redaction::SessionRedactor::check_upload(text.as_bytes()).unwrap();

    let note = "n".repeat(501);
    let error = handoffs::prepare_with(&f.db, &json!({"sessionId":session,"handoffNote":note}))
        .err()
        .unwrap();
    assert!(error.contains("500 characters"), "{error}");
    let mut input = json!({"sessionId":session,"memoryIds":[memory]});
    review(&f.db, &mut input);
    f.db.execute("DELETE FROM resources WHERE id=?1", [&memory])
        .unwrap();
    let error = handoffs::prepare_with(&f.db, &input).err().unwrap();
    assert_eq!(error, handoffs::REVIEW_CHANGED);
}

#[test]
fn handoff_skill_selection_exports_redacted_project_text_and_rechecks_local_versions() {
    let f = Fixture::new();
    let (_, records) = claude_records(&[user(json!("Continue the fixture task"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    let skill = f.root.join(".agents/skills/release-guide");
    fs::create_dir_all(skill.join("references")).unwrap();
    fs::write(skill.join("SKILL.md"), "See references/checklist.md.\n").unwrap();
    fs::write(
        skill.join("references/checklist.md"),
        "API_KEY=example-secret-value\nRun the checks.\n",
    )
    .unwrap();
    fs::write(skill.join("image.png"), [0, 255, 0]).unwrap();
    let other = f.root.join(".agents/skills/unselected");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("SKILL.md"), "Not part of this handoff.").unwrap();
    let unsafe_skill = f.root.join(".agents/skills/private-config");
    fs::create_dir_all(&unsafe_skill).unwrap();
    fs::write(unsafe_skill.join("SKILL.md"), "Private config guide.").unwrap();
    fs::write(unsafe_skill.join(".env.local"), "PRIVATE=1").unwrap();

    let nonportable = f.root.join(".agents/skills/nonportable");
    fs::create_dir_all(&nonportable).unwrap();
    fs::write(nonportable.join("SKILL.md"), "Examples.").unwrap();
    fs::write(nonportable.join("AUX.md"), "An incompatible archive path.").unwrap();

    let external = f._home.path().join("outside-project/skills/private-copy");
    fs::create_dir_all(&external).unwrap();
    fs::write(external.join("SKILL.md"), "Personal instructions.").unwrap();
    std::os::unix::fs::symlink(
        f._home.path().join("outside-project"),
        f.root.join(".claude"),
    )
    .unwrap();

    let candidates = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    let skills = candidates["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 2);
    let selected = &skills[0];
    assert_eq!(selected["title"], "release-guide");
    assert_eq!(selected["scope"], "local");
    assert!(selected.get("files").is_none());
    let mut input = json!({"sessionId": session});
    select_preview(&mut input, &candidates);
    assert!(handoffs::prepare_with(&f.db, &input)
        .unwrap()
        .body
        .get("skills")
        .is_none());
    input["skillVersions"][selected["id"].as_str().unwrap()] = selected["version"].clone();
    let prepared = handoffs::prepare_with(&f.db, &input).unwrap();
    assert_eq!(prepared.skills, 1);
    assert_eq!(prepared.redactions, 1);
    assert_eq!(
        prepared.body["skills"],
        json!([{
            "slug": "release-guide", "title": "release-guide", "files": [
                {"path": "SKILL.md", "content": "See references/checklist.md.\n"},
                {"path": "references/checklist.md", "content": "API_KEY=[REDACTED]\nRun the checks.\n"},
            ],
        }])
    );
    fs::write(
        skill.join("references/checklist.md"),
        "Changed after review.\n",
    )
    .unwrap();
    let stale = handoffs::prepare_with(&f.db, &input).err().unwrap();
    assert!(
        stale.contains("selected memory or skill changed"),
        "{stale}"
    );
    fs::write(skill.join(".env.local"), "PRIVATE=1").unwrap();
    let refreshed = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    assert_eq!(refreshed["skills"].as_array().unwrap().len(), 1);
    assert_eq!(refreshed["skills"][0]["title"], "unselected");
    let shared_content = b"# Shared release guide";
    let project_id = f.project["id"].as_str().unwrap();
    let skill_id = selected["id"].as_str().unwrap();
    db::upsert(
        &f.db, "resources", skill_id, project_id,
        &json!({
            "resourceId": skill_id, "projectId": project_id, "kind": "skill",
            "source": "shared", "title": "Shared release guide", "logicalPath": "release-guide",
            "files": [{"path": "SKILL.md", "hash": db::blob(shared_content).unwrap(), "size": shared_content.len()}],
        }),
    ).unwrap();
    let refreshed = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    let shared = &refreshed["skills"][0];
    assert_eq!(shared["title"], "Shared release guide");
    assert_eq!(shared["scope"], "shared");
    input["skillVersions"][skill_id] = shared["version"].clone();
    let prepared = handoffs::prepare_with(&f.db, &input).unwrap();
    assert_eq!(
        prepared.body["skills"][0]["files"][0]["content"],
        "# Shared release guide"
    );
    let outbox: u32 =
        f.db.query_row("SELECT count(*) FROM outbox", [], |row| row.get(0))
            .unwrap();
    assert_eq!(outbox, 0);
}

#[test]
fn handoff_skill_review_identifies_sources_and_omits_ineligible_packages() {
    let mut f = Fixture::new();
    let first_source = uuid::Uuid::new_v4().to_string();
    let second_source = uuid::Uuid::new_v4().to_string();
    f.project["sources"] = json!([
        {"id": first_source, "name": "Desktop"},
        {"id": second_source, "name": "API", "repository": {"fullName": "example/api"}},
    ]);
    let project = f.project["id"].as_str().unwrap();
    db::upsert(&f.db, "projects", project, "", &f.project).unwrap();
    let (_, records) = claude_records(&[user(json!("Continue the fixture task"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    let support = b"Review these checks.";
    let support_hash = db::digest(support);
    let guide = b"# Release guide";
    let guide_hash = db::blob(guide).unwrap();
    let add_skill = |source: &str, name: &str, support_files: Vec<Value>| {
        let id = uuid::Uuid::new_v4().to_string();
        let mut files = vec![json!({"path": "SKILL.md", "hash": guide_hash, "size": guide.len()})];
        files.extend(support_files);
        db::upsert(
            &f.db,
            "resources",
            &id,
            project,
            &json!({
                "resourceId": id, "projectId": project, "sourceId": source,
                "kind": "skill", "source": "shared", "title": name, "logicalPath": name,
                "revision": 1, "files": files,
            }),
        )
        .unwrap();
    };
    add_skill(&first_source, "Release guide", vec![]);
    add_skill(&second_source, "Release guide", vec![]);
    add_skill(
        &second_source,
        "Downloading guide",
        vec![json!({
            "path": "references/notes.md", "hash": support_hash, "size": support.len(),
        })],
    );
    #[cfg(target_os = "macos")]
    add_skill(
        &first_source,
        "Conflicting paths",
        ["refs/straße.md", "refs/strasse.md"]
            .into_iter()
            .map(|path| json!({"path": path, "hash": guide_hash, "size": guide.len()}))
            .collect(),
    );
    let candidates = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    let matches = candidates["skills"].as_array().unwrap();
    assert_eq!(matches.len(), 2);
    let labels: HashSet<_> = matches
        .iter()
        .filter_map(|skill| skill["sourceLabel"].as_str())
        .collect();
    assert_eq!(labels, HashSet::from(["Desktop", "example/api"]));
    db::blob(support).unwrap();
    let updated = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    let mut input = json!({"sessionId": session});
    select_preview(&mut input, &updated);
    let downloaded = &updated["skills"][0];
    assert_eq!(downloaded["title"], "Downloading guide");
    assert!(downloaded.get("sourceLabel").is_none());
    input["skillVersions"][downloaded["id"].as_str().unwrap()] = downloaded["version"].clone();
    let labeled = updated["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["sourceLabel"] == "Desktop")
        .unwrap();
    input["skillVersions"][labeled["id"].as_str().unwrap()] = labeled["version"].clone();
    let handoff = handoffs::prepare_with(&f.db, &input).unwrap();
    assert_eq!(handoff.skills, 2);
    assert_eq!(
        handoff.body["skills"][0]["files"][1]["content"],
        "Review these checks."
    );
    assert_eq!(handoff.body["skills"][1]["title"], "Release guide");
    assert!(handoff.body["skills"][1].get("sourceLabel").is_none());

    let checkouts = [f.root.join("acme/web"), f.root.join("beta/web")];
    for checkout in &checkouts {
        fs::create_dir_all(checkout).unwrap();
    }
    let mut renamed_project = f.project.clone();
    renamed_project["sources"] = json!([
        {"id": first_source, "name": "web", "path": checkouts[0]},
        {"id": second_source, "name": "web", "path": checkouts[1]},
    ]);
    db::upsert(&f.db, "projects", project, "", &renamed_project).unwrap();
    let updated = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    let labels: HashSet<_> = updated["skills"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|skill| skill["sourceLabel"].as_str())
        .collect();
    assert_eq!(
        labels,
        checkouts
            .iter()
            .map(|checkout| checkout.to_str().unwrap())
            .collect()
    );
}

#[tokio::test]
async fn handoff_skill_upload_checks_capability_and_reports_the_attachment_count() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4();
    let mut supported = instance(browser);
    supported.2["browserHandoffSkills"] = json!(1);
    let service = Service::start(
        vec![
            instance(browser),
            supported,
            (
                "POST /v2/handoffs".into(),
                201,
                json!({
                    "id": id, "url": format!("{browser}/handoff/{}", "a".repeat(64)),
                }),
            ),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    let (_, records) = claude_records(&[user(json!("Continue the fixture task"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    let project = f.project["id"].as_str().unwrap();
    let skill = uuid::Uuid::new_v4().to_string();
    let content = b"# Shared project skill";
    let hash = db::blob(content).unwrap();
    let mut resource = json!({
        "resourceId": skill, "projectId": project, "kind": "skill", "source": "shared",
        "title": "Shared project skill", "logicalPath": "shared-guide", "revision": 3,
        "files": [{"path": "SKILL.md", "hash": hash, "size": content.len()}],
    });
    db::upsert(&f.db, "resources", &skill, project, &resource).unwrap();
    resource["access"]["mode"] = json!("hidden");
    let hidden = uuid::Uuid::new_v4().to_string();
    resource["resourceId"] = json!(hidden);
    db::upsert(&f.db, "resources", &hidden, project, &resource).unwrap();
    let lock = crate::projects::lock().unwrap();
    let candidates = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    drop(lock);
    assert_eq!(candidates["skills"].as_array().unwrap().len(), 1);
    fs::rename(&f.root, f.root.with_extension("disconnected")).unwrap();
    let disconnected = handoffs::candidates_with(&f.db, &session, None, true).unwrap();
    assert_eq!(disconnected["skills"], candidates["skills"]);
    let selected = &candidates["skills"][0];
    assert_eq!(selected["id"], skill);
    assert_eq!(selected["scope"], "shared");
    input["sessionId"] = json!(session);
    select_preview(&mut input, &candidates);
    input["skillVersions"][&skill] = selected["version"].clone();
    assert!(handoffs::create(input.clone())
        .await
        .unwrap_err()
        .contains("does not support skills"));
    assert_eq!(service.routes(), ["GET /v2/instance"]);
    let receipt = handoffs::create(input).await.unwrap();
    assert_eq!(receipt["skillCount"], 1);
    let upload = service.body("POST /v2/handoffs").unwrap();
    assert_eq!(
        upload["skills"][0]["files"][0]["content"],
        "# Shared project skill"
    );
}

fn instance(browser: &str) -> (String, u16, Value) {
    (
        "GET /v2/instance".into(),
        200,
        json!({"version":1,"browserHandoffs":1,"auth":{"browserOrigin":browser}}),
    )
}

#[tokio::test]
async fn oversized_native_session_cannot_update_or_create_a_handoff() {
    let mut f = Fixture::new();
    let service = Service::start(vec![instance("http://localhost:3000")], None).await;
    let mut request = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    f.project["sharing"]["memory"] = json!(false);
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    sharing_tests::seed(&f);
    let directory = native::codex_home().unwrap().join("sessions");
    let original = fs::read_dir(directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.outbox().len(), 1);
    let shared = f.accept(&f.resources().remove(0));
    let id = shared["resourceId"].as_str().unwrap();
    crate::local_resources::catalog(&f.db, &f.project, "session").unwrap();
    request["sessionId"] = json!(id);
    request["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut request);
    let share = json!({"projectId":f.project["id"],"accountId":request["accountId"],"serviceOrigin":service.url,"kind":"session","resourceId":id});
    let preview = crate::selective_sharing::preview(&f.db, &f.project, &share).unwrap();
    let mut submission = share.clone();
    submission["previewToken"] = preview["previewToken"].clone();

    let original_len = fs::metadata(&original).unwrap().len();
    let oversized_len = crate::history::MAX_FILE + 1;
    let file = fs::OpenOptions::new().write(true).open(&original).unwrap();
    file.set_len(oversized_len).unwrap();
    let size_error = crate::history::SESSION_SIZE_ERROR;
    // Even before the next discovery, a readable older blob must not be used
    // to create a handoff after the native file crosses the limit.
    assert_eq!(
        handoffs::create(request.clone()).await.unwrap_err(),
        size_error
    );
    assert!(service.raw_bodies("POST /v2/handoffs").is_empty());
    assert_eq!(
        crate::selective_sharing::queue(&f.db, &f.project, &submission).unwrap_err(),
        size_error,
    );

    let catalog = crate::local_resources::catalog(&f.db, &f.project, "session").unwrap();
    let local = &catalog["resources"][0];
    assert_eq!(local["resourceId"], id);
    assert_eq!(local["sharedRevision"], shared["revision"]);
    assert_eq!(local["oversizedLocalSession"]["sizeBytes"], oversized_len);
    assert_eq!(local["files"], json!([]));
    assert_eq!(
        handoffs::candidates_with(&f.db, id, None, false).unwrap_err(),
        size_error
    );
    assert_eq!(
        handoffs::create(request.clone()).await.unwrap_err(),
        size_error
    );
    assert!(service.raw_bodies("POST /v2/handoffs").is_empty());

    assert_eq!(
        crate::resource_commands::run_command("preview-share".into(), share.clone(), None)
            .await
            .unwrap_err(),
        size_error,
    );
    assert_eq!(
        crate::selective_sharing::preview(&f.db, &f.project, &share).unwrap_err(),
        size_error,
    );
    indexer::scan(&f.db, &f.project).unwrap();
    assert_eq!(f.resources().as_slice(), std::slice::from_ref(&shared));
    assert!(f.outbox().is_empty());

    file.set_len(original_len).unwrap();
    let recovered = crate::local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert!(recovered["resources"][0]["oversizedLocalSession"].is_null());
    assert!(handoffs::candidates_with(&f.db, id, None, false).is_ok());
}

#[tokio::test]
async fn oversized_claude_handoff_uses_the_reviewed_current_dialogue() {
    use std::io::Write;

    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let link = format!("{browser}/handoff/{}", "a".repeat(64));
    let service = Service::start(
        vec![
            instance(browser),
            (
                "POST /v2/handoffs".into(),
                201,
                json!({"id":uuid::Uuid::new_v4(),"url":link}),
            ),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let credential = format!("sk-{}", "a".repeat(32));
    let (native_id, mut records) = claude_records(&[
        user(json!("Original question")),
        assistant(
            json!([{"type":"text","text":format!("Latest answer using {credential}")},
            {"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"private-command"}}]),
        ),
        user(json!([{"type":"tool_result","tool_use_id":"tool-1","content":"private output"}])),
    ]);
    for record in &mut records {
        record["cwd"] = json!(f.root);
    }
    let directory = native::claude_home().unwrap().join("projects/fixture");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{native_id}.jsonl"));
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(&native::encode(&records[..1])).unwrap();
    let padding = native::encode(&[json!({"type":"progress","detail":"x".repeat(1024 * 1024)})]);
    for _ in 0..=crate::history::MAX_FILE / padding.len() as u64 {
        file.write_all(&padding).unwrap();
    }
    assert!(file.metadata().unwrap().len() > crate::history::MAX_FILE);
    file.write_all(&native::encode(&records[1..])).unwrap();
    drop(file);

    let catalog = crate::local_resources::catalog(&f.db, &f.project, "session").unwrap();
    assert_eq!(catalog["errors"], json!([]));
    let id = catalog["resources"][0]["resourceId"].as_str().unwrap();
    let review = || async {
        let opened = serde_json::to_value(
            crate::transcript::open_transcript(id.into(), None, Some(true))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(opened["sessionSnapshot"], Value::Null);
        let selection =
            serde_json::from_value(json!({"localContentRevision":opened["localContentRevision"]}))
                .unwrap();
        crate::handoffs::candidates_with(&f.db, id, Some(&selection), false).unwrap()
    };

    input["sessionId"] = json!(id);
    input["requestId"] = json!(uuid::Uuid::new_v4());
    input["includeToolCalls"] = json!(true);
    let candidates = review().await;
    assert_eq!(candidates["session"]["messageCount"], 2);
    assert_eq!(candidates["session"]["toolCallCount"], 0);
    select_preview(&mut input, &candidates);
    assert!(service.routes().is_empty(), "review makes no request");

    let more = json!({"type":"user","message":{"role":"user","content":"After the first review"},
        "sessionId":native_id,"cwd":f.root});
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&native::encode(&[more])).unwrap();
    assert_eq!(
        handoffs::create(input.clone()).await.unwrap_err(),
        handoffs::REVIEW_CHANGED
    );
    assert!(service.raw_bodies("POST /v2/handoffs").is_empty());

    let before = crate::scan_cache::FileStamp::of(&path).unwrap();
    let current = review().await;
    // The file stamp and title can still match after a same-size edit on a
    // filesystem that only exposes modification time. A stale dialogue hash
    // must never authorize a send even when the revision check succeeds.
    input["sessionSnapshot"]["localContentRevision"] =
        current["sessionSnapshot"]["localContentRevision"].clone();
    assert_eq!(
        handoffs::create(input.clone()).await.unwrap_err(),
        handoffs::REVIEW_CHANGED
    );
    assert!(service.raw_bodies("POST /v2/handoffs").is_empty());
    select_preview(&mut input, &current);
    let receipt = handoffs::create(input).await.unwrap();
    assert_eq!(receipt["url"], link);
    assert_eq!(receipt["messageCount"], 3);
    assert_eq!(receipt["redactionCount"], 1);
    let upload = service.body("POST /v2/handoffs").unwrap();
    assert_eq!(upload["includeToolCalls"], false);
    assert_eq!(
        upload["turns"],
        json!([
            {"role":"user","text":"Original question"},
            {"role":"assistant","text":"Latest answer using [REDACTED]"},
            {"role":"user","text":"After the first review"},
        ])
    );
    assert!(f.outbox().is_empty());
    assert_eq!(crate::scan_cache::FileStamp::of(&path), Some(before));
}

#[tokio::test]
async fn create_handoff_posts_the_reviewed_payload_and_validates_the_link() {
    let mut f = Fixture::new();
    let id = uuid::Uuid::new_v4().to_string();
    let browser = "http://localhost:3000";
    let created = |url: &str| json!({"id":id,"url":url,"createdAt":"2026-11-28T00:00:00Z","expiresAt":"2026-12-05T00:00:00Z"});
    let token = "a".repeat(64);
    let link = format!("{browser}/handoff/{token}");
    let service = Service::start(
        vec![
            instance(browser),
            ("POST /v2/handoffs".into(), 201, created(&link)),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue the release")),
        assistant(json!([{"type":"text","text":"Release is ready"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    let memory = shared_memory(&f, "release.md", "Tag after checks.\n");
    let request = uuid::Uuid::new_v4().to_string();
    input["sessionId"] = json!(session);
    input["memoryIds"] = json!([memory]);
    input["requestId"] = json!(request);
    input["handoffNote"] = json!("Finish the tag");
    review(&f.db, &mut input);
    let result = handoffs::create(input.clone()).await.unwrap();
    assert_eq!(result["id"], id);
    assert_eq!(result["url"], link);
    assert_eq!(result["expiresAt"], "2026-12-05T00:00:00Z");
    assert_eq!(result["requestId"], request);
    assert_eq!(result["messageCount"], 2);
    assert_eq!(result["toolCallCount"], 0);
    assert_eq!(result["memoryCount"], 1);
    assert_eq!(result["redactionCount"], 0);
    assert_eq!(
        service.routes(),
        vec!["GET /v2/instance", "POST /v2/handoffs"]
    );
    let body = service.body("POST /v2/handoffs").unwrap();
    assert_eq!(body["requestId"], request);
    assert_eq!(body["title"], "claude handoff session");
    assert_eq!(body["handoffNote"], "Finish the tag");
    assert_eq!(body["memories"][0]["content"], "Tag after checks.\n");
    assert_eq!(body["turns"][1]["text"], "Release is ready");
    assert!(f.outbox().is_empty());
    drop(service);

    // A link to another origin, scheme or path is never returned, and the
    // path is exactly one Dashboard handoff token.
    for spoofed in [
        format!("https://localhost:3000/handoff/{token}"),
        format!("http://localhost:3001/handoff/{token}"),
        format!("http://evil.example/handoff/{token}"),
        "http://localhost:3000/login?next=/handoff/x".to_owned(),
        format!("http://user@localhost:3000/handoff/{token}"),
        "http://localhost:3000/handoff/".to_owned(),
        "http://localhost:3000/handoff/abc/def".to_owned(),
        format!("http://localhost:3000/handoff/{token}/def"),
        format!("http://localhost:3000/handoff/{token}?next=/login"),
        format!("http://localhost:3000/handoff/{token}#fragment"),
        format!("http://localhost:3000/handoff/{}", token.to_uppercase()),
        format!("http://localhost:3000/handoff/{}", &token[1..]),
        format!("http://localhost:3000/handoff/{}g", &token[1..]),
        "http://localhost:3000/handoff/secret-token".to_owned(),
    ] {
        let service = Service::start(
            vec![
                instance(browser),
                ("POST /v2/handoffs".into(), 201, created(&spoofed)),
            ],
            None,
        )
        .await;
        input["serviceOrigin"] = json!(service.url);
        signed_in(&mut f, &service.url);
        // Blobs are scoped to the service: store the session for this one.
        let (session, _) = stored_session(&f, "claude", &records);
        input["sessionId"] = json!(session);
        input["memoryIds"] = json!([]);
        review(&f.db, &mut input);
        let error = handoffs::create(input.clone()).await.unwrap_err();
        assert!(
            error.contains("unexpected handoff link"),
            "{spoofed}: {error}"
        );
    }
}

#[tokio::test]
async fn browser_handoff_project_receipt_preserves_the_reviewed_audience_on_retry() {
    let mut f = Fixture::new();
    let handoff_id = uuid::Uuid::new_v4().to_string();
    let browser = "http://localhost:3000";
    let link = format!("{browser}/handoff/{handoff_id}");
    let mut capabilities = instance(browser);
    capabilities.2["browserHandoffProjects"] = json!(1);
    let receipt = |url: &str| json!({"id":handoff_id,"url":url,"createdAt":"2026-11-28T00:00:00Z","expiresAt":"2026-12-05T00:00:00Z"});
    let service = Service::start(
        vec![
            instance(browser),
            capabilities,
            (
                "POST /v2/handoffs".into(),
                201,
                receipt(&format!("{browser}/handoff/{}", "a".repeat(64))),
            ),
            ("POST /v2/handoffs".into(), 200, receipt(&link)),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[user(json!("Continue the synthetic task"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    input["sessionId"] = json!(session);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    input["projectId"] = f.project["id"].clone();
    review(&f.db, &mut input);

    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert!(
        error.contains("does not support project handoffs"),
        "{error}"
    );
    assert!(service.raw_bodies("POST /v2/handoffs").is_empty());

    let other_project = json!(uuid::Uuid::new_v4().to_string());
    let mut wrong_audience = input.clone();
    wrong_audience["projectId"] = other_project;
    assert_eq!(
        handoffs::create(wrong_audience).await.unwrap_err(),
        handoffs::REVIEW_CHANGED
    );
    assert!(service.raw_bodies("POST /v2/handoffs").is_empty());

    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert!(error.contains("unexpected handoff link"), "{error}");
    let mut changed = input.clone();
    changed.as_object_mut().unwrap().remove("projectId");
    let error = handoffs::create(changed).await.unwrap_err();
    assert!(
        error.contains("already used for a different handoff"),
        "{error}"
    );
    assert_eq!(handoffs::create(input).await.unwrap()["url"], link);
    let attempts = service.raw_bodies("POST /v2/handoffs");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0], attempts[1]);
    assert_eq!(
        service.body("POST /v2/handoffs").unwrap()["projectId"],
        f.project["id"]
    );
}

/// A consumer can't add a handoff to a project with knowledge roles. The
/// refusal's code says so, and the person reads that an unlisted link works.
/// The refusal is final, so the unlisted link isn't held to the refused bytes.
#[tokio::test]
async fn a_consumers_refused_project_handoff_says_an_unlisted_link_still_works() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let refusal = "Only contributors can share a handoff with the project.";
    let handoff_id = uuid::Uuid::new_v4().to_string();
    // An unlisted link carries its key, not the handoff's ID.
    let link = format!("{browser}/handoff/{}", "a".repeat(64));
    let receipt = json!({"id":handoff_id,"url":link,"createdAt":"2026-11-28T00:00:00Z","expiresAt":"2026-12-05T00:00:00Z"});
    for (body, expected, consumer) in [
        (
            json!({"error":refusal,"code":"knowledge_role_consumer"}),
            handoffs::CONSUMER_PROJECT_HANDOFF,
            true,
        ),
        // Any other refusal keeps the service's message and the request.
        (json!({"error":refusal}), refusal, false),
    ] {
        let mut capabilities = instance(browser);
        capabilities.2["browserHandoffProjects"] = json!(1);
        let service = Service::start(
            vec![
                capabilities,
                ("POST /v2/handoffs".into(), 403, body),
                ("POST /v2/handoffs".into(), 201, receipt.clone()),
            ],
            None,
        )
        .await;
        let mut input = signed_in(&mut f, &service.url);
        save_project(&mut f, false);
        let (_, records) = claude_records(&[
            user(json!("Continue")),
            assistant(json!([{"type":"text","text":"Ok"}])),
        ]);
        input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
        input["projectId"] = f.project["id"].clone();
        input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
        review(&f.db, &mut input);
        let error = handoffs::create_outcome(input.clone()).await.unwrap_err();
        assert_eq!(error.message, expected);
        assert_eq!(error.preserve_request_id, !consumer);
        assert_eq!(
            service.body("POST /v2/handoffs").unwrap()["projectId"],
            f.project["id"]
        );
        if !consumer {
            continue;
        }
        let mut unlisted = input;
        unlisted.as_object_mut().unwrap().remove("projectId");
        assert_eq!(handoffs::create(unlisted).await.unwrap()["url"], link);
        let sent = service.raw_bodies("POST /v2/handoffs");
        assert_eq!(sent.len(), 2);
        assert!(serde_json::from_slice::<Value>(&sent[1]).unwrap()["projectId"].is_null());
    }
}

#[tokio::test]
async fn desktop_mcp_browser_handoffs_require_separate_consent_and_dispatch_to_the_service() {
    use crate::plugin_connection;
    use crate::plugin_process::{AssistantApp, Peer, ProcessIdentity};
    use uuid::Uuid;

    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let handoff_id = Uuid::new_v4().to_string();
    let project_id = f.project["id"].clone();
    let link = format!("{browser}/handoff/{handoff_id}");
    let created_at = "2026-11-28T00:00:00Z";
    let personal_id = Uuid::new_v4().to_string();
    let creator = db::get(&f.db, "user").unwrap();
    let listing = json!({"items":[{"id":handoff_id,"creatorId":Uuid::new_v4().to_string(),"title":"Synthetic handoff",
        "projectId":project_id,"projectName":"Test project","createdAt":created_at,"url":link},
        {"id":personal_id,"creatorId":creator,"title":"Personal synthetic handoff","projectId":null,"projectName":null,
        "createdAt":created_at,"url":format!("{browser}/handoff/{personal_id}")}],"nextCursor":"next-fixture"});
    let receipt = json!({"id":handoff_id,"url":link,"createdAt":created_at,"expiresAt":"2026-12-05T00:00:00Z"});
    let envelope = |content: &Value| json!({"structuredContent":content,"content":[{"type":"text","text":content.to_string()}]});
    let mut capabilities = instance(browser);
    capabilities.2["browserHandoffProjects"] = json!(1);
    capabilities.2["desktopConnector"] = json!(1);
    let service = Service::start(
        vec![
            capabilities,
            ("POST /v2/connector/tools".into(), 200, envelope(&listing)),
            ("POST /v2/connector/tools".into(), 200, envelope(&receipt)),
        ],
        None,
    )
    .await;
    signed_in(&mut f, &service.url);
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let secret = "c".repeat(64);
    let connect = |app| {
        let id = Uuid::new_v4().to_string();
        let request =
            plugin_connection::initialize_session(&id, &secret, "Fixture", &peer, Some(app))
                .unwrap();
        (id, request["requestId"].clone())
    };
    let (legacy, request) = connect(AssistantApp::Codex);
    plugin_connection::plugin_authorization("approve".into(), json!({"requestId":request}))
        .await
        .unwrap();
    let list_args = json!({"limit":2,"cursor":"previous-fixture"});
    let create_args = json!({"requestId":Uuid::new_v4().to_string(),"projectId":project_id,"title":"Synthetic handoff",
        "source":"codex","includeToolCalls":false,"turns":[{"role":"user","text":"Continue the fixture only."}],"memories":[]});
    for (name, args) in [
        ("list_handoffs", &list_args),
        ("create_handoff", &create_args),
    ] {
        assert!(
            crate::plugin_mcp::call_session(&legacy, &secret, name, args)
                .await
                .is_err()
        );
    }
    assert!(service.routes().is_empty());
    let (allowed, request) = connect(AssistantApp::ClaudeCode);
    plugin_connection::plugin_authorization("approve".into(), json!({"requestId":request,"scopes":[
        "orka.read",plugin_connection::HANDOFF_READ_SCOPE,plugin_connection::HANDOFF_CREATE_SCOPE
    ]})).await.unwrap();
    for (name, args, expected) in [
        ("list_handoffs", &list_args, &listing),
        ("create_handoff", &create_args, &receipt),
    ] {
        let result = crate::plugin_mcp::call_session(&allowed, &secret, name, args)
            .await
            .unwrap();
        assert_eq!(&result["structuredContent"], expected);
    }
    let requests = service.raw_bodies("POST /v2/connector/tools");
    assert_eq!(requests.len(), 2);
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0]).unwrap(),
        json!({"name":"list_handoffs","arguments":list_args})
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[1]).unwrap(),
        json!({"name":"create_handoff","arguments":create_args})
    );
}

#[tokio::test]
async fn claude_handoffs_need_only_a_project_and_a_goal() {
    use crate::plugin_connection;
    use crate::plugin_process::{AssistantApp, Peer, ProcessIdentity};
    use uuid::Uuid;

    let mut f = Fixture::new();
    let project_id = f.project["id"].clone();
    let source_id = Uuid::new_v4().to_string();
    let decision_id = Uuid::new_v4().to_string();
    let envelope = |content: Value| json!({"structuredContent":content,"content":[{"type":"text","text":content.to_string()}]});
    let excerpt = crate::memory_context::format_decision("Keep the fixture.", "It is synthetic.");
    let decision = json!({"id":decision_id,"sourceId":source_id,"kind":"memory","revision":1});
    let mut item = decision.clone();
    item["scope"] = json!("");
    item["truncated"] = json!(false);
    item["excerpt"] = json!(excerpt);
    let decisions = envelope(json!({"items":[item],"nextCursor":null}));
    let handoff = envelope(json!({"sources":[]}));
    let decided = envelope(json!({"sources":[decision]}));
    let mut capabilities = instance("http://localhost:3000");
    capabilities.2["desktopConnector"] = json!(1);
    let tools = "POST /v2/connector/tools";
    let service = Service::start(
        vec![
            capabilities,
            (tools.into(), 200, handoff.clone()),
            (tools.into(), 200, decisions.clone()),
            (tools.into(), 200, decided.clone()),
            (tools.into(), 200, decisions),
        ],
        None,
    )
    .await;
    signed_in(&mut f, &service.url);
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let (id, secret) = (Uuid::new_v4().to_string(), "d".repeat(64));
    let request = plugin_connection::initialize_session(
        &id,
        &secret,
        "Fixture",
        &peer,
        Some(AssistantApp::ClaudeCode),
    )
    .unwrap();
    plugin_connection::plugin_authorization(
        "approve".into(),
        json!({"requestId":request["requestId"],"scopes":["orka.read"]}),
    )
    .await
    .unwrap();

    // The service defaults both selection lists to empty.
    let minimal = json!({"projectId":project_id,"goal":"Continue the fixture."});
    let result = crate::plugin_mcp::call_session(&id, &secret, "prepare_claude_handoff", &minimal)
        .await
        .unwrap();
    assert_eq!(result, handoff);
    // A decision source's decisions join the empty resource selection.
    let mut with_decisions = minimal.clone();
    with_decisions["decisionSourceId"] = json!(source_id);
    let result =
        crate::plugin_mcp::call_session(&id, &secret, "prepare_claude_handoff", &with_decisions)
            .await
            .unwrap();
    assert_eq!(result, decided);
    let calls: Vec<Value> = service
        .raw_bodies(tools)
        .iter()
        .map(|body| serde_json::from_slice(body).unwrap())
        .collect();
    let mut selected = minimal.clone();
    selected["resourceIds"] = json!([decision_id]);
    assert_eq!(calls.len(), 4);
    assert_eq!(
        calls[0],
        json!({"name":"prepare_claude_handoff","arguments":minimal})
    );
    assert_eq!(
        calls[2],
        json!({"name":"prepare_claude_handoff","arguments":selected})
    );
    for check in [&calls[1], &calls[3]] {
        assert_eq!(check["name"], "get_project_context");
    }
}

#[tokio::test]
async fn create_handoff_requires_service_support_and_a_stable_account() {
    let mut f = Fixture::new();
    for instance_route in [
        (
            "GET /v2/instance".to_owned(),
            200,
            json!({"version":1,"auth":{}}),
        ),
        (
            "GET /v2/instance".to_owned(),
            404,
            json!({"error":"Not found"}),
        ),
        (
            "GET /v2/instance".to_owned(),
            200,
            json!({"version":1,"browserHandoffs":1,"auth":{"browserOrigin":"javascript:alert(1)"}}),
        ),
    ] {
        let unsupported = instance_route.2["browserHandoffs"] != 1;
        let service = Service::start(vec![instance_route], None).await;
        let mut input = signed_in(&mut f, &service.url);
        save_project(&mut f, false);
        let (_, records) = claude_records(&[
            user(json!("Continue")),
            assistant(json!([{"type":"text","text":"Ok"}])),
        ]);
        input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
        review(&f.db, &mut input);
        let error = handoffs::create(input).await.unwrap_err();
        if unsupported {
            assert_eq!(error, handoffs::UNSUPPORTED);
        } else {
            assert!(error.contains("invalid browser address"), "{error}");
        }
        assert_eq!(service.routes(), vec!["GET /v2/instance"]);
    }

    // The account changes while the service checks support: nothing is sent.
    let switched: Hook = Box::new(|route| {
        if route == "GET /v2/instance" {
            let db = db::open().unwrap();
            db::set(&db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
        }
    });
    let service = Service::start(
        vec![
            instance("http://localhost:3000"),
            (
                "POST /v2/handoffs".into(),
                201,
                json!({"id":uuid::Uuid::new_v4().to_string(),"url":"http://localhost:3000/handoff/x"}),
            ),
        ],
        Some(switched),
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
    review(&f.db, &mut input);
    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert_eq!(error, handoffs::SCOPE_CHANGED);
    assert_eq!(service.routes(), vec!["GET /v2/instance"]);
    // A request for another account or service never reaches the network.
    input["accountId"] = json!(uuid::Uuid::new_v4().to_string());
    assert_eq!(
        handoffs::create(input).await.unwrap_err(),
        handoffs::SCOPE_CHANGED
    );
    assert_eq!(service.routes(), vec!["GET /v2/instance"]);
}

#[tokio::test]
async fn list_and_revoke_handoffs_stay_scoped_and_tolerate_older_services() {
    let mut f = Fixture::new();
    let older = Service::start(
        vec![("GET /v2/instance".into(), 200, json!({"version":1}))],
        None,
    )
    .await;
    let scope = signed_in(&mut f, &older.url);
    let account = scope["accountId"].as_str().map(str::to_owned);
    let origin = Some(older.url.clone());
    assert_eq!(
        handoffs::list_with(account.clone(), origin.clone())
            .await
            .unwrap(),
        json!({"supported":false,"handoffs":[]})
    );
    assert_eq!(older.routes(), vec!["GET /v2/instance"]);
    drop(older);

    let browser = "http://localhost:3000";
    let token = "f".repeat(64);
    let active = uuid::Uuid::new_v4().to_string();
    let linked = uuid::Uuid::new_v4().to_string();
    let spoofed = uuid::Uuid::new_v4().to_string();
    let revoked = uuid::Uuid::new_v4().to_string();
    let behind_mac_clock = uuid::Uuid::new_v4().to_string();
    let service = Service::start(
        vec![
            instance(browser),
            (
                "GET /v2/handoffs".into(),
                200,
                // orka-api lists `{"items":[...]}` without links: tokens are not recoverable.
                json!({"items":[
                    {"id":active,"title":"Release","source":"claude","includeToolCalls":false,"createdAt":"2026-11-28T00:00:00Z","expiresAt":"2999-01-01T00:00:00Z","memoryCount":2,"messageCount":4,"toolCallCount":0,"payloadBytes":321,"token":"never-returned"},
                    {"id":linked,"title":"Linked","url":format!("{browser}/handoff/{token}"),"expiresAt":"2999-01-01T00:00:00Z"},
                    {"id":spoofed,"title":"Spoofed","url":format!("https://evil.example/handoff/{token}"),"expiresAt":"2999-01-01T00:00:00Z"},
                    {"id":revoked,"title":"Revoked","revokedAt":"2026-11-27T00:00:00Z"},
                    {"id":behind_mac_clock,"title":"Still active on server","expiresAt":"2020-01-01T00:00:00Z"}
                ]}),
            ),
            (
                format!("DELETE /v2/handoffs/{active}"),
                204,
                Value::Null,
            ),
        ],
        None,
    )
    .await;
    let scope = signed_in(&mut f, &service.url);
    let account = scope["accountId"].as_str().map(str::to_owned);
    let origin = Some(service.url.clone());
    let listed = handoffs::list_with(account.clone(), origin.clone())
        .await
        .unwrap();
    assert_eq!(listed["supported"], true);
    let handoffs = listed["handoffs"].as_array().unwrap();
    assert_eq!(handoffs.len(), 4);
    assert_eq!(handoffs[0]["id"], active);
    assert!(handoffs[0]["url"].is_null());
    assert_eq!(handoffs[0]["memoryCount"], 2);
    assert_eq!(handoffs[0]["messageCount"], 4);
    assert_eq!(handoffs[0]["includeToolCalls"], false);
    assert!(handoffs[0].get("token").is_none());
    assert_eq!(handoffs[1]["id"], linked);
    assert_eq!(handoffs[1]["url"], format!("{browser}/handoff/{token}"));
    assert_eq!(handoffs[2]["id"], spoofed);
    assert!(handoffs[2]["url"].is_null());
    assert_eq!(handoffs[3]["id"], behind_mac_clock);

    assert_eq!(
        handoffs::revoke_with("not-a-uuid".into(), account.clone(), origin.clone())
            .await
            .unwrap_err(),
        "Invalid handoff"
    );
    assert_eq!(
        handoffs::revoke_with(active.clone(), account.clone(), origin.clone())
            .await
            .unwrap(),
        json!({"id":active,"revoked":true})
    );
    // Revocation under another account never reaches the service.
    assert_eq!(
        handoffs::revoke_with(
            active.clone(),
            Some(uuid::Uuid::new_v4().to_string()),
            origin.clone()
        )
        .await
        .unwrap_err(),
        handoffs::SCOPE_CHANGED
    );
    assert_eq!(
        handoffs::list_with(account, Some("https://other.example".into()))
            .await
            .unwrap_err(),
        handoffs::SCOPE_CHANGED
    );
    assert_eq!(
        service.routes(),
        vec![
            "GET /v2/instance".to_owned(),
            "GET /v2/handoffs".to_owned(),
            format!("DELETE /v2/handoffs/{active}"),
        ]
    );
}

#[tokio::test]
async fn only_a_complete_readable_active_list_can_confirm_an_absent_handoff() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4().to_string();
    let invalid = [
        json!({}),
        json!({"items":{}}),
        json!({"items":[{"id":id},{"title":"Missing ID"}]}),
        json!({"items":[{"id":"not-a-uuid","revoked":true}]}),
        json!({"items":[{"id":id,"revokedAt":false}]}),
        json!({"items":[{"id":id,"title":{}}]}),
    ];
    let mut routes = Vec::new();
    for body in invalid.iter().cloned().chain([json!({"items":[]})]) {
        routes.push(instance(browser));
        routes.push(("GET /v2/handoffs".into(), 200, body));
    }
    let service = Service::start(routes, None).await;
    let scope = signed_in(&mut f, &service.url);
    let account = scope["accountId"].as_str().map(str::to_owned);
    let origin = Some(service.url.clone());
    for body in invalid {
        let error = handoffs::list_with(account.clone(), origin.clone())
            .await
            .unwrap_err();
        assert!(error.contains("invalid list"), "{body}: {error}");
    }
    assert_eq!(
        handoffs::list_with(account, origin).await.unwrap(),
        json!({"supported":true,"handoffs":[]})
    );
}

/// Replace a stored session's snapshot, as a sync after new local turns would.
fn replace_snapshot(f: &Fixture, session: &str, records: &[Value]) {
    let mut resource = crate::governance::resource(&f.db, session).unwrap();
    let bytes = native::encode(records);
    resource["files"] =
        json!([{"path":"session.jsonl","hash":db::blob(&bytes).unwrap(),"size":bytes.len()}]);
    db::upsert(
        &f.db,
        "resources",
        session,
        f.project["id"].as_str().unwrap(),
        &resource,
    )
    .unwrap();
}

#[tokio::test]
async fn retrying_a_request_id_resends_the_exact_snapshot_after_new_turns() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4().to_string();
    let link = format!("{browser}/handoff/{}", "a".repeat(64));
    let receipt = json!({"id":id,"url":link,"createdAt":"2026-11-28T00:00:00Z","expiresAt":"2026-12-05T00:00:00Z"});
    let service = Service::start(
        vec![
            instance(browser),
            // The first acknowledgement is lost, then the service is briefly down.
            ("POST /v2/handoffs".into(), DROP, Value::Null),
            (
                "POST /v2/handoffs".into(),
                503,
                json!({"error":"Service unavailable"}),
            ),
            ("POST /v2/handoffs".into(), 200, receipt),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue the release")),
        assistant(json!([{"type":"text","text":"Release is ready"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    input["sessionId"] = json!(session);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut input);

    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert_eq!(error, handoffs::UNCONFIRMED);
    assert!(!error.contains("Nothing was shared"), "{error}");

    // The session grows locally before the user retries.
    let mut newer = records.clone();
    let mut answer = assistant(json!([{"type":"text","text":"New turn since first try"}]));
    answer["sessionId"] = records[0]["sessionId"].clone();
    answer["cwd"] = records[0]["cwd"].clone();
    newer.push(answer);
    replace_snapshot(&f, &session, &newer);

    let mut different = input.clone();
    review(&f.db, &mut different);
    assert_eq!(
        handoffs::create(different).await.unwrap_err(),
        "This request ID was already used for a different handoff"
    );

    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert_eq!(error, handoffs::UNCONFIRMED);
    let result = handoffs::create(input.clone()).await.unwrap();
    assert_eq!(result["id"], id);
    assert_eq!(result["url"], link);
    assert_eq!(result["messageCount"], 2);
    let sent = service.raw_bodies("POST /v2/handoffs");
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|body| *body == sent[0]), "bodies differ");
    assert!(!String::from_utf8_lossy(&sent[0]).contains("New turn since first try"));

    // A confirmed handoff releases cached bytes. Sending the updated version requires a new review.
    assert_eq!(
        handoffs::create(input.clone()).await.unwrap_err(),
        handoffs::REVIEW_CHANGED
    );
    review(&f.db, &mut input);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    handoffs::create(input).await.unwrap();
    let sent = service.raw_bodies("POST /v2/handoffs");
    assert!(String::from_utf8_lossy(&sent[3]).contains("New turn since first try"));
}

#[tokio::test]
async fn create_handoff_reports_service_rejections_and_unsent_failures() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let secret_message = "This handoff still contains a recognized secret. Nothing was shared.";
    for (status, body, expected) in [
        (
            422,
            json!({"error":secret_message,"code":"HANDOFF_SECRET"}),
            format!("{}: {secret_message}", handoffs::SECRET_CODE),
        ),
        (
            413,
            json!({"error":"Handoff exceeds payload size limit"}),
            handoffs::TOO_LARGE.to_owned(),
        ),
        (
            429,
            json!({"error":"You reached the hourly limit for new handoffs. Try again later."}),
            "You reached the hourly limit for new handoffs. Try again later.".to_owned(),
        ),
        (
            404,
            json!({"error":"Handoff unavailable"}),
            handoffs::UNSUPPORTED.to_owned(),
        ),
        (
            409,
            json!({"error":"This request ID was already used for a different handoff"}),
            "This request ID was already used for a different handoff".to_owned(),
        ),
        (DROP, Value::Null, handoffs::UNCONFIRMED.to_owned()),
        (
            500,
            json!({"error":"Service unavailable"}),
            handoffs::UNCONFIRMED.to_owned(),
        ),
        // A success without a receipt may still have been stored.
        (201, Value::Null, handoffs::UNCONFIRMED.to_owned()),
    ] {
        let service = Service::start(
            vec![
                instance(browser),
                ("POST /v2/handoffs".into(), status, body),
            ],
            None,
        )
        .await;
        let mut input = signed_in(&mut f, &service.url);
        save_project(&mut f, false);
        let (_, records) = claude_records(&[
            user(json!("Continue")),
            assistant(json!([{"type":"text","text":"Ok"}])),
        ]);
        input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
        review(&f.db, &mut input);
        let error = handoffs::create(input).await.unwrap_err();
        assert_eq!(error, expected, "{status}");
        if !matches!(status, 413 | 422) {
            assert!(!error.contains("Nothing was shared"), "{status}: {error}");
        }
        assert_eq!(
            service.routes(),
            vec!["GET /v2/instance", "POST /v2/handoffs"]
        );
    }

    // Only a failure before anything is sent says that nothing was shared.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut input = signed_in(&mut f, &url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
    review(&f.db, &mut input);
    assert_eq!(
        handoffs::create(input).await.unwrap_err(),
        handoffs::NOT_SENT
    );
}

#[test]
fn memory_file_names_never_carry_credentials_into_slugs() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let session = stored_session(&f, "claude", &records).0;
    let marker = format!("AKIA{}", "A".repeat(16));
    let memory = shared_memory(&f, &format!("{marker}.md"), "General notes");
    let prepared = prepare(&session, json!({"memoryIds":[memory]}));
    let payload = &prepared.body["memories"][0];
    assert_eq!(payload["title"], "[REDACTED].md");
    assert_eq!(payload["slug"], "redacted");
    let text = String::from_utf8(prepared.bytes.clone()).unwrap();
    assert!(!text
        .to_ascii_lowercase()
        .contains(&marker.to_ascii_lowercase()));
    let candidates = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
    let listed = candidates["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == memory)
        .unwrap();
    assert_eq!(listed["slug"], "redacted");
    assert!(!candidates
        .to_string()
        .to_ascii_lowercase()
        .contains(&marker.to_ascii_lowercase()));
}

#[test]
fn memories_fit_the_service_limit_after_truncation_and_redaction() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let session = stored_session(&f, "claude", &records).0;
    let limit = handoffs::MEMORY_LIMIT;
    assert_eq!(limit, 524_288);
    let oversized = shared_memory(&f, "large.md", &"a".repeat(524_289));
    // Exactly at the limit, but redaction makes the secret longer.
    let growing = shared_memory(
        &f,
        "growing.md",
        &format!("API_KEY=x\n{}", "b".repeat(limit - 10)),
    );
    let multibyte = shared_memory(&f, "multibyte.md", &"é".repeat(limit / 2 + 7));
    let prepared = prepare(
        &session,
        json!({"memoryIds":[oversized, growing, multibyte]}),
    );
    for memory in prepared.body["memories"].as_array().unwrap() {
        let content = memory["content"].as_str().unwrap();
        assert!(
            content.len() <= 524_288,
            "{}: {}",
            memory["slug"],
            content.len()
        );
        assert!(
            content.contains("bytes in the original memory]"),
            "{}",
            memory["slug"]
        );
    }
    let growing = prepared.body["memories"][1]["content"].as_str().unwrap();
    assert!(growing.starts_with("API_KEY=[REDACTED]\n"));
    assert!(prepared.body["memories"][0]["content"]
        .as_str()
        .unwrap()
        .ends_with("[truncated; 524289 bytes in the original memory]\n"));
}

#[test]
fn live_claude_forks_never_read_through_a_replaced_parent_directory() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let (native_id, records) = claude_records(&[
        user(json!("Original fork text")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    let native_directory = native::claude_home().unwrap().join("projects").join("repo");
    let outside = f._home.path().join("unrelated");
    fs::create_dir_all(&native_directory).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let path = native_directory.join(format!("{native_id}.jsonl"));
    let mut live = records.clone();
    live[0]["message"]["content"] = json!("Live fork text");
    fs::write(&path, native::encode(&live)).unwrap();
    let mut unrelated = records.clone();
    unrelated[0]["message"]["content"] = json!("Unrelated fixture text");
    fs::write(
        outside.join(path.file_name().unwrap()),
        native::encode(&unrelated),
    )
    .unwrap();
    db::set(
        &f.db,
        &format!("sessionFork:{session}"),
        &json!({"nativeId":native_id}),
    )
    .unwrap();
    let mut binding = indexer::binding(&f.db, &session).unwrap();
    binding["paths"] = json!([path]);
    db::upsert(
        &f.db,
        "bindings",
        &session,
        f.project["id"].as_str().unwrap(),
        &binding,
    )
    .unwrap();
    // A legitimate fork reads its current native file.
    assert_eq!(
        prepare(&session, json!({})).body["turns"][0]["text"],
        "Live fork text"
    );
    // A live file can change while the catalog revision stays fixed.
    let mut reviewed = json!({"sessionId": session});
    review(&f.db, &mut reviewed);
    let mut next_turn = live[0].clone();
    next_turn["message"]["content"] = json!("Continue after the dialog opened");
    live.push(next_turn);
    fs::write(&path, native::encode(&live)).unwrap();
    assert_eq!(
        handoffs::prepare_with(&f.db, &reviewed).err().unwrap(),
        handoffs::REVIEW_CHANGED
    );
    fs::rename(&native_directory, native_directory.with_extension("parked")).unwrap();
    std::os::unix::fs::symlink(&outside, &native_directory).unwrap();
    // The replaced parent resolves outside the Claude home: use the stored copy.
    assert_eq!(
        prepare(&session, json!({})).body["turns"][0]["text"],
        "Original fork text"
    );

    // Inside the Claude home, a file at the fork's path can still hold a
    // different session's transcript; never read that one live.
    fs::remove_file(&native_directory).unwrap();
    let other_directory = native::claude_home()
        .unwrap()
        .join("projects")
        .join("other");
    fs::create_dir_all(&other_directory).unwrap();
    let (_, other) = claude_records(&[
        user(json!("Another session's private text")),
        assistant(json!([{"type":"text","text":"Other answer"}])),
    ]);
    fs::write(
        other_directory.join(path.file_name().unwrap()),
        native::encode(&other),
    )
    .unwrap();
    std::os::unix::fs::symlink(&other_directory, &native_directory).unwrap();
    let prepared = prepare(&session, json!({}));
    assert_eq!(prepared.body["turns"][0]["text"], "Original fork text");
    let text = String::from_utf8(prepared.bytes).unwrap();
    assert!(!text.contains("Another session's private text"), "{text}");
    assert!(!text.contains("Other answer"), "{text}");
}

#[test]
fn corrupt_live_claude_fork_falls_back_to_stored_snapshot() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let (native_id, records) = claude_records(&[
        user(json!("Original fork text")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    let native_directory = native::claude_home().unwrap().join("projects").join("repo");
    fs::create_dir_all(&native_directory).unwrap();
    let path = native_directory.join(format!("{native_id}.jsonl"));
    fs::write(&path, "not valid jsonl {\n").unwrap();
    db::set(
        &f.db,
        &format!("sessionFork:{session}"),
        &json!({"nativeId":native_id}),
    )
    .unwrap();
    let mut binding = indexer::binding(&f.db, &session).unwrap();
    binding["paths"] = json!([path]);
    db::upsert(
        &f.db,
        "bindings",
        &session,
        f.project["id"].as_str().unwrap(),
        &binding,
    )
    .unwrap();

    let prepared = prepare(&session, json!({}));
    assert_eq!(prepared.body["turns"][0]["text"], "Original fork text");
}

#[test]
fn codex_mirrored_tools_merge_failures_and_details_in_either_order() {
    let user_text = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Check the command"}]}});
    let call = json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{}","call_id":"call-1"}});
    let output = json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"call-1","output":"Process exited with code 1\nOutput: check failed"}});
    let mirror = json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"commandExecution","id":"call-1","command":["cargo","test","--locked"],"exitCode":1,"status":"failed","aggregatedOutput":"check failed"}}});
    let meta = json!({"type":"session_meta","payload":{"id":uuid::Uuid::new_v4()}});
    for (order, records) in [
        (
            "rollout first",
            vec![
                meta.clone(),
                user_text.clone(),
                call.clone(),
                output.clone(),
                mirror.clone(),
            ],
        ),
        (
            "app-server first",
            vec![
                meta.clone(),
                user_text.clone(),
                mirror.clone(),
                call.clone(),
                output.clone(),
            ],
        ),
    ] {
        let turns = handoffs::transcript(&records, true).unwrap();
        let tools: Vec<_> = turns.iter().flat_map(|turn| &turn.tools).collect();
        assert_eq!(tools.len(), 1, "{order}");
        assert!(tools[0].is_error, "{order}");
        assert_eq!(tools[0].input, "cargo test --locked", "{order}");
        assert_eq!(
            tools[0].output, "Process exited with code 1\nOutput: check failed",
            "{order}"
        );
    }
    // A later successful mirror never clears a failure.
    let mut ok = mirror.clone();
    ok["payload"]["item"]["exitCode"] = json!(0);
    ok["payload"]["item"]["status"] = json!("completed");
    let mut failed = output.clone();
    failed["payload"]["output"] = json!({"content":"boom","success":false});
    let turns = handoffs::transcript(&[meta, user_text, call, failed, ok], true).unwrap();
    assert!(turns
        .iter()
        .flat_map(|turn| &turn.tools)
        .all(|tool| tool.is_error));
}

#[test]
fn codex_legacy_user_events_after_their_response_are_not_repeated() {
    let records = [
        json!({"type":"session_meta","payload":{"id":uuid::Uuid::new_v4()}}),
        json!({"type":"event_msg","payload":{"type":"task_started"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Check the command"}]}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Check the command"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Checked"}]}}),
    ];
    for include_tools in [false, true] {
        let turns = handoffs::transcript(&records, include_tools).unwrap();
        let shape: Vec<_> = turns
            .iter()
            .map(|turn| (turn.role, turn.text.as_str()))
            .collect();
        assert_eq!(
            shape,
            vec![("user", "Check the command"), ("assistant", "Checked")],
            "tools={include_tools}"
        );
    }

    // Reasoning or tool records between the response and its legacy event do
    // not hide the mirror; a prompt repeated after a reply is a new turn.
    let prompt = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Check the command"}]}});
    let legacy =
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Check the command"}});
    let reply = json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Checked"}]}});
    let records = [
        json!({"type":"session_meta","payload":{"id":uuid::Uuid::new_v4()}}),
        json!({"type":"event_msg","payload":{"type":"task_started"}}),
        prompt.clone(),
        json!({"type":"response_item","payload":{"type":"reasoning","summary":[{"type":"summary_text","text":"Planning the check"}],"content":null,"encrypted_content":"opaque"}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{}","call_id":"call-1"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"call-1","output":"ok"}}),
        legacy.clone(),
        reply.clone(),
        json!({"type":"event_msg","payload":{"type":"task_started"}}),
        prompt,
        json!({"type":"response_item","payload":{"type":"reasoning","summary":[],"content":null,"encrypted_content":"opaque"}}),
        legacy,
        reply,
    ];
    for include_tools in [false, true] {
        let turns = handoffs::transcript(&records, include_tools).unwrap();
        let shape: Vec<_> = turns
            .iter()
            .filter(|turn| !turn.text.is_empty())
            .map(|turn| (turn.role, turn.text.as_str()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("user", "Check the command"),
                ("assistant", "Checked"),
                ("user", "Check the command"),
                ("assistant", "Checked"),
            ],
            "tools={include_tools}"
        );
    }
}

#[test]
fn long_titles_and_post_redaction_notes_stay_within_api_char_limits() {
    let f = Fixture::new();
    let (_, records) = claude_records(&[user(json!("Check title and note limits"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    let project = f.project["id"].as_str().unwrap();
    let mut resource = crate::local_resources::resource(&f.db, &session).unwrap();
    resource["title"] = json!("é".repeat(300));
    db::upsert(&f.db, "resources", &session, project, &resource).unwrap();

    let candidates = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
    let listed_title = candidates["session"]["title"].as_str().unwrap();
    assert_eq!(listed_title.chars().count(), handoffs::TITLE_LIMIT);

    // 500 chars with a line-start secret expands past 500 when replaced with [REDACTED].
    let note = format!("password=x\n{}", "a".repeat(handoffs::NOTE_LIMIT - 11));
    assert_eq!(note.chars().count(), handoffs::NOTE_LIMIT);
    let prepared = prepare(&session, json!({"handoffNote": note}));
    let sent_title = prepared.body["title"].as_str().unwrap();
    let sent_note = prepared.body["handoffNote"].as_str().unwrap();
    assert_eq!(sent_title.chars().count(), handoffs::TITLE_LIMIT);
    assert!(
        sent_note.chars().count() <= handoffs::NOTE_LIMIT,
        "len={}",
        sent_note.chars().count()
    );
    assert!(sent_note.contains("[REDACTED]"), "{sent_note}");
    assert!(!sent_note.contains("password=x"), "{sent_note}");
}

#[test]
fn oversized_memories_are_redacted_before_truncation() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let session = stored_session(&f, "claude", &records).0;
    let limit = handoffs::MEMORY_LIMIT;
    // A recognized secret that a cut at the limit would leave as a shorter,
    // unrecognized fragment.
    let straddling = |secret: &str| {
        let size = limit + 4096;
        let marker = format!("\n\n… [truncated; {size} bytes in the original memory]\n");
        let start = limit - marker.len() - 12;
        let mut content = format!("{} {secret} ", "a".repeat(start - 1));
        content.push_str(&"b".repeat(size - content.len()));
        assert_eq!(content.len(), size);
        content
    };
    let token = format!("sk-{}", "Q".repeat(64));
    let key = format!(
        "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----",
        "Kz".repeat(64)
    );
    let token_memory = shared_memory(&f, "token.md", &straddling(&token));
    let key_memory = shared_memory(&f, "key.md", &straddling(&key));
    let prepared = prepare(&session, json!({"memoryIds":[token_memory, key_memory]}));
    for memory in prepared.body["memories"].as_array().unwrap() {
        let content = memory["content"].as_str().unwrap();
        assert!(content.len() <= 524_288, "{}", content.len());
        assert!(content.contains("[REDACTED]"), "{}", memory["slug"]);
        assert!(content.contains("bytes in the original memory]"));
        for fragment in ["sk-", "QQQQ", "BEGIN", "PRIVATE KEY", "KzKz"] {
            assert!(
                !content.contains(fragment),
                "{}: {fragment}",
                memory["slug"]
            );
        }
    }
    let candidates = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
    for id in [&token_memory, &key_memory] {
        let listed = candidates["memories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == *id)
            .unwrap();
        assert_eq!(listed["redactionCount"], 1, "{id}");
    }
}

#[tokio::test]
async fn a_receipt_without_a_link_keeps_the_snapshot_for_the_retry() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4().to_string();
    let link = format!("{browser}/handoff/{}", "c".repeat(64));
    let service = Service::start(
        vec![
            instance(browser),
            ("POST /v2/handoffs".into(), 201, json!({"id":id})),
            (
                "POST /v2/handoffs".into(),
                200,
                json!({"id":id,"url":link,"expiresAt":"2026-12-05T00:00:00Z"}),
            ),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue the release")),
        assistant(json!([{"type":"text","text":"Release is ready"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    input["sessionId"] = json!(session);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut input);
    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert!(error.contains("unexpected handoff link"), "{error}");

    let mut newer = records.clone();
    let mut answer = assistant(json!([{"type":"text","text":"New turn since first try"}]));
    answer["sessionId"] = records[0]["sessionId"].clone();
    answer["cwd"] = records[0]["cwd"].clone();
    newer.push(answer);
    replace_snapshot(&f, &session, &newer);

    let result = handoffs::create(input).await.unwrap();
    assert_eq!(result["id"], id);
    assert_eq!(result["url"], link);
    let sent = service.raw_bodies("POST /v2/handoffs");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1], "bodies differ");
    assert!(!String::from_utf8_lossy(&sent[1]).contains("New turn since first try"));
}

#[tokio::test]
async fn an_unreachable_retry_after_an_unconfirmed_send_never_says_nothing_was_shared() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4().to_string();
    let link = format!("{browser}/handoff/{}", "d".repeat(64));
    let service = Service::start(
        vec![
            instance(browser),
            ("POST /v2/handoffs".into(), DROP, Value::Null),
            ("GET /v2/instance".into(), DROP, Value::Null),
            instance(browser),
            ("POST /v2/handoffs".into(), 201, json!({"id":id,"url":link})),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut input);

    assert_eq!(
        handoffs::create(input.clone()).await.unwrap_err(),
        handoffs::UNCONFIRMED
    );
    // The first send may have arrived, so an unreachable service stays unconfirmed.
    let error = handoffs::create(input.clone()).await.unwrap_err();
    assert_eq!(error, handoffs::UNCONFIRMED);
    assert!(!error.contains("Nothing was shared"), "{error}");
    let result = handoffs::create(input).await.unwrap();
    assert_eq!(result["id"], id);
    let sent = service.raw_bodies("POST /v2/handoffs");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1], "bodies differ");
    assert_eq!(
        service.routes(),
        vec![
            "GET /v2/instance",
            "POST /v2/handoffs",
            "GET /v2/instance",
            "GET /v2/instance",
            "POST /v2/handoffs",
        ]
    );
}

#[tokio::test]
async fn overlapping_creates_for_the_same_request_id_keep_the_unconfirmed_snapshot() {
    async fn read_request(
        stream: tokio::net::TcpStream,
    ) -> (BufReader<tokio::net::TcpStream>, String, Vec<u8>) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let route = line.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
        let mut length = 0;
        loop {
            line.clear();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap();
                }
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).await.unwrap();
        (reader, route, body)
    }

    async fn respond(reader: &mut BufReader<tokio::net::TcpStream>, status: u16, body: Value) {
        let payload = body.to_string();
        let response = format!(
            "HTTP/1.1 {status} Test\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
            payload.len()
        );
        reader
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
        let _ = reader.get_mut().shutdown().await;
    }

    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4().to_string();
    let link = format!("{browser}/handoff/{}", "e".repeat(64));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");

    let instance_started = Arc::new(tokio::sync::Notify::new());
    let release_first_instance = Arc::new(tokio::sync::Notify::new());
    let server_started = instance_started.clone();
    let server_release = release_first_instance.clone();
    let instance_body = json!({"version":1,"browserHandoffs":1,"auth":{"browserOrigin":browser}});
    let server = tokio::spawn(async move {
        // Call 1: hold GET /v2/instance before either call caches anything, so without
        // request_lock Call 2 would pass resend() concurrently with earlier=false.
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, route, _) = read_request(stream).await;
        assert_eq!(route, "GET /v2/instance");
        server_started.notify_one();
        server_release.notified().await;
        respond(&mut reader, 200, instance_body.clone()).await;

        let (stream, _) = listener.accept().await.unwrap();
        let (reader, route, first_body) = read_request(stream).await;
        assert_eq!(route, "POST /v2/handoffs");
        drop(reader);

        // Call 2 (serialized behind Call 1): GET /v2/instance (200), then close listener so POST is refused.
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, route, _) = read_request(stream).await;
        assert_eq!(route, "GET /v2/instance");
        respond(&mut reader, 200, instance_body).await;
        drop(reader);
        drop(listener);
        first_body
    });

    let mut input = signed_in(&mut f, &url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    input["sessionId"] = json!(session);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut input);

    let first = tokio::spawn(handoffs::create(input.clone()));
    instance_started.notified().await;
    // Start Call 2 while Call 1's GET /v2/instance is still pending; request_lock holds Call 2 until Call 1 settles.
    let second = tokio::spawn(handoffs::create(input.clone()));
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    release_first_instance.notify_one();

    let (first_result, second_result, first_body) = tokio::join!(first, second, server);
    assert_eq!(first_result.unwrap().unwrap_err(), handoffs::UNCONFIRMED);
    let second_error = second_result.unwrap().unwrap_err();
    assert_eq!(second_error, handoffs::UNCONFIRMED);
    assert!(
        !second_error.contains("Nothing was shared"),
        "{second_error}"
    );
    let first_body = first_body.unwrap();

    // Grow the session locally, rebind on the same origin, and verify retry repeats the cached bytes.
    let mut newer = records.clone();
    let mut answer = assistant(json!([{"type":"text","text":"New turn after overlap"}]));
    answer["sessionId"] = records[0]["sessionId"].clone();
    answer["cwd"] = records[0]["cwd"].clone();
    newer.push(answer);
    replace_snapshot(&f, &session, &newer);

    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_reuseaddr(true).unwrap();
    socket.bind(addr).unwrap();
    let listener = socket.listen(16).unwrap();
    let retry_instance = json!({"version":1,"browserHandoffs":1,"auth":{"browserOrigin":browser}});
    let retry_receipt = json!({"id":id,"url":link,"expiresAt":"2026-12-05T00:00:00Z"});
    let retry_server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, route, _) = read_request(stream).await;
        assert_eq!(route, "GET /v2/instance");
        respond(&mut reader, 200, retry_instance).await;

        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, route, retry_body) = read_request(stream).await;
        assert_eq!(route, "POST /v2/handoffs");
        respond(&mut reader, 200, retry_receipt).await;
        retry_body
    });

    let result = handoffs::create(input).await.unwrap();
    assert_eq!(result["id"], id);
    assert_eq!(result["url"], link);
    let retry_body = retry_server.await.unwrap();
    assert_eq!(first_body, retry_body);
    assert!(!String::from_utf8_lossy(&retry_body).contains("New turn after overlap"));
}

#[tokio::test]
async fn create_handoff_command_reports_explicit_retry_disposition() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";

    // Local secret failures fail terminally, strip SECRET_CODE, and classify kind="secret".
    assert_eq!(
        handoffs::CreateHandoffError::from_raw(
            format!(
                "{}: Thencee found a secret it couldn’t remove from this handoff, so nothing was sent.",
                handoffs::SECRET_CODE
            ),
            true
        ),
        handoffs::CreateHandoffError {
            message:
                "Thencee found a secret it couldn’t remove from this handoff, so nothing was sent."
                    .to_owned(),
            kind: "secret",
            preserve_request_id: false,
        }
    );

    // Terminal vs retryable/potentially-accepted HTTP & receipt outcomes.
    for (status, body, expected_kind, expected_preserve, expected_fragment) in [
        (
            422,
            json!({"error":"This handoff still contains a recognized secret. Nothing was shared.","code":"HANDOFF_SECRET"}),
            "secret",
            false,
            "recognized secret",
        ),
        (
            400,
            json!({"error":"Invalid request"}),
            "general",
            false,
            "Invalid request",
        ),
        (
            404,
            json!({"error":"Handoff unavailable"}),
            "general",
            false,
            "doesn’t support browser handoffs",
        ),
        (
            409,
            json!({"error":"This request ID was already used for a different handoff"}),
            "general",
            false,
            "already used for a different handoff",
        ),
        (
            409,
            json!({"error":"This handoff is no longer active. Use a new request ID."}),
            "general",
            false,
            "no longer active",
        ),
        (
            413,
            json!({"error":"Handoff exceeds payload size limit"}),
            "general",
            false,
            "too large for your Thencee service",
        ),
        (
            429,
            json!({"error":"You reached the hourly limit for new handoffs. Try again later."}),
            "general",
            true,
            "hourly limit",
        ),
        (
            429,
            json!({"error":"You have 100 active handoffs. Revoke one before sharing another."}),
            "general",
            true,
            "100 active handoffs",
        ),
        (
            500,
            json!({"error":"Service unavailable"}),
            "general",
            true,
            handoffs::UNCONFIRMED,
        ),
        (DROP, Value::Null, "general", true, handoffs::UNCONFIRMED),
        (201, Value::Null, "general", true, handoffs::UNCONFIRMED),
        (
            201,
            json!({"id":"not-a-uuid","url":format!("{browser}/handoff/{}", "a".repeat(64))}),
            "general",
            true,
            "unexpected handoff",
        ),
        (
            201,
            json!({"id":uuid::Uuid::new_v4().to_string(),"url":"https://evil.example/handoff/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}),
            "general",
            true,
            "unexpected handoff link",
        ),
    ] {
        let service = Service::start(
            vec![
                instance(browser),
                ("POST /v2/handoffs".into(), status, body),
            ],
            None,
        )
        .await;
        let mut input = signed_in(&mut f, &service.url);
        save_project(&mut f, false);
        let (_, records) = claude_records(&[
            user(json!("Continue")),
            assistant(json!([{"type":"text","text":"Ok"}])),
        ]);
        input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
        input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
        review(&f.db, &mut input);
        let error = handoffs::create_outcome(input).await.unwrap_err();
        assert_eq!(error.kind, expected_kind, "status={status}");
        assert_eq!(
            error.preserve_request_id, expected_preserve,
            "status={status}"
        );
        assert!(
            error.message.contains(expected_fragment),
            "status={status}: {}",
            error.message
        );
        assert!(
            !error.message.starts_with(handoffs::SECRET_CODE),
            "status={status}: {}",
            error.message
        );
    }

    // First-attempt unreachable before POST clears requestId; retry unreachable after earlier UNCONFIRMED preserves it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    drop(listener);
    let mut offline_input = signed_in(&mut f, &url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    offline_input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
    offline_input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut offline_input);
    assert_eq!(
        handoffs::create_outcome(offline_input).await.unwrap_err(),
        handoffs::CreateHandoffError {
            message: handoffs::NOT_SENT.to_owned(),
            kind: "general",
            preserve_request_id: false,
        }
    );

    let service = Service::start(
        vec![
            instance(browser),
            ("POST /v2/handoffs".into(), DROP, Value::Null),
            ("GET /v2/instance".into(), DROP, Value::Null),
        ],
        None,
    )
    .await;
    let mut retry_input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    retry_input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
    retry_input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut retry_input);
    let first = handoffs::create_outcome(retry_input.clone())
        .await
        .unwrap_err();
    assert!(first.preserve_request_id);
    assert_eq!(first.message, handoffs::UNCONFIRMED);
    let second = handoffs::create_outcome(retry_input).await.unwrap_err();
    assert_eq!(
        second,
        handoffs::CreateHandoffError {
            message: handoffs::UNCONFIRMED.to_owned(),
            kind: "general",
            preserve_request_id: true,
        }
    );
}

#[tokio::test]
async fn post_send_scope_read_failure_preserves_request_id_while_scope_change_clears_it() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let id = uuid::Uuid::new_v4().to_string();
    let link = format!("{browser}/handoff/{}", "f".repeat(64));

    // Case 1: temporary local config-read error after POST 201 preserves requestId & cached snapshot.
    let injected = Arc::new(AtomicBool::new(false));
    let injected_hook = injected.clone();
    let corrupt_config: Hook = Box::new(move |route| {
        if route == "POST /v2/handoffs" && !injected_hook.swap(true, Ordering::SeqCst) {
            std::fs::write(db::root().unwrap().join("config.json"), "{broken").unwrap();
        }
    });
    let service = Service::start(
        vec![
            instance(browser),
            ("POST /v2/handoffs".into(), 201, json!({"id":id,"url":link})),
        ],
        Some(corrupt_config),
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    input["sessionId"] = json!(session);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut input);

    let post_send_error = handoffs::create_outcome(input.clone()).await.unwrap_err();
    assert_ne!(post_send_error.message, handoffs::SCOPE_CHANGED);
    assert_eq!(post_send_error.kind, "general");
    assert!(post_send_error.preserve_request_id);

    // Restore config and append a local turn; retrying the same requestId replays identical bytes.
    std::fs::write(
        db::root().unwrap().join("config.json"),
        serde_json::to_vec(&json!({"apiUrl": service.url})).unwrap(),
    )
    .unwrap();
    let mut newer = records.clone();
    let mut answer = assistant(json!([{"type":"text","text":"New turn after config glitch"}]));
    answer["sessionId"] = records[0]["sessionId"].clone();
    answer["cwd"] = records[0]["cwd"].clone();
    newer.push(answer);
    replace_snapshot(&f, &session, &newer);

    let receipt = handoffs::create_outcome(input).await.unwrap();
    assert_eq!(receipt["id"], id);
    assert_eq!(receipt["url"], link);
    let bodies = service.raw_bodies("POST /v2/handoffs");
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
    assert!(!String::from_utf8_lossy(&bodies[1]).contains("New turn after config glitch"));
    drop(service);

    // Case 2: confirmed SCOPE_CHANGED after POST still clears snapshot and returns preserve_request_id=false.
    let switched: Hook = Box::new(|route| {
        if route == "POST /v2/handoffs" {
            let db = db::open().unwrap();
            db::set(&db, "user", &json!(uuid::Uuid::new_v4().to_string())).unwrap();
        }
    });
    let service = Service::start(
        vec![
            instance(browser),
            (
                "POST /v2/handoffs".into(),
                201,
                json!({"id":uuid::Uuid::new_v4().to_string(),"url":link}),
            ),
        ],
        Some(switched),
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    let (_, records) = claude_records(&[
        user(json!("Continue")),
        assistant(json!([{"type":"text","text":"Ok"}])),
    ]);
    input["sessionId"] = json!(stored_session(&f, "claude", &records).0);
    input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    review(&f.db, &mut input);
    let changed = handoffs::create_outcome(input).await.unwrap_err();
    assert_eq!(changed.message, handoffs::SCOPE_CHANGED);
    assert_eq!(changed.kind, "general");
    assert!(!changed.preserve_request_id);
}

#[test]
fn create_uses_the_reviewed_conflict_side_and_refuses_changed_snapshots() {
    let mut f = Fixture::new();
    save_project(&mut f, false);
    let (_, shared) = claude_records(&[user(json!("Shared version"))]);
    let (session, _) = stored_session(&f, "claude", &shared);
    let (_, incoming) = claude_records(&[user(json!("Incoming version"))]);
    let project = f.project["id"].as_str().unwrap();
    let mut candidate = governance::resource(&f.db, &session).unwrap();
    let bytes = native::encode(&incoming);
    candidate["files"][0] =
        json!({"path":"session.jsonl","hash":db::blob(&bytes).unwrap(),"size":bytes.len()});
    let conflict = uuid::Uuid::new_v4().to_string();
    db::upsert(
        &f.db,
        "conflicts",
        &conflict,
        project,
        &json!({"resourceId":session,"candidate":candidate}),
    )
    .unwrap();

    let shared_preview = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
    let selection =
        serde_json::from_value(json!({"conflictId":conflict, "reviewed":candidate})).unwrap();
    let incoming_preview =
        handoffs::candidates_with(&f.db, &session, Some(&selection), false).unwrap();
    for (conflict_id, preview) in [
        (None, &shared_preview),
        (Some(conflict.clone()), &incoming_preview),
    ] {
        let page = tauri::async_runtime::block_on(crate::commands::session_messages(
            session.clone(),
            conflict_id,
            None,
            Some(1),
        ))
        .unwrap();
        assert_eq!(
            page["sessionSnapshot"]["conflictId"],
            preview["sessionSnapshot"]["conflictId"]
        );
        assert_eq!(
            page["sessionSnapshot"]["snapshotHash"],
            preview["sessionSnapshot"]["snapshotHash"]
        );
    }
    let input_for = |preview: &Value| {
        let mut input = json!({"sessionId":session});
        select_preview(&mut input, preview);
        input
    };
    let shared_input = input_for(&shared_preview);
    let incoming_input = input_for(&incoming_preview);
    assert_eq!(
        handoffs::prepare_with(&f.db, &shared_input).unwrap().body["turns"][0]["text"],
        "Shared version"
    );
    assert_eq!(
        handoffs::prepare_with(&f.db, &incoming_input).unwrap().body["turns"][0]["text"],
        "Incoming version"
    );
    f.db.execute("DELETE FROM conflicts WHERE id=?", [&conflict])
        .unwrap();
    assert_eq!(
        handoffs::prepare_with(&f.db, &incoming_input)
            .err()
            .unwrap(),
        handoffs::REVIEW_CHANGED
    );
    let (_, later) = claude_records(&[user(json!("Changed after preview"))]);
    replace_snapshot(&f, &session, &later);
    assert_eq!(
        handoffs::prepare_with(&f.db, &shared_input).err().unwrap(),
        handoffs::REVIEW_CHANGED
    );
}

#[test]
fn create_requires_review_of_selected_memory_versions_and_public_title() {
    let mut f = Fixture::new();
    save_project(&mut f, false);
    let (_, records) = claude_records(&[user(json!("Continue the release"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    let first = shared_memory(&f, "first.md", "First version");
    let second = shared_memory(&f, "second.md", "Second version");
    let mut input = json!({"sessionId":session,"memoryIds":[first]});
    assert_eq!(
        handoffs::prepare_with(&f.db, &input).err().unwrap(),
        handoffs::REVIEW_CHANGED
    );
    review(&f.db, &mut input);
    // Distinct edits: identical contents are offered once.
    let update_memory = |id: &str| {
        let mut resource = governance::resource(&f.db, id).unwrap();
        let edit = format!("Edited memory {}", resource["title"]);
        resource["files"][0]["hash"] = json!(db::blob(edit.as_bytes()).unwrap());
        db::upsert(
            &f.db,
            "resources",
            id,
            f.project["id"].as_str().unwrap(),
            &resource,
        )
        .unwrap();
    };
    update_memory(&second);
    assert_eq!(
        handoffs::prepare_with(&f.db, &input).unwrap().body["memories"][0]["content"],
        "First version"
    );
    update_memory(&first);
    assert_eq!(
        handoffs::prepare_with(&f.db, &input).err().unwrap(),
        handoffs::REVIEW_CHANGED
    );
    review(&f.db, &mut input);
    assert_eq!(
        handoffs::prepare_with(&f.db, &input).unwrap().body["memories"][0]["content"],
        "Edited memory \"first.md\""
    );
    let mut renamed = governance::resource(&f.db, &session).unwrap();
    renamed["title"] = json!("A different public title");
    db::upsert(
        &f.db,
        "resources",
        &session,
        f.project["id"].as_str().unwrap(),
        &renamed,
    )
    .unwrap();
    assert_eq!(
        handoffs::prepare_with(&f.db, &input).err().unwrap(),
        handoffs::REVIEW_CHANGED
    );
}

#[test]
fn native_create_enforces_the_services_fifty_memory_limit() {
    let mut f = Fixture::new();
    save_project(&mut f, false);
    let (_, records) = claude_records(&[user(json!("Continue the release"))]);
    let (session, _) = stored_session(&f, "claude", &records);
    let memories = (0..51)
        .map(|i| shared_memory(&f, &format!("note-{i}.md"), &format!("Note {i}")))
        .collect::<Vec<_>>();
    let mut input = json!({"sessionId":session,"memoryIds":memories[..50]});
    review(&f.db, &mut input);
    assert_eq!(handoffs::prepare_with(&f.db, &input).unwrap().memories, 50);
    input["memoryIds"] = json!(memories);
    review(&f.db, &mut input);
    assert_eq!(
        handoffs::prepare_with(&f.db, &input).err().unwrap(),
        "Choose up to 50 memories per handoff."
    );
}

#[test]
fn handoff_links_are_redacted_from_the_outgoing_snapshot() {
    let mut f = Fixture::new();
    save_project(&mut f, false);
    let token = "abcdef01".repeat(8);
    let link = format!("https://old.dashboard.example/handoff/{token}");
    let nested = json!({"detail":format!("See {link}.")}).to_string();
    let (_, records) = claude_records(&[
        user(json!(nested)),
        assistant(json!([{"type":"tool_use","id":"call","name":"notes","input":{"detail":link}}])),
    ]);
    let (session, _) = stored_session(&f, "claude", &records);
    let memory = shared_memory(&f, "notes.md", &link);
    let prepared = prepare(
        &session,
        json!({"memoryIds":[memory],"handoffNote":link,"includeToolCalls":true}),
    );
    assert!(!prepared.body.to_string().contains(&token));
    assert!(prepared.redactions >= 4);
    assert!(prepared.body["turns"][0]["text"]
        .as_str()
        .unwrap()
        .ends_with(r#"/handoff/[REDACTED]."}"#));
    let unrelated = format!("{link}0");
    assert_eq!(
        crate::session_redaction::SessionRedactor::text(&unrelated),
        unrelated
    );
}

/// A short readable session from each source. The OpenCode and Antigravity
/// sessions also hold every kind of record their reader leaves out, each
/// marked "hidden".
fn source_records(source: &str) -> Vec<Value> {
    let cwd = "/tmp/handoff-project";
    let id = uuid::Uuid::new_v4().to_string();
    match source {
        "claude" => {
            claude_records(&[
                user(json!("Continue")),
                assistant(json!([{"type":"text","text":"Ok"}])),
            ])
            .1
        }
        "codex" => vec![
            json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Continue"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Ok"}]}}),
        ],
        "pi" => vec![
            json!({"type":"session","version":3,"id":id,"cwd":cwd}),
            json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Tune the parser"}}),
            json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant","content":[{"type":"text","text":"Reading it"},{"type":"toolCall","id":"p1","name":"read","arguments":{"path":"parser.rs"}}]}}),
            json!({"type":"message","id":"c","parentId":"b","message":{"role":"toolResult","toolCallId":"p1","toolName":"read","content":[{"type":"text","text":"parser source"}],"isError":false}}),
            json!({"type":"message","id":"d","parentId":"c","message":{"role":"assistant","content":[{"type":"text","text":"Parser tuned"}]}}),
        ],
        "opencode" => {
            let id = format!("ses_{}", id.replace('-', ""));
            vec![
                json!({"type":"opencode.session","version":1,"id":id,"cwd":cwd,"info":{"id":id,"title":"Fix login","location":{"directory":cwd}}}),
                json!({"type":"opencode.message","message":{"id":"msg_1","type":"system","text":"Hidden system prompt"}}),
                json!({"type":"opencode.message","message":{"id":"msg_2","type":"synthetic","text":"Hidden goal prompt"}}),
                json!({"type":"opencode.message","message":{"id":"msg_3","type":"user","text":"Fix the login form"}}),
                json!({"type":"opencode.message","message":{"id":"msg_4","type":"assistant","content":[
                    {"type":"reasoning","text":"Hidden reasoning"},
                    {"type":"tool","tool":"read","input":{"filePath":"hidden-argument.ts"},"output":"Hidden output"},
                    {"type":"text","text":"Fixed the form"},
                ]}}),
                json!({"type":"opencode.message","message":{"id":"msg_5","type":"idle","outcome":"succeeded"}}),
            ]
        }
        "antigravity" => vec![
            json!({"type":"antigravity.conversation","version":1,"id":id,"cwd":cwd,"surface":"cli","title":"Build the parser"}),
            json!({"type":"antigravity.step","index":0,"stepType":14,"role":"user","text":"Build the parser"}),
            json!({"type":"antigravity.step","index":1,"stepType":15,"role":"assistant","thinking":"Hidden reasoning"}),
            json!({"type":"antigravity.step","index":2,"stepType":8,"role":"tool","tool":{"name":"hidden_view_file","arguments":"{\"path\":\"hidden-argument.rs\"}"}}),
            json!({"type":"antigravity.step","index":3,"stepType":15,"role":"assistant","text":"Parser built","thinking":"Hidden thinking"}),
        ],
        _ => unreachable!("{source}"),
    }
}

fn readable_turns(turns: &[Value]) -> Vec<(&str, &str)> {
    turns
        .iter()
        .filter(|turn| turn["text"] != "")
        .map(|turn| {
            (
                turn["role"].as_str().unwrap(),
                turn["text"].as_str().unwrap(),
            )
        })
        .collect()
}

fn tool_calls(turns: &[Value]) -> usize {
    turns
        .iter()
        .map(|turn| turn["tools"].as_array().map_or(0, Vec::len))
        .sum()
}

const ASSISTANT_TURNS: [(&str, [(&str, &str); 2]); 2] = [
    (
        "opencode",
        [
            ("user", "Fix the login form"),
            ("assistant", "Fixed the form"),
        ],
    ),
    (
        "antigravity",
        [("user", "Build the parser"), ("assistant", "Parser built")],
    ),
];

#[test]
fn opencode_and_antigravity_handoffs_send_only_the_readable_conversation() {
    let mut f = Fixture::new();
    signed_in(&mut f, "https://handoffs.example");
    save_project(&mut f, false);
    for (source, expected) in ASSISTANT_TURNS {
        let (session, _) = stored_session(&f, source, &source_records(source));
        let candidates = handoffs::candidates_with(&f.db, &session, None, false).unwrap();
        assert_eq!(candidates["session"]["source"], source);
        assert_eq!(candidates["session"]["messageCount"], 2, "{source}");
        // Orka reads no tool calls from these sources.
        assert_eq!(candidates["session"]["toolCallCount"], 0, "{source}");
        for include_tools in [false, true] {
            let prepared = prepare(&session, json!({"includeToolCalls":include_tools}));
            assert_eq!(prepared.body["source"], source);
            // The service would label the link as including tool calls.
            assert_eq!(prepared.body["includeToolCalls"], false, "{source}");
            let turns = turns_of(&prepared);
            assert_eq!(readable_turns(&turns), expected, "{source}");
            assert_eq!(turns.len(), 2, "{source}");
            assert_eq!(tool_calls(&turns), 0, "{source}");
            assert_eq!((prepared.messages, prepared.tools), (2, 0), "{source}");
            let text = prepared.body.to_string().to_lowercase();
            assert!(!text.contains("hidden"), "{source}: {text}");
        }
    }
}

fn capabilities(assistant_sources: bool) -> (String, u16, Value) {
    let mut capabilities = json!({"piSessions":1,"openCodeSessions":1,"antigravitySessions":1});
    if assistant_sources {
        capabilities["assistantSources"] = json!(1);
    }
    ("GET /v2/projects/capabilities".into(), 200, capabilities)
}

fn handoff_receipt(browser: &str) -> (String, u16, Value) {
    (
        "POST /v2/handoffs".into(),
        201,
        json!({"id":uuid::Uuid::new_v4().to_string(),"url":format!("{browser}/handoff/{}", "c".repeat(64)),"createdAt":"2026-12-09T00:00:00Z","expiresAt":"2026-12-16T00:00:00Z"}),
    )
}

#[tokio::test]
async fn opencode_and_antigravity_handoffs_are_sent_only_to_a_service_that_stores_them() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    for (source, expected) in ASSISTANT_TURNS {
        // Without browser handoffs, nothing else is asked.
        let service = Service::start(
            vec![
                (
                    "GET /v2/instance".into(),
                    200,
                    json!({"version":1,"auth":{"browserOrigin":browser}}),
                ),
                capabilities(true),
            ],
            None,
        )
        .await;
        let mut input = signed_in(&mut f, &service.url);
        save_project(&mut f, false);
        input["sessionId"] = json!(stored_session(&f, source, &source_records(source)).0);
        review(&f.db, &mut input);
        assert_eq!(
            handoffs::create(input).await.unwrap_err(),
            handoffs::UNSUPPORTED
        );
        assert_eq!(service.routes(), vec!["GET /v2/instance"]);

        // A service that predates `assistantSources` would fail this insert
        // with a server error, so the handoff is not sent. Once the service
        // is updated, the same request goes through.
        let service = Service::start(
            vec![
                instance(browser),
                capabilities(false),
                capabilities(true),
                handoff_receipt(browser),
            ],
            None,
        )
        .await;
        let mut input = signed_in(&mut f, &service.url);
        input["sessionId"] = json!(stored_session(&f, source, &source_records(source)).0);
        input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
        review(&f.db, &mut input);
        let error = handoffs::create_outcome(input.clone()).await.unwrap_err();
        assert_eq!(
            error.message,
            format!(
                "This Thencee service doesn’t support browser handoffs from {} sessions yet. Update the service and try again.",
                crate::agent_sessions::name(source)
            )
        );
        assert_eq!(error.kind, "general");
        assert!(!error.preserve_request_id);
        assert_eq!(
            service.routes(),
            vec!["GET /v2/instance", "GET /v2/projects/capabilities"]
        );
        assert!(service.raw_bodies("POST /v2/handoffs").is_empty());
        assert!(f.outbox().is_empty());

        let created = handoffs::create(input).await.unwrap();
        assert_eq!(created["messageCount"], 2);
        assert_eq!(created["toolCallCount"], 0);
        assert_eq!(
            service.routes()[2..],
            [
                "GET /v2/instance",
                "GET /v2/projects/capabilities",
                "POST /v2/handoffs"
            ]
        );
        let body = service.body("POST /v2/handoffs").unwrap();
        assert_eq!(body["source"], source);
        assert_eq!(readable_turns(body["turns"].as_array().unwrap()), expected);
        assert!(f.outbox().is_empty());

        // A service without the capabilities endpoint needs the same update.
        // Any other failure reads as it does for the instance request.
        let boom = || json!({"error":"boom"});
        for (routes, message) in [
            (
                vec![instance(browser)],
                format!(
                    "This Thencee service doesn’t support browser handoffs from {} sessions yet. Update the service and try again.",
                    crate::agent_sessions::name(source)
                ),
            ),
            (
                vec![
                    instance(browser),
                    ("GET /v2/projects/capabilities".into(), 500, boom()),
                ],
                "500: boom".to_owned(),
            ),
            (
                vec![("GET /v2/instance".into(), 500, boom())],
                "500: boom".to_owned(),
            ),
        ] {
            let service = Service::start(routes, None).await;
            let mut input = signed_in(&mut f, &service.url);
            input["sessionId"] = json!(stored_session(&f, source, &source_records(source)).0);
            review(&f.db, &mut input);
            let error = handoffs::create_outcome(input).await.unwrap_err();
            assert_eq!(error.message, message, "{source}");
            assert!(!error.preserve_request_id, "{source}");
            assert!(service.raw_bodies("POST /v2/handoffs").is_empty());
            assert!(f.outbox().is_empty());
        }
    }

    // Claude, Codex and Pi handoffs never ask for the capability.
    for source in ["claude", "codex", "pi"] {
        let service = Service::start(
            vec![
                instance(browser),
                capabilities(false),
                handoff_receipt(browser),
            ],
            None,
        )
        .await;
        let mut input = signed_in(&mut f, &service.url);
        input["sessionId"] = json!(stored_session(&f, source, &source_records(source)).0);
        review(&f.db, &mut input);
        handoffs::create(input).await.unwrap();
        assert_eq!(
            service.routes(),
            vec!["GET /v2/instance", "POST /v2/handoffs"],
            "{source}"
        );
        assert_eq!(service.body("POST /v2/handoffs").unwrap()["source"], source);
    }
}

#[tokio::test]
async fn only_me_copies_keep_the_readable_pi_opencode_and_antigravity_conversation() {
    const SAVE: &str = "POST /v2/cloud/private-items?metadata=1";
    let mut f = Fixture::new();
    let service = Service::start(
        vec![
            (SAVE.into(), 200, json!({"revision":1})),
            capabilities(false),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    input["projectId"] = f.project["id"].clone();
    for (source, expected) in [
        (
            "pi",
            vec![
                ("user", "Tune the parser"),
                ("assistant", "Reading it"),
                ("assistant", "Parser tuned"),
            ],
        ),
        ("opencode", ASSISTANT_TURNS[0].1.to_vec()),
        ("antigravity", ASSISTANT_TURNS[1].1.to_vec()),
    ] {
        let (session, _) = stored_session(&f, source, &source_records(source));
        input["resourceId"] = json!(session);
        for include_tools in [false, true] {
            input["includeToolCalls"] = json!(include_tools);
            // The service has no copy yet.
            let preview = crate::private_cloud::run("preview-private-cloud", &input)
                .await
                .unwrap();
            assert_eq!(preview["saved"], false, "{source}");
            input["snapshotHash"] = preview["snapshotHash"].clone();
            input["expectedRevision"] = preview["expectedRevision"].clone();
            let saved = crate::private_cloud::run("save-private-cloud", &input)
                .await
                .unwrap();
            assert_eq!(saved["revision"], 1);
            let body: Value =
                serde_json::from_slice(service.raw_bodies(SAVE).last().unwrap()).unwrap();
            assert_eq!(body["id"], session);
            assert_eq!(body["kind"], "session");
            assert_eq!(body["expectedRevision"], 0);
            // Only a source whose tool calls Orka reads can record consent for them.
            let with_tools = include_tools && source == "pi";
            assert_eq!(
                body["toolDetailsConsent"] == "selected",
                with_tools,
                "{source}"
            );
            // What the service validates, stores and serves back to the person.
            let content = &body["content"];
            assert_eq!(content["format"], "orka-transcript-v1");
            assert_eq!(content["provider"], source);
            assert_eq!(content["includeToolCalls"], with_tools, "{source}");
            let turns = content["turns"].as_array().unwrap();
            assert_eq!(readable_turns(turns), expected, "{source}");
            assert_eq!(tool_calls(turns), usize::from(with_tools), "{source}");
            assert!(
                !content.to_string().to_lowercase().contains("hidden"),
                "{source}: {content}"
            );
        }
    }
    let count = |wanted: &str| {
        service
            .routes()
            .iter()
            .filter(|route| route.as_str() == wanted)
            .count()
    };
    assert_eq!(count(SAVE), 6);
    // Every save asks, as do previews of the copies that need a newer service.
    assert_eq!(count("GET /v2/projects/capabilities"), 10);
}

/// A service from before `openCodeSessions` and `antigravitySessions` answers
/// these copies with a raw 400, so nothing is sent to it.
#[tokio::test]
async fn only_me_copies_of_opencode_and_antigravity_need_a_service_that_accepts_them() {
    const SAVE: &str = "POST /v2/cloud/private-items?metadata=1";
    let older = (
        "GET /v2/projects/capabilities".to_owned(),
        200,
        json!({"piSessions":1,"selectedSharing":1}),
    );
    let mut f = Fixture::new();
    for routes in [vec![older.clone()], Vec::new()] {
        let service = Service::start(routes, None).await;
        let mut input = signed_in(&mut f, &service.url);
        save_project(&mut f, false);
        input["projectId"] = f.project["id"].clone();
        for source in ["opencode", "antigravity"] {
            input["resourceId"] = json!(stored_session(&f, source, &source_records(source)).0);
            let message = format!(
                "This Thencee service doesn’t support Only me copies of {} sessions yet. Update the service and try again.",
                crate::agent_sessions::name(source)
            );
            for action in ["preview-private-cloud", "save-private-cloud"] {
                let error = crate::private_cloud::run(action, &input).await.unwrap_err();
                assert_eq!(error, message, "{source} {action}");
            }
        }
        assert!(service.raw_bodies(SAVE).is_empty());
        assert!(service
            .routes()
            .iter()
            .all(|route| route == "GET /v2/projects/capabilities"));
    }
}

/// Only OpenCode and Antigravity copies read a missing capabilities endpoint
/// as an older service. Any other save, and Save all, stop as for any failed
/// read, so nothing goes out without its project.
#[tokio::test]
async fn a_missing_capabilities_endpoint_stops_other_only_me_saves() {
    const SAVE: &str = "POST /v2/cloud/private-items?metadata=1";
    let mut f = Fixture::new();
    let service = Service::start(
        vec![
            (
                "GET /v2/cloud/private-items?limit=100&cursor=".into(),
                200,
                json!({"items":[]}),
            ),
            (SAVE.into(), 200, json!({"revision":1})),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    input["projectId"] = f.project["id"].clone();
    for source in ["claude", "codex", "opencode"] {
        input["resourceId"] = json!(stored_session(&f, source, &source_records(source)).0);
        let saved = if source == "opencode" {
            crate::private_cloud::run("preview-private-cloud", &input).await
        } else {
            let preview = crate::private_cloud::run("preview-private-cloud", &input)
                .await
                .unwrap();
            input["snapshotHash"] = preview["snapshotHash"].clone();
            input["expectedRevision"] = preview["expectedRevision"].clone();
            crate::private_cloud::run("save-private-cloud", &input).await
        };
        let expected = if source == "opencode" {
            "This Thencee service doesn’t support Only me copies of OpenCode sessions yet. Update the service and try again."
        } else {
            "404: Not found"
        };
        assert_eq!(saved.unwrap_err(), expected, "{source}");
    }
    let owner = input["accountId"].as_str().unwrap();
    let error =
        crate::private_cloud::bulk_command("save-all-private-cloud", owner, &service.url, None)
            .await
            .unwrap_err();
    assert_eq!(error, "404: Not found");
    assert!(service.raw_bodies(SAVE).is_empty());
}

/// Unshared Pi, OpenCode and Antigravity sessions of the project folder, as
/// this Mac finds them. Returns their IDs in the order Save all visits them.
fn local_sessions(f: &Fixture) -> Vec<String> {
    use crate::antigravity_sessions::tests::{
        antigravity_index, antigravity_steps, reply, tool, user,
    };
    let root = &f.root;
    for (source, directory) in [
        ("pi", crate::pi_sessions::directory().unwrap()),
        ("opencode", crate::opencode_sessions::directory().unwrap()),
    ] {
        let mut records = source_records(source);
        records[0]["cwd"] = json!(root);
        records[0]["info"]["location"]["directory"] = json!(root);
        let id = records[0]["id"].as_str().unwrap();
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(format!("{id}.jsonl")),
            native::encode(&records),
        )
        .unwrap();
    }
    let home = f._home.path();
    let id = uuid::Uuid::new_v4().to_string();
    antigravity_index(
        home,
        "antigravity",
        &[(&id, "Build the parser", root, "antigravity")],
    );
    antigravity_steps(
        home,
        "antigravity",
        &id,
        &[
            (14, user("Build the parser")),
            (15, reply("Parser built", "Hidden thinking")),
            (
                8,
                tool("hidden_view_file", r#"{"path":"hidden-argument.rs"}"#),
            ),
        ],
    );
    let mut ids: Vec<_> = crate::indexer::discover(&f.db, &f.project, "session")
        .unwrap()
        .iter()
        .map(|entry| entry["resource"]["resourceId"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    assert_eq!(ids.len(), 3);
    ids
}

/// Save all skips them with the same reason and still saves the rest. The
/// account default includes tool calls, which only the Pi copy can use.
#[tokio::test]
async fn save_all_skips_opencode_and_antigravity_copies_on_an_older_service() {
    const SAVE: &str = "POST /v2/cloud/private-items?metadata=1";
    let mut f = Fixture::new();
    signed_in(&mut f, "http://127.0.0.1:9");
    // The project shares sessions automatically, but sync shares none of these.
    save_project(&mut f, false);
    let ids = local_sessions(&f);
    crate::indexer::scan(&f.db, &f.project).unwrap();
    assert!(f.outbox().is_empty());
    let provider = |id: &String| {
        let resource = crate::local_resources::resource(&f.db, id).unwrap();
        resource["source"].as_str().unwrap().to_owned()
    };
    let providers: Vec<_> = ids.iter().map(provider).collect();
    for (capabilities, saved) in [
        (json!({"piSessions":1,"selectedSharing":1}), vec!["pi"]),
        (
            json!({"piSessions":1,"openCodeSessions":1,"antigravitySessions":1}),
            vec!["pi", "opencode", "antigravity"],
        ),
    ] {
        let mut routes = vec![
            (
                "GET /v2/cloud/private-items?limit=100&cursor=".to_owned(),
                200,
                json!({"items":[]}),
            ),
            (
                "GET /v2/cloud/session-preferences".to_owned(),
                200,
                json!({"includeToolCalls":true}),
            ),
            (
                "GET /v2/projects/capabilities".to_owned(),
                200,
                capabilities,
            ),
        ];
        routes.extend(
            ids.iter()
                .zip(&providers)
                .filter(|(_, provider)| saved.contains(&provider.as_str()))
                .map(|(id, _)| (SAVE.to_owned(), 200, json!({"id":id,"revision":1}))),
        );
        let service = Service::start(routes, None).await;
        let input = signed_in(&mut f, &service.url);
        let owner = input["accountId"].as_str().unwrap();
        let result =
            crate::private_cloud::bulk_command("save-all-private-cloud", owner, &service.url, None)
                .await
                .unwrap();
        let skipped = ids.len() - saved.len();
        assert_eq!(result["saved"], saved.len(), "{result}");
        assert_eq!(result["skipped"], skipped, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        if skipped == 0 {
            assert!(result.get("serviceUpdate").is_none(), "{result}");
        } else {
            assert_eq!(
                result["serviceUpdate"],
                "This Thencee service doesn’t support Only me copies of Antigravity or OpenCode sessions yet. Update the service and try again."
            );
        }
        let bodies: Vec<Value> = service
            .raw_bodies(SAVE)
            .iter()
            .map(|body| serde_json::from_slice(body).unwrap())
            .collect();
        assert_eq!(bodies.len(), saved.len());
        for body in &bodies {
            let pi = body["content"]["provider"] == "pi";
            assert_eq!(body["content"]["includeToolCalls"], pi, "{body}");
            assert!(body["toolDetailsConsent"].is_null(), "{body}");
            let text = body["content"].to_string().to_lowercase();
            assert!(!text.contains("hidden"), "{text}");
        }
        // Save all asks once, however many items need it.
        assert_eq!(
            service
                .routes()
                .iter()
                .filter(|route| route.as_str() == "GET /v2/projects/capabilities")
                .count(),
            1
        );
    }
}

/// Turning off tool calls can't shrink a session whose tool calls Orka doesn't
/// read, so its errors don't suggest it.
#[tokio::test]
async fn handoffs_without_tool_calls_never_suggest_turning_them_off() {
    let mut f = Fixture::new();
    let browser = "http://localhost:3000";
    let service = Service::start(
        vec![
            instance(browser),
            capabilities(true),
            (
                "POST /v2/handoffs".into(),
                413,
                json!({"error":"Handoff exceeds payload size limit"}),
            ),
        ],
        None,
    )
    .await;
    let mut input = signed_in(&mut f, &service.url);
    save_project(&mut f, false);
    for (source, advice) in [
        (
            "claude",
            "Turn off tool calls or attach fewer memories or skills.",
        ),
        ("opencode", "Attach fewer memories or skills."),
        ("antigravity", "Attach fewer memories or skills."),
    ] {
        let mut records = source_records(source);
        let huge = "x".repeat(PAYLOAD_LIMIT);
        match source {
            "claude" => records[0]["message"]["content"] = json!(huge),
            "opencode" => records[3]["message"]["text"] = json!(huge),
            _ => records[1]["text"] = json!(huge),
        }
        let (huge, _) = stored_session(&f, source, &records);
        let mut huge_input = json!({"sessionId":huge});
        review(&f.db, &mut huge_input);
        let error = handoffs::prepare_with(&f.db, &huge_input).err().unwrap();
        assert!(
            error.starts_with("This handoff is too large to send"),
            "{error}"
        );
        assert!(error.ends_with(&format!(" {advice}")), "{source}: {error}");

        if source != "claude" {
            input["sessionId"] = json!(stored_session(&f, source, &source_records(source)).0);
            input["requestId"] = json!(uuid::Uuid::new_v4().to_string());
            review(&f.db, &mut input);
            let error = handoffs::create_outcome(input.clone()).await.unwrap_err();
            assert_eq!(error.message, handoffs::TOO_LARGE_WITHOUT_TOOLS, "{source}");
        }
    }
}
