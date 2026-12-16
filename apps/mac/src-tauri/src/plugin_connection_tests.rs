use super::*;
use crate::{
    plugin_connection::{self, Binding},
    plugin_process::{AssistantApp, Peer, ProcessIdentity},
};
use uuid::Uuid;

#[test]
fn plugin_generation_survives_restarts_and_invalidates_account_and_service_roundtrips() {
    let f = Fixture::new();
    let first = plugin_connection::generation().unwrap();
    assert_eq!(first, plugin_connection::generation().unwrap());
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":"https://first.example","syncMinutes":15}),
    )
    .unwrap();
    let initial = plugin_connection::generation().unwrap();
    assert_ne!(first, initial);
    db::set(
        &f.db,
        "config",
        &json!({"apiUrl":"https://first.example","syncMinutes":30}),
    )
    .unwrap();
    assert_eq!(initial, plugin_connection::generation().unwrap());
    db::set(&f.db, "config", &json!({"apiUrl":"https://second.example"})).unwrap();
    db::set(&f.db, "config", &json!({"apiUrl":"https://first.example"})).unwrap();
    assert_ne!(initial, plugin_connection::generation().unwrap());
    let a = Uuid::new_v4().to_string();
    let b = Uuid::new_v4().to_string();
    db::profile(&a).unwrap();
    let selected = plugin_connection::generation().unwrap();
    db::profile(&a).unwrap();
    assert_eq!(selected, plugin_connection::generation().unwrap());
    db::profile(&b).unwrap();
    db::profile(&a).unwrap();
    assert_ne!(selected, plugin_connection::generation().unwrap());
    let current = plugin_connection::generation().unwrap();
    db::guest().unwrap();
    db::profile(&a).unwrap();
    assert_ne!(current, plugin_connection::generation().unwrap());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(db::root().unwrap().join("plugin-connection.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn browser_plugin_handoffs_cannot_grant_desktop_access() {
    let _f = Fixture::new();
    let callback="orka://mcp/authorize?handoff=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa&service=https://api.example";
    assert!(plugin_connection::callback(callback)
        .unwrap_err()
        .contains("no longer supported"));
    assert!(crate::profiles::route_plugin_callback(callback.into()).is_err());
}

#[test]
fn connector_transport_rejects_unregistered_secrets_and_unsafe_directories() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let _f = Fixture::new();
    let broker = crate::plugin_broker::start().unwrap();
    let directory = crate::plugin_broker::directory().unwrap();
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(directory.join("broker.sock"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let request = json!({"version":1,"sessionId":Uuid::new_v4().to_string(),"secret":"a".repeat(64),"operation":"call","name":"get_connection_status","arguments":{}});
    assert!(crate::plugin_broker::exchange(&request)
        .unwrap_err()
        .contains("Reconnect"));
    let mut invalid = request.clone();
    invalid["operation"] = json!("approve");
    assert!(crate::plugin_broker::exchange(&invalid)
        .unwrap_err()
        .contains("Unknown"));
    drop(broker);
    fs::remove_dir_all(&directory).unwrap();
    let other = _f._home.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&other, &directory).unwrap();
    assert!(crate::plugin_broker::start().is_err());
    assert_eq!(
        fs::metadata(&other).unwrap().permissions().mode() & 0o777,
        0o755
    );
    fs::remove_file(&directory).unwrap();
}

#[test]
fn plugin_operations_recheck_generation_inside_their_own_workspace_locks() {
    let f = Fixture::new();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    let binding = Binding::current().unwrap();
    let request = json!({"accountId":binding.account_id,"serviceOrigin":binding.service_origin,"projectId":f.project["id"]});
    plugin_connection::invalidate("Test account changed after proof verification").unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for action in [
        "list_skills",
        "install_skill",
        "get_sync_status",
        "retry_sync",
        "repair_sync",
    ] {
        assert_eq!(
            runtime
                .block_on(crate::plugin_operations::command(
                    action,
                    &request,
                    Some(&binding)
                ))
                .unwrap_err(),
            plugin_connection::RECONNECT
        );
    }
    for action in ["list_local_resources", "preview_share", "share_selected"] {
        assert_eq!(
            runtime
                .block_on(crate::selective_sharing::plugin_command(
                    action, &request, &binding
                ))
                .unwrap_err(),
            plugin_connection::RECONNECT
        );
    }
    assert_eq!(
        runtime
            .block_on(sync::plugin_once_bound(
                &binding.account_id,
                &binding.service_origin,
                f.project["id"].as_str().unwrap(),
                Some(&binding)
            ))
            .unwrap_err(),
        plugin_connection::RECONNECT
    );
    assert!(f.outbox().is_empty());
    assert!(db::rows(&f.db, "SELECT value FROM local_resources", &[])
        .unwrap()
        .is_empty());
}

#[test]
fn connector_binding_rechecks_individual_revocation_inside_operation_locks() {
    let f = Fixture::new();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    let mut binding = Binding::current().unwrap();
    let id = Uuid::new_v4().to_string();
    let path = db::root().unwrap().join("plugin-connection.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["sessions"][&id] =
        json!({"state":"approved","binding":{"generation":binding.generation}});
    db::atomic(&path, state.to_string().as_bytes()).unwrap();
    binding.session_id = Some(id.clone());
    binding.check_current().unwrap();
    state["sessions"][&id]["state"] = json!("reconnect_required");
    db::atomic(&path, state.to_string().as_bytes()).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let input = json!({"accountId":binding.account_id,"serviceOrigin":binding.service_origin,"projectId":f.project["id"]});
    assert_eq!(
        runtime
            .block_on(crate::plugin_operations::command(
                "get_sync_status",
                &input,
                Some(&binding)
            ))
            .unwrap_err(),
        plugin_connection::RECONNECT
    );
    assert_eq!(
        runtime
            .block_on(crate::selective_sharing::plugin_command(
                "preview_share",
                &input,
                &binding
            ))
            .unwrap_err(),
        plugin_connection::RECONNECT
    );
    assert!(f.outbox().is_empty());
}

#[test]
fn connector_history_is_bounded_and_expired_pending_requests_require_reconnect() {
    let f = Fixture::new();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    let generation = plugin_connection::generation().unwrap();
    let path = db::root().unwrap().join("plugin-connection.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let first = Uuid::new_v4().to_string();
    for i in 0..512 {
        let id = if i == 0 {
            first.clone()
        } else {
            Uuid::new_v4().to_string()
        };
        state["sessions"][&id] = json!({"id":id,"state":"pending","createdAt":i,"expiresAt":"2000-01-01T00:00:00Z","binding":{"generation":generation}});
    }
    db::atomic(&path, state.to_string().as_bytes()).unwrap();
    let status = plugin_connection::plugin_connection_status().unwrap();
    assert_eq!(status["pendingCount"], 0);
    assert!(status["connections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["state"] == "reconnect_required"));
    assert_eq!(
        plugin_connection::plugin_connection_requests().unwrap(),
        json!([])
    );
    plugin_connection::initialize_session(
        &Uuid::new_v4().to_string(),
        &"a".repeat(64),
        "A fresh connector",
        &crate::plugin_process::Peer {
            helper: crate::plugin_process::ProcessIdentity::read(std::process::id())
                .unwrap()
                .0,
            assistant: crate::plugin_process::ProcessIdentity::read(std::process::id())
                .unwrap()
                .0,
        },
        None,
    )
    .unwrap();
    let bounded: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(bounded["sessions"].as_object().unwrap().len(), 512);
    assert!(bounded["sessions"][first].is_null());
}

#[test]
fn legacy_approvals_are_not_reported_live_until_their_secret_identifies_a_real_helper() {
    let f = Fixture::new();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    let binding = Binding::current().unwrap();
    let id = Uuid::new_v4().to_string();
    let secret = "b".repeat(64);
    let path = db::root().unwrap().join("plugin-connection.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["sessions"][&id] = json!({"id":id,"client":{"id":id,"name":"Legacy assistant"},"state":"approved","secretHash":db::digest(secret.as_bytes()),"binding":binding,"scopes":["orka.read"]});
    db::atomic(&path, state.to_string().as_bytes()).unwrap();
    assert_eq!(
        plugin_connection::plugin_connection_status().unwrap()["connections"],
        json!([])
    );
    let identity = crate::plugin_process::ProcessIdentity::read(std::process::id())
        .unwrap()
        .0;
    let peer = crate::plugin_process::Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    assert!(plugin_connection::identify_session(&id, &"c".repeat(64), &peer).is_err());
    plugin_connection::identify_session(&id, &secret, &peer).unwrap();
    let live = plugin_connection::plugin_connection_status().unwrap();
    assert_eq!(live["connections"][0]["sessionCount"], 1);
    crate::plugin_mcp::check_output("get_connection_status", &live).unwrap();
    assert_eq!(live["connections"][0]["scopes"], json!(["orka.read"]));
    assert_eq!(plugin_connection::generation().unwrap(), binding.generation);
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["sessions"][&id]["members"][&id]["process"]["started"] = json!(0);
    db::atomic(&path, state.to_string().as_bytes()).unwrap();
    let inactive = plugin_connection::plugin_connection_status().unwrap();
    assert_eq!(inactive["connections"][0]["state"], "idle");
    assert_eq!(inactive["connections"][0]["sessionCount"], 0);
    assert!(plugin_connection::identify_session(&id, &secret, &peer).is_err());
}

#[test]
fn verified_first_connector_request_is_offered_once_and_retries_notify_once() {
    let f = Fixture::new();
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let secret = &"c".repeat(64);
    let init = |app: Option<AssistantApp>| {
        let id = Uuid::new_v4().to_string();
        let label = if app.is_some() {
            "Untrusted name"
        } else {
            "Codex"
        };
        let response =
            plugin_connection::initialize_session(&id, secret, label, &peer, app).unwrap();
        (id, response)
    };
    let attention =
        |allow_prompt| plugin_connection::plugin_connection_attention(allow_prompt, None).unwrap();
    let review = |operation: &str, input: Value| {
        runtime
            .block_on(plugin_connection::plugin_authorization(
                operation.into(),
                input,
            ))
            .unwrap()
    };

    let (signed_out, request) = init(Some(AssistantApp::Codex));
    assert_eq!(request["state"], "signed_out");
    assert_eq!(request["raiseConsent"], false);
    assert!(attention(false).is_null());
    plugin_connection::close_session(&signed_out, secret).unwrap();
    sign_in_connector_fixture(&f);

    let (unverified, request) = init(None);
    assert_eq!(request["state"], "pending");
    assert_eq!(request["raiseConsent"], false);
    assert!(attention(true).is_null());
    assert!(review(
        "preview",
        json!({"requestId":request["requestId"],"automatic":true})
    )
    .is_null());
    plugin_connection::close_session(&unverified, secret).unwrap();

    let (brief, request) = init(Some(AssistantApp::Codex));
    assert_eq!(request["raiseConsent"], true);
    plugin_connection::close_session(&brief, secret).unwrap();
    assert!(attention(true).is_null());

    let (first, request) = init(Some(AssistantApp::Codex));
    assert_eq!(request["state"], "pending");
    assert_eq!(request["raiseConsent"], true);
    assert_eq!(attention(true), json!({"requestId":request["requestId"]}));
    assert!(attention(false).is_null());
    let (second, joined) = init(Some(AssistantApp::Codex));
    assert_eq!(joined["requestId"], request["requestId"]);
    assert_ne!(joined["raiseConsent"], true);
    plugin_connection::close_session(&first, secret).unwrap();

    let automatic = json!({"requestId":request["requestId"],"automatic":true});
    let preview = review("preview", automatic.clone());
    assert_eq!(preview["verified"], true);
    assert_eq!(preview["client"]["name"], "Codex");
    assert_eq!(review("preview", automatic.clone()), preview);
    assert!(attention(true).is_null());
    let dismiss = json!({"requestId":request["requestId"]});
    assert_eq!(review("preview", dismiss.clone())["verified"], true);
    assert_eq!(review("cancel", dismiss), json!({"cancelled":true}));
    assert!(review("preview", automatic).is_null());
    assert!(attention(true).is_null());
    plugin_connection::close_session(&second, secret).unwrap();
    assert!(attention(true).is_null());

    let (failed, request) = init(Some(AssistantApp::Codex));
    assert_eq!(request["raiseConsent"], false);
    let reconnect = attention(true);
    assert_eq!(reconnect["reconnect"]["name"], "Codex");
    let notice_id = reconnect["reconnect"]["id"].as_str().unwrap().to_owned();
    assert_eq!(attention(false), reconnect);
    plugin_connection::close_session(&failed, secret).unwrap();
    assert!(
        plugin_connection::plugin_connection_attention(false, Some(notice_id.clone()))
            .unwrap()
            .is_null()
    );
    assert!(attention(true).is_null());

    let (replacement, request) = init(Some(AssistantApp::Codex));
    assert_eq!(request["state"], "pending");
    assert!(attention(true).is_null());
    assert_eq!(
        review(
            "approve",
            json!({"requestId":request["requestId"],"scopes":["orka.read"]})
        ),
        json!({"approved":true})
    );
    assert!(plugin_connection::authorize(&replacement, secret, &["orka.read"]).is_ok());
    assert!(attention(true).is_null());
    plugin_connection::close_session(&replacement, secret).unwrap();

    crate::test_support::install_memory_keychain();
    let (_, state) = init(Some(AssistantApp::Codex));
    assert_eq!(state["state"], "signed_out");
    let reconnect = attention(false);
    assert_eq!(reconnect["reconnect"]["name"], "Codex");
    let stale_notice = reconnect["reconnect"]["id"].as_str().unwrap().to_owned();
    assert_ne!(stale_notice, notice_id);
    sign_in_connector_fixture(&f);
    let (resumed, state) = init(Some(AssistantApp::Codex));
    assert_eq!(state["state"], "approved");
    assert!(plugin_connection::authorize(&resumed, secret, &["orka.read"]).is_ok());
    assert!(attention(true).is_null());
    plugin_connection::close_session(&resumed, secret).unwrap();
    assert!(attention(true).is_null());
    assert_eq!(
        review("revoke", json!({"connectionId":replacement})),
        json!({"revoked":true})
    );
    assert!(attention(true).is_null());
    let (_, request) = init(Some(AssistantApp::Codex));
    assert_eq!(request["raiseConsent"], false);
    let reconnect = attention(true);
    assert_eq!(reconnect["reconnect"]["name"], "Codex");
    assert_ne!(reconnect["reconnect"]["id"], stale_notice);
    assert!(
        plugin_connection::plugin_connection_attention(false, Some(stale_notice))
            .unwrap()
            .is_null()
    );
    assert_eq!(attention(false), reconnect);
}

#[test]
fn existing_verified_grants_keep_reconnects_quiet_after_upgrade() {
    let f = Fixture::new();
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    sign_in_connector_fixture(&f);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let secret = &"c".repeat(64);
    let init = |app| {
        let id = Uuid::new_v4().to_string();
        let response = plugin_connection::initialize_session(
            &id,
            secret,
            "Fixture assistant",
            &peer,
            Some(app),
        )
        .unwrap();
        (id, response)
    };
    let approve = |app| {
        let (id, request) = init(app);
        assert_eq!(
            runtime
                .block_on(plugin_connection::plugin_authorization(
                    "approve".into(),
                    json!({"requestId":request["requestId"],"scopes":["orka.read"]}),
                ))
                .unwrap(),
            json!({"approved":true})
        );
        id
    };
    let active = approve(AssistantApp::Codex);
    let idle = approve(AssistantApp::ClaudeCode);
    let revoked = approve(AssistantApp::ClaudeDesktop);
    plugin_connection::close_session(&idle, secret).unwrap();
    runtime
        .block_on(plugin_connection::plugin_authorization(
            "revoke".into(),
            json!({"connectionId":revoked}),
        ))
        .unwrap();

    let path = db::root().unwrap().join("plugin-connection.json");
    let mut previous: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    previous
        .as_object_mut()
        .unwrap()
        .remove("assistantAttention");
    previous["sessions"][&revoked]["members"] = json!({});
    db::atomic(&path, previous.to_string().as_bytes()).unwrap();

    assert_eq!(
        plugin_connection::authorize(&active, secret, &["orka.read"])
            .unwrap()
            .source_agent,
        Some("codex")
    );
    assert!(plugin_connection::plugin_connection_attention(true, None)
        .unwrap()
        .is_null());
    let (resumed, state) = init(AssistantApp::ClaudeCode);
    assert_eq!(state["state"], "approved");
    assert_eq!(
        plugin_connection::authorize(&resumed, secret, &["orka.read"])
            .unwrap()
            .source_agent,
        Some("claude")
    );
    assert!(plugin_connection::plugin_connection_attention(true, None)
        .unwrap()
        .is_null());

    let (replacement, state) = init(AssistantApp::ClaudeDesktop);
    assert_eq!(state["state"], "pending");
    assert_eq!(state["raiseConsent"], false);
    assert!(plugin_connection::authorize(&replacement, secret, &["orka.read"]).is_err());
    let attention = plugin_connection::plugin_connection_attention(true, None).unwrap();
    assert_eq!(attention["reconnect"]["name"], "Claude");
    assert!(attention["reconnect"]["id"].is_string());

    for (app, source) in [
        (AssistantApp::OpenCode, "opencode"),
        (AssistantApp::Antigravity, "antigravity"),
    ] {
        let id = approve(app);
        assert_eq!(
            plugin_connection::authorize(&id, secret, &["orka.read"])
                .unwrap()
                .source_agent,
            Some(source)
        );
    }
}

fn sign_in_connector_fixture(f: &Fixture) {
    let account_id = db::get(&f.db, "user").unwrap();
    crate::auth::test_session(&json!({
        "user":{"id":account_id},"access_token":"fixture","refresh_token":"fixture"
    }))
    .unwrap();
}

/// Signs in to a service, as registering a connector needs.
fn sign_in_connectors(f: &Fixture) {
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":"https://plugin.example"})).unwrap();
    sign_in_connector_fixture(f);
}

/// Signs in and returns a function that registers a new helper of this test's
/// assistant, as the broker does when a bridge starts.
fn connector_registration(f: &Fixture) -> fn() -> Value {
    sign_in_connectors(f);
    || {
        let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
        let peer = Peer {
            helper: identity.clone(),
            assistant: identity,
        };
        let id = Uuid::new_v4().to_string();
        plugin_connection::initialize_session(&id, &"d".repeat(64), "Fixture", &peer, None).unwrap()
    }
}

#[test]
fn connectors_register_while_a_project_syncs() {
    let f = Fixture::new();
    let register = connector_registration(&f);
    let sync = crate::projects::try_lock_scope(f.project["id"].as_str())
        .unwrap()
        .unwrap();
    assert_eq!(register()["state"], "pending");
    drop(sync);
}

#[test]
fn connectors_register_once_a_workspace_sync_finishes() {
    let f = Fixture::new();
    let register = connector_registration(&f);
    let sync = crate::projects::try_lock_scope(None).unwrap().unwrap();
    let bridge = std::thread::spawn(register);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!bridge.is_finished(), "{:?}", bridge.join());
    drop(sync);
    assert_eq!(bridge.join().unwrap()["state"], "pending");
}

#[test]
fn connectors_that_start_together_all_register() {
    let f = Fixture::new();
    let register = connector_registration(&f);
    let start = std::sync::Arc::new(std::sync::Barrier::new(8));
    let bridges = (0..8)
        .map(|_| {
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                register()
            })
        })
        .collect::<Vec<_>>();
    let requests = bridges
        .into_iter()
        .map(|bridge| bridge.join().unwrap())
        .collect::<Vec<_>>();
    // Helpers of one assistant join one pending request.
    assert!(
        requests.iter().all(|request| request["state"] == "pending"
            && request["requestId"] == requests[0]["requestId"]),
        "{requests:?}"
    );
}

/// Registers a new helper of a verified Codex. Its first request opens the
/// approval dialog.
fn register_codex() -> Value {
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let id = Uuid::new_v4().to_string();
    let app = Some(AssistantApp::Codex);
    plugin_connection::initialize_session(&id, &"e".repeat(64), "Codex", &peer, app).unwrap()
}

/// Previews, allows, cancels or revokes a connection, as the approval dialog
/// and Settings do.
fn authorize(operation: &str, input: Value) -> db::Result<Value> {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(plugin_connection::plugin_authorization(
            operation.into(),
            input,
        ))
}

#[test]
fn connections_are_reviewed_while_a_project_syncs() {
    let f = Fixture::new();
    sign_in_connectors(&f);
    let sync = crate::projects::try_lock_scope(f.project["id"].as_str())
        .unwrap()
        .unwrap();
    // A verified assistant's first request opens the approval dialog, which
    // previews it and can cancel it.
    let first = register_codex();
    assert_eq!(first["raiseConsent"], true);
    let shown = authorize(
        "preview",
        json!({"requestId":first["requestId"],"automatic":true}),
    )
    .unwrap();
    assert_eq!(shown["verified"], true);
    assert_eq!(
        authorize("cancel", json!({"requestId":first["requestId"]})),
        Ok(json!({"cancelled":true}))
    );
    let second = register_codex();
    assert_eq!(
        authorize(
            "approve",
            json!({"requestId":second["requestId"],"scopes":["orka.read"]})
        ),
        Ok(json!({"approved":true}))
    );
    drop(sync);
}

#[test]
fn connections_are_approved_once_a_workspace_sync_finishes() {
    let f = Fixture::new();
    let request = connector_registration(&f)();
    let sync = crate::projects::try_lock_scope(None).unwrap().unwrap();
    let input = json!({"requestId":request["requestId"],"scopes":["orka.read"]});
    let approval = std::thread::spawn(move || authorize("approve", input));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!approval.is_finished(), "{:?}", approval.join());
    drop(sync);
    assert_eq!(approval.join().unwrap(), Ok(json!({"approved":true})));
}

#[test]
fn approval_dialogs_cancel_without_waiting_for_a_workspace_sync() {
    let f = Fixture::new();
    sign_in_connectors(&f);
    let request = register_codex();
    let sync = crate::projects::try_lock_scope(None).unwrap().unwrap();
    // The dialog opens for the request, and Cancel closes it for good.
    let prompt = json!({"requestId":request["requestId"]});
    assert_eq!(
        plugin_connection::plugin_connection_attention(true, None),
        Ok(prompt.clone())
    );
    assert_eq!(authorize("cancel", prompt), Ok(json!({"cancelled":true})));
    assert_eq!(
        plugin_connection::plugin_connection_attention(true, None),
        Ok(Value::Null)
    );
    drop(sync);
}

#[tokio::test]
async fn feedback_uses_the_approved_assistant_and_signed_in_account() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":url})).unwrap();
    sign_in_connector_fixture(&f);
    let args = json!({"category":"blocker","text":"Synthetic feedback","context":"Test session"});
    let confirmation = json!({"message":"Feedback sent to Orka administrators.","feedbackId":Uuid::new_v4().to_string()});
    let expected = json!({"name":"get-feedback","arguments":args});
    let receipt = json!({"structuredContent":confirmation,"content":[{"type":"text","text":confirmation.to_string()}]});
    let service = tokio::spawn(async move {
        let mut expected_clients = [None, Some("codex"), None, Some("claude")]
            .into_iter()
            .peekable();
        while expected_clients.peek().is_some() {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let route = line.trim_end().to_owned();
            let mut headers = std::collections::HashMap::new();
            loop {
                line.clear();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
            }
            // Connector usage may independently probe the instance without credentials.
            let client = if let Some(authorization) = headers.get("authorization") {
                assert_eq!(authorization, "Bearer fixture");
                expected_clients.next().unwrap()
            } else {
                None
            };
            let expected_route = if client.is_some() {
                "POST /v2/connector/tools HTTP/1.1"
            } else {
                "GET /v2/instance HTTP/1.1"
            };
            assert_eq!(route, expected_route);
            assert_eq!(
                headers.get("x-orka-feedback-client").map(String::as_str),
                client
            );
            let payload = if client.is_some() {
                let mut body = vec![0; headers["content-length"].parse().unwrap()];
                stream.read_exact(&mut body).await.unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
                receipt.to_string()
            } else {
                json!({"version":1,"auth":{},"desktopConnector":1,"productFeedback":1}).to_string()
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", payload.len());
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let secret = "f".repeat(64);
    for app in [AssistantApp::Codex, AssistantApp::ClaudeCode] {
        let id = Uuid::new_v4().to_string();
        let request =
            plugin_connection::initialize_session(&id, &secret, "Fixture", &peer, Some(app))
                .unwrap();
        assert_eq!(
            plugin_connection::plugin_authorization(
                "approve".into(),
                json!({"requestId":request["requestId"],"scopes":["orka.read","orka.feedback"]}),
            )
            .await
            .unwrap(),
            json!({"approved":true})
        );
        let result = crate::plugin_mcp::call_session(&id, &secret, "get-feedback", &args)
            .await
            .unwrap();
        assert_eq!(result["structuredContent"], confirmation);
    }
    service.await.unwrap();
}

/// Orka refuses the local connector only to an assistant it sets up with the
/// service's Hosted MCP, and never to one it can't verify, such as Pi, even
/// once Orka has moved Pi to that Hosted MCP.
#[tokio::test]
async fn the_local_connector_serves_assistants_that_cant_use_hosted_mcp() {
    let f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":url})).unwrap();
    sign_in_connector_fixture(&f);
    let advertised = std::sync::Arc::new(std::sync::Mutex::new(Value::Null));
    let instance = advertised.clone();
    let service = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            let (route, _) = crate::test_http::read_request(&mut socket).await;
            assert_eq!(route, "GET /v2/instance");
            let body = instance.lock().unwrap().clone();
            crate::test_http::respond(socket, 200, &body).await;
        }
    });
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let secret = "f".repeat(64);
    let mut sessions = Vec::new();
    for app in [
        Some(AssistantApp::Codex),
        Some(AssistantApp::ClaudeCode),
        Some(AssistantApp::OpenCode),
        // An assistant without a signature to verify, such as Pi.
        None,
    ] {
        let id = Uuid::new_v4().to_string();
        let request =
            plugin_connection::initialize_session(&id, &secret, "Fixture", &peer, app).unwrap();
        let approval = json!({"requestId":request["requestId"],"scopes":["orka.read"]});
        assert_eq!(
            plugin_connection::plugin_authorization("approve".into(), approval).await,
            Ok(json!({"approved":true}))
        );
        sessions.push(id);
    }
    // Orka moved Pi to the service's Hosted MCP.
    let sidecar = db::home()
        .unwrap()
        .join(".pi/agent/extensions/orka/orka-hook.json");
    fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
    fs::write(
        &sidecar,
        json!({"command":"/Applications/Orka.app/Contents/MacOS/portable-workspace-mac","profile":"default","version":"0.3.40","url":"https://orka.example.test/mcp/hosted"}).to_string(),
    )
    .unwrap();
    let refused = Err(crate::plugin_update::USE_HOSTED.to_owned());
    for (mode, listed, expected) in [
        // A self-hosted service's redirect allowlist refuses the loopback
        // callbacks that Codex and Claude Code sign in to Hosted MCP with.
        ("self-hosted", None, [Ok(()), Ok(()), Ok(()), Ok(())]),
        (
            "cloud",
            None,
            [refused.clone(), refused.clone(), Ok(()), Ok(())],
        ),
        (
            "self-hosted",
            Some(json!(["claude_code"])),
            [Ok(()), refused.clone(), Ok(()), Ok(())],
        ),
        (
            "cloud",
            Some(json!(["codex"])),
            [refused.clone(), Ok(()), Ok(()), Ok(())],
        ),
        (
            "self-hosted",
            Some(json!(["pi"])),
            [Ok(()), Ok(()), Ok(()), Ok(())],
        ),
    ] {
        let mut instance = json!({
            "version":1,"auth":{},"desktopConnector":1,"mode":mode,"hostedMcp":1,
            "hostedMcpServer":{"url":"https://orka.example.test/mcp/hosted"}
        });
        if let Some(listed) = listed {
            instance["hostedMcpServer"]["localAssistants"] = listed;
        }
        *advertised.lock().unwrap() = instance.clone();
        for (id, expected) in sessions.iter().zip(expected) {
            let binding = plugin_connection::authorize(id, &secret, &["orka.read"]).unwrap();
            assert_eq!(
                crate::plugin_update::require_legacy_connector(&binding).await,
                expected,
                "{instance}"
            );
        }
    }
    service.abort();
}

/// OpenCode keeps its local connector on a service whose Hosted MCP accepts
/// it, until Orka has moved OpenCode to that Hosted MCP.
#[tokio::test]
async fn opencode_keeps_the_local_connector_until_orka_moves_it_to_hosted_mcp() {
    let f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":url})).unwrap();
    sign_in_connector_fixture(&f);
    let advertised = std::sync::Arc::new(std::sync::Mutex::new(Value::Null));
    let instance = advertised.clone();
    let service = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            let (route, _) = crate::test_http::read_request(&mut socket).await;
            assert_eq!(route, "GET /v2/instance");
            let body = instance.lock().unwrap().clone();
            crate::test_http::respond(socket, 200, &body).await;
        }
    });
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let (id, secret) = (Uuid::new_v4().to_string(), "e".repeat(64));
    let request = plugin_connection::initialize_session(
        &id,
        &secret,
        "Fixture",
        &peer,
        Some(AssistantApp::OpenCode),
    )
    .unwrap();
    let approval = json!({"requestId":request["requestId"],"scopes":["orka.read"]});
    assert_eq!(
        plugin_connection::plugin_authorization("approve".into(), approval).await,
        Ok(json!({"approved":true}))
    );
    let hosted = "https://orka.example.test/mcp/hosted";
    let other = "https://other.example.test/mcp/hosted";
    let config = db::home().unwrap().join(".config/opencode");
    let sidecar = config.join("plugins/orka/orka-hook.json");
    fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
    let refused = Err(crate::plugin_update::OPENCODE_USE_HOSTED.to_owned());
    let remote = |url: &str| json!({"type":"remote","url":url});
    let local = json!({"type":"local","command":["/usr/local/bin/orka-bridge","--orka-plugin"]});
    for (listed, recorded, orka, expected) in [
        // Orka hasn't moved OpenCode yet.
        (json!(["opencode"]), None, local.clone(), Ok(())),
        // Orka moved it to another service's Hosted MCP.
        (json!(["opencode"]), Some(other), remote(other), Ok(())),
        (json!(["opencode"]), Some(hosted), remote(hosted), refused),
        // The person then turned that server off, which makes it theirs.
        (
            json!(["opencode"]),
            Some(hosted),
            json!({"type":"remote","url":hosted,"enabled":false}),
            Ok(()),
        ),
        // Or replaced it with a command of their own.
        (json!(["opencode"]), Some(hosted), local, Ok(())),
        // The service no longer accepts OpenCode, so Orka moves it back.
        (json!(["codex"]), Some(hosted), remote(hosted), Ok(())),
    ] {
        let mut record = json!({"command":"/Applications/Orka.app/Contents/MacOS/portable-workspace-mac","profile":"default","version":"0.3.40"});
        if let Some(recorded) = recorded {
            record["url"] = json!(recorded);
        }
        fs::write(&sidecar, record.to_string()).unwrap();
        fs::write(
            config.join("opencode.json"),
            json!({"mcp":{"servers":{"orka":orka}}}).to_string(),
        )
        .unwrap();
        *advertised.lock().unwrap() = json!({
            "version":1,"auth":{},"desktopConnector":1,"mode":"cloud","hostedMcp":1,
            "hostedMcpServer":{"url":hosted,"localAssistants":listed}
        });
        let binding = plugin_connection::authorize(&id, &secret, &["orka.read"]).unwrap();
        assert_eq!(
            crate::plugin_update::require_legacy_connector(&binding).await,
            expected,
            "{record}"
        );
    }
    service.abort();
}

/// Antigravity keeps the local connector on a service whose Hosted MCP
/// accepts it, until Orka has moved the plugin's connector to that Hosted MCP.
#[tokio::test]
async fn antigravity_keeps_the_local_connector_until_orka_moves_it_to_hosted_mcp() {
    let f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":url})).unwrap();
    sign_in_connector_fixture(&f);
    let advertised = std::sync::Arc::new(std::sync::Mutex::new(Value::Null));
    let instance = advertised.clone();
    let service = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            let (route, _) = crate::test_http::read_request(&mut socket).await;
            assert_eq!(route, "GET /v2/instance");
            let body = instance.lock().unwrap().clone();
            crate::test_http::respond(socket, 200, &body).await;
        }
    });
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let (id, secret) = (Uuid::new_v4().to_string(), "f".repeat(64));
    let request = plugin_connection::initialize_session(
        &id,
        &secret,
        "Fixture",
        &peer,
        Some(AssistantApp::Antigravity),
    )
    .unwrap();
    let approval = json!({"requestId":request["requestId"],"scopes":["orka.read"]});
    assert_eq!(
        plugin_connection::plugin_authorization("approve".into(), approval).await,
        Ok(json!({"approved":true}))
    );
    let hosted = "https://orka.example.test/mcp/hosted";
    let other = "https://other.example.test/mcp/hosted";
    let plugin = db::home().unwrap().join(".gemini/config/plugins/orka");
    fs::create_dir_all(&plugin).unwrap();
    let refused = Err(crate::plugin_update::ANTIGRAVITY_USE_HOSTED.to_owned());
    let remote = |url: &str| json!({"serverUrl":url});
    let local = json!({"command":"/Applications/Orka.app/Contents/MacOS/portable-workspace-mac","args":["--orka-plugin"]});
    for (listed, recorded, orka, expected) in [
        // Orka hasn't moved Antigravity yet.
        (json!(["antigravity"]), None, local.clone(), Ok(())),
        // The plugin's server is the service's, but Orka hasn't recorded the
        // move, as after `agy` failed to take away a global one.
        (json!(["antigravity"]), None, remote(hosted), Ok(())),
        // Orka moved it to another service's Hosted MCP.
        (json!(["antigravity"]), Some(other), remote(other), Ok(())),
        (
            json!(["antigravity"]),
            Some(hosted),
            remote(hosted),
            refused,
        ),
        // The plugin's server is turned off.
        (
            json!(["antigravity"]),
            Some(hosted),
            json!({"serverUrl":hosted,"disabled":true}),
            Ok(()),
        ),
        // The plugin's server runs Orka again, whatever the record says.
        (json!(["antigravity"]), Some(hosted), local.clone(), Ok(())),
        // The service no longer accepts Antigravity, so Orka moves it back.
        (json!(["codex"]), Some(hosted), remote(hosted), Ok(())),
    ] {
        let mut record = json!({"command":"/Applications/Orka.app/Contents/MacOS/portable-workspace-mac","profile":"default","version":"0.3.40"});
        if let Some(recorded) = recorded {
            record["url"] = json!(recorded);
        }
        fs::write(plugin.join("orka-hook.json"), record.to_string()).unwrap();
        fs::write(
            plugin.join("mcp_config.json"),
            json!({"mcpServers":{"orka":orka}}).to_string(),
        )
        .unwrap();
        *advertised.lock().unwrap() = json!({
            "version":1,"auth":{},"desktopConnector":1,"mode":"self-hosted","hostedMcp":1,
            "hostedMcpServer":{"url":hosted,"localAssistants":listed}
        });
        let binding = plugin_connection::authorize(&id, &secret, &["orka.read"]).unwrap();
        assert_eq!(
            crate::plugin_update::require_legacy_connector(&binding).await,
            expected,
            "{record}"
        );
    }
    service.abort();
}

#[tokio::test]
async fn connector_pi_shares_require_consent_for_the_frozen_preview_from_either_interface() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let mut f = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let origin = address.as_str();
    let legacy_service = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let body = match line.trim_end() {
                "GET /v2/instance HTTP/1.1" => r#"{"version":1,"auth":{},"desktopConnector":1}"#,
                "GET /v2/projects/capabilities HTTP/1.1" => "{}",
                route => panic!("Unexpected request in legacy service fixture: {route}"),
            };
            loop {
                line.clear();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });
    crate::test_support::install_memory_keychain();
    db::set(&f.db, "config", &json!({"apiUrl":origin})).unwrap();
    sign_in_connector_fixture(&f);
    f.db = db::open().unwrap();
    db::upsert(
        &f.db,
        "projects",
        f.project["id"].as_str().unwrap(),
        "",
        &f.project,
    )
    .unwrap();
    let session = Uuid::new_v4().to_string();
    let secret = "c".repeat(64);
    let identity = ProcessIdentity::read(std::process::id()).unwrap().0;
    let peer = Peer {
        helper: identity.clone(),
        assistant: identity,
    };
    let request = plugin_connection::initialize_session(
        &session,
        &secret,
        "Codex",
        &peer,
        Some(AssistantApp::Codex),
    )
    .unwrap();
    plugin_connection::plugin_authorization(
        "approve".into(),
        json!({
            "requestId":request["requestId"],"scopes":["orka.read","orka.write"]
        }),
    )
    .await
    .unwrap();

    let status =
        crate::plugin_mcp::call_session(&session, &secret, "get_connection_status", &json!({}))
            .await
            .unwrap();
    assert_eq!(
        status["content"][0]["text"],
        status["structuredContent"].to_string()
    );
    let status = &status["structuredContent"];
    assert_eq!(status["state"], "approved");
    assert_eq!(status["connection"]["state"], "approved");
    assert!(status.get("connections").is_none());

    let pi = Uuid::new_v4().to_string();
    let directory = crate::pi_sessions::directory().unwrap();
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join(format!("{pi}.jsonl")), native::encode(&[
        json!({"type":"session","version":3,"id":pi,"cwd":f.root}),
        json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Compare"}}),
        json!({"type":"message","id":"b","parentId":"a","message":{"role":"toolResult","content":"Saved tool result"}}),
        json!({"type":"message","id":"c","parentId":"a","message":{"role":"assistant","content":"Current branch"}}),
    ])).unwrap();
    let project = &f.project["id"];
    let listed = crate::plugin_mcp::call_session(
        &session,
        &secret,
        "list_local_resources",
        &json!({"projectId":project,"kind":"session","nativeId":pi}),
    )
    .await
    .unwrap();
    let item = &listed["structuredContent"]["items"][0];
    assert_eq!(item["provider"], "pi");
    let arguments = json!({"projectId":project, "kind":"session", "resourceId":item["resourceId"]});
    let preview = crate::plugin_mcp::call_session(&session, &secret, "preview_share", &arguments)
        .await
        .unwrap();
    let preview = &preview["structuredContent"];
    assert_eq!(
        preview["piScope"],
        json!({"entries":3,"offBranchEntries":1})
    );
    let mut desktop_input = arguments;
    desktop_input["accountId"] = db::get(&f.db, "user").unwrap();
    desktop_input["serviceOrigin"] = json!(origin);
    let desktop =
        crate::resource_commands::run_command("preview-share".into(), desktop_input, None)
            .await
            .unwrap();
    for args in [
        json!({"projectId":project, "previewToken":desktop["previewToken"]}),
        json!({"projectId":project, "previewToken":preview["previewToken"]}),
        json!({"projectId":project, "previewToken":preview["previewToken"], "acknowledgedPiPreviewToken":desktop["previewToken"]}),
    ] {
        let error = crate::plugin_mcp::call_session(&session, &secret, "share_selected", &args)
            .await
            .unwrap_err();
        assert!(
            error.contains("Confirm sharing the complete Pi session"),
            "{error}"
        );
    }
    assert!(f.outbox().is_empty());
    let args = json!({"projectId":project,"previewToken":preview["previewToken"],"acknowledgedPiPreviewToken":preview["previewToken"]});
    let submit = || crate::plugin_mcp::call_session(&session, &secret, "share_selected", &args);
    let receipt = submit().await.unwrap();
    assert_eq!(receipt["structuredContent"]["status"], "queued");
    assert_eq!(submit().await.unwrap(), receipt);
    let outbox = f.outbox();
    assert_eq!(outbox.len(), 1);
    let change = &outbox[0];
    assert_eq!(
        crate::history::resource_records(&change["resource"]).unwrap()[2]["id"],
        "b"
    );
    f.db.execute("DELETE FROM meta WHERE key GLOB 'share-preview:*'", [])
        .unwrap();
    let queued = json!({"id":change["id"],"project":project,"path":crate::selective_sharing::QUEUE_PATH,"value":change});
    assert_eq!(
        crate::selective_sharing::authorized_origin(&f.db, &queued)
            .unwrap()
            .as_deref(),
        Some(origin)
    );
    legacy_service.abort();
}

#[test]
fn verified_connector_access_survives_new_processes_but_not_revocation_or_workspace_changes() {
    use std::process::Command;

    let f = Fixture::new();
    crate::test_support::install_memory_keychain();
    let config = json!({"apiUrl":"https://plugin.example"});
    db::set(&f.db, "config", &config).unwrap();
    let sign_in = || sign_in_connector_fixture(&f);
    sign_in();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let review = |operation: &str, input: Value| {
        runtime
            .block_on(plugin_connection::plugin_authorization(
                operation.into(),
                input,
            ))
            .unwrap()
    };
    let secret = &"c".repeat(64);
    let helper = ProcessIdentity::read(std::process::id()).unwrap().0;
    let mut first_parent = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let mut second_parent = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let first = Peer {
        helper: helper.clone(),
        assistant: ProcessIdentity::read(first_parent.id()).unwrap().0,
    };
    let second = Peer {
        helper,
        assistant: ProcessIdentity::read(second_parent.id()).unwrap().0,
    };
    let init = |peer, app| {
        let id = Uuid::new_v4().to_string();
        let state =
            plugin_connection::initialize_session(&id, secret, "Spoofable label", peer, app)
                .unwrap();
        (id, state)
    };
    let approve = |request: &Value| {
        review(
            "approve",
            json!({"requestId":request["requestId"],"scopes":["orka.read"]}),
        )
    };

    let (first_id, request) = init(&first, Some(AssistantApp::Codex));
    assert_eq!(request["state"], "pending");
    assert_eq!(approve(&request), json!({"approved":true}));
    assert!(plugin_connection::authorize(&first_id, secret, &["orka.read"]).is_ok());
    first_parent.kill().unwrap();
    first_parent.wait().unwrap();
    assert!(plugin_connection::identify_session(&first_id, secret, &first).is_err());
    let idle = plugin_connection::plugin_connection_status().unwrap();
    assert_eq!(idle["connections"][0]["state"], "idle");
    assert_eq!(idle["connections"][0]["scopes"], json!(["orka.read"]));
    assert_eq!(idle["reconnectRequired"], false);

    for app in [
        None,
        Some(AssistantApp::ClaudeCode),
        Some(AssistantApp::ClaudeDesktop),
    ] {
        let (id, request) = init(&second, app);
        assert_eq!(request["state"], "pending");
        assert!(plugin_connection::authorize(&id, secret, &["orka.read"]).is_err());
        plugin_connection::close_session(&id, secret).unwrap();
        assert!(review("preview", json!({"requestId":request["requestId"]})).is_null());
        assert!(approve(&request).is_null());
    }
    let (returned, state) = init(&second, Some(AssistantApp::Codex));
    assert_eq!(state["state"], "approved");
    assert!(plugin_connection::identify_session(&returned, secret, &first).is_err());
    assert!(plugin_connection::identify_session(&returned, secret, &second).is_ok());
    assert!(plugin_connection::authorize(&returned, secret, &["orka.read"]).is_ok());
    for scope in ["orka.write", "orka.manage", plugin_connection::INBOX_SCOPE] {
        assert!(plugin_connection::authorize(&returned, secret, &[scope]).is_err());
    }
    plugin_connection::close_session(&returned, secret).unwrap();
    review("revoke", json!({"connectionId":first_id}));
    let (replacement, request) = init(&second, Some(AssistantApp::Codex));
    assert_eq!(request["state"], "pending");
    assert_eq!(approve(&request), json!({"approved":true}));

    db::set(&f.db, "config", &json!({"apiUrl":"https://other.example"})).unwrap();
    db::set(&f.db, "config", &config).unwrap();
    sign_in();
    assert!(plugin_connection::authorize(&replacement, secret, &["orka.read"]).is_err());
    let (new_session, request) = init(&second, Some(AssistantApp::Codex));
    assert_eq!(request["state"], "pending");
    assert_eq!(approve(&request), json!({"approved":true}));
    db::guest().unwrap();
    sign_in();
    assert!(plugin_connection::authorize(&new_session, secret, &["orka.read"]).is_err());
    assert_eq!(
        init(&second, Some(AssistantApp::Codex)).1["state"],
        "pending"
    );
    second_parent.kill().unwrap();
    second_parent.wait().unwrap();
}
