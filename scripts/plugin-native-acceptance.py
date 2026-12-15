import argparse, base64, hashlib, http.server, json, os, pathlib, queue, shlex, sqlite3, subprocess, tempfile, threading, uuid, socket, struct, time, sys, signal, fcntl
from urllib.parse import parse_qs

parser = argparse.ArgumentParser(
    description="Exercise local Orka plugin operations with disposable native and HTTP fixtures."
)
parser.add_argument(
    "--binary",
    type=pathlib.Path,
    default=pathlib.Path(__file__).resolve().parents[1]
    / "apps/mac/src-tauri/target/debug/portable-workspace-mac",
)
parser.add_argument("--service-fixture", type=pathlib.Path)
parser.add_argument(
    "--pi", type=pathlib.Path,
    help="Also check an installed Pi CLI against the synthetic service.",
)
parser.add_argument(
    "--opencode", type=pathlib.Path,
    help="Also check that an installed OpenCode CLI registers the bridge in an isolated home.",
)
parser.add_argument(
    "--agy", type=pathlib.Path,
    help="Also check an installed Antigravity CLI against the synthetic service.",
)
options = parser.parse_args()
if options.pi and options.service_fixture:
    parser.error("--pi requires the synthetic service; omit --service-fixture.")
if options.agy and options.service_fixture:
    parser.error("--agy requires the synthetic service; omit --service-fixture.")
BINARY = pathlib.Path(
    os.environ.get("ORKA_CONNECTOR_NATIVE_BINARY", options.binary)
).resolve()
service_fixture = (
    json.loads(options.service_fixture.read_text()) if options.service_fixture else None
)
if not BINARY.is_file():
    parser.error("Build the debug Orka executable first, or pass --binary.")
uid, pid, rid, changeid, deviceid = [str(uuid.uuid4()) for _ in range(5)]
requests = []
blobs = {}
installation_mode = "allow"
skill = None
desktop_connector_capability = 1
decision_source, unrelated_source, root_decision, folder_decision, selected_memory = (
    str(uuid.uuid4()) for _ in range(5)
)
handoff_mode = "available"
handoff_prepared = False
# The assistants /v2/instance offers Hosted MCP for, while a check sets them.
hosted_assistants = None
if service_fixture:
    uid = service_fixture["accounts"][0]["id"]
    pid = service_fixture["projectId"]
active_user = uid
scopes = ["orka.read", "orka.write", "orka.manage", "orka.open_session", "orka.inbox", "orka.feedback"]
requested_scopes = [*scopes, "orka.handoffs.read", "orka.handoffs.create"]
TOOL_COUNT = 37
FEEDBACK_MESSAGE = "Feedback sent to Orka administrators."
FEEDBACK_ID = str(uuid.uuid4())
feedback_capability = 1
inbox_messages = {}
inbox_details_supported = False
inbox_threads_supported = False
inbox_assignment_supported = False
inbox_target = {"id": str(uuid.uuid4()), "name": "Claude", "createdAt": "2026-01-01T00:00:00Z"}
inbox_replies = {}

def compact(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))

def blob(data, path, executable=False):
    digest = hashlib.sha256(data).hexdigest()
    blobs[digest] = data
    return {"path": path, "hash": digest, "size": len(data), "executable": executable}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def respond(self, value, status=200, raw=False):
        body = value if raw else compact(value).encode()
        self.send_response(status)
        self.send_header(
            "Content-Type", "application/octet-stream" if raw else "application/json"
        )
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def handle_call(self):
        global handoff_prepared
        data = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        body = (
            json.loads(data)
            if data
            and self.headers.get("Content-Type", "").startswith("application/json")
            else data
        )
        requests.append((self.command, self.path, body))
        # Instance discovery also runs before sign-in. Every other tested
        # service route must use the native fixture credential.
        if (self.command, self.path) != ("GET", "/v2/instance"):
            assert self.headers.get("Authorization") == "Bearer native-fixture-token"
        if self.path == "/v2/connector/tools":
            name = body["name"]
            if name == "get_profile":
                result = {"accountId": active_user, "serviceOrigin": origin}
            elif name == "list_projects":
                result = {
                    "items": [{"id": pid, "name": "Native fixture", "role": "owner"}]
                }
            elif name == "list_skills":
                result = {"items": []}
            elif name == "get_project_context":
                args = body["arguments"]
                assert args["projectId"] == pid and args["sourceId"] == decision_source
                assert args["query"] == "orka_type: decision"
                if handoff_mode == "context_unavailable":
                    self.respond({"error": "Context unavailable"}, 503)
                    return
                if handoff_mode == "context_forbidden":
                    self.respond({"error": "Project access denied"}, 403)
                    return

                def decision(ident, scope="", source=decision_source, truncated=False):
                    return {
                        "id": ident, "kind": "memory", "projectId": pid,
                        "sourceId": source, "scope": scope, "revision": 3,
                        "excerpt": "---\norka_type: decision\n---\nDecision: Preserve a bounded queue.\nReason: An unbounded queue exhausted the worker pool.\n",
                        "truncated": truncated,
                    }
                if handoff_mode == "decision_superseded" and handoff_prepared:
                    result = {"items": [decision(selected_memory)], "nextCursor": None}
                elif "cursor" not in args:
                    result = {
                        "items": [
                            decision(str(uuid.uuid4()), source=unrelated_source),
                            decision(str(uuid.uuid4()), "ingestion-old"),
                            decision(str(uuid.uuid4()), truncated=True),
                            decision(selected_memory),
                            decision(root_decision),
                        ],
                        "nextCursor": {"revision": 3, "resourceId": root_decision},
                    }
                else:
                    assert args["cursor"] == {"revision": 3, "resourceId": root_decision}
                    result = {
                        "items": [decision(folder_decision, "ingestion")],
                        "nextCursor": None,
                    }
            elif name == "prepare_claude_handoff":
                args = body["arguments"]
                assert args["projectId"] == pid and args["goal"] == "Resume ingestion"
                assert "decisionSourceId" not in args and "decisionScope" not in args
                ids = args.get("resourceIds", [])
                if handoff_mode == "decision_revoked" and root_decision in ids:
                    self.respond({"error": "Source unavailable"}, 404)
                    return
                if handoff_mode == "decision_superseded" and root_decision in ids:
                    handoff_prepared = True
                sources = [
                    {
                        "id": ident, "kind": "memory", "projectId": pid,
                        "sourceId": decision_source,
                        "revision": 4 if handoff_mode == "decision_changed" and ident == root_decision else 3,
                    }
                    for ident in ids
                ]
                result = {
                    "markdown": "Fixture rationale: an unbounded queue exhausted the worker pool"
                    if root_decision in ids else "Fixture handoff with caller-selected sources",
                    "sources": sources,
                }
            elif name == "review_request":
                content = base64.b64encode(b"x" * 1_000_000).decode()
                result = {
                    "request": {"id": body["arguments"]["requestId"]},
                    "files": [
                        {"path": name, "contentBase64": content}
                        for name in ["SKILL.md", "one.txt", "two.txt", "three.txt"]
                    ],
                    "previewHash": "a" * 64,
                }
            elif name == "create_memory":
                result = {"created": True}
            elif name == "get-feedback":
                args = body["arguments"]
                assert isinstance(args["text"], str) and args["category"] == "bug"
                assert set(args) <= {"category", "text", "tool", "context", "requestId"}
                # Only the broker's signed assistant identity can supply attribution.
                assert self.headers.get("X-Orka-Feedback-Client") is None
                result = {"message": FEEDBACK_MESSAGE, "feedbackId": FEEDBACK_ID}
            elif name == "update_permissions":
                result = {"updated": True}
            else:
                self.respond({"error": "Unexpected connector tool"}, 400)
                return
            self.respond(
                {
                    "content": [{"type": "text", "text": compact(result)}],
                    "structuredContent": result,
                }
            )
        elif self.path.startswith("/v2/blobs/"):
            digest = self.path.rsplit("/", 1)[1]
            if self.command == "PUT":
                assert hashlib.sha256(data).hexdigest() == digest
                blobs[digest] = data
                self.respond({})
            else:
                self.respond(blobs[digest], raw=True)
        elif self.path.split("?", 1)[0] == "/v2/inbox":
            query = parse_qs(self.path.partition("?")[2])
            assert query["details"] == query["threads"] == query["agent"] == query["agentIdentity"] == ["1"]
            assert query["images"] == ["1"]
            source_agent = self.headers.get("X-Orka-Inbox-Agent")
            if self.command == "POST":
                assert "agentAssignment" not in query
                fields = {"id", "projectId", "title", "body"}
                if inbox_details_supported:
                    fields.update(("author", "metadata"))
                assert set(body).issubset(fields)
                ident = str(uuid.uuid4())
                project = body.get("projectId")
                assert project is None or project == pid
                message = {
                    "id": ident, "projectId": project,
                    "projectName": "Native fixture" if project else None,
                    "title": body["title"], "preview": body["body"], "body": body["body"],
                    "createdAt": "2026-01-01T00:00:00Z", "status": "open", "revision": 1,
                    "authorName": "Fixture member", "claimedByName": None, "claimedByYou": False,
                }
                if source_agent:
                    message["sourceAgent"] = source_agent
                if inbox_details_supported:
                    metadata = dict(body.get("metadata", {}))
                    if project:
                        metadata.update(projectId=project, projectName="Native fixture")
                    message.update(author=body.get("author"), metadata=metadata)
                if inbox_threads_supported:
                    message.update(replyCount=0, lastActivityAt=message["createdAt"])
                inbox_messages[ident] = message
                self.respond(message)
            else:
                assert source_agent is None
                assert query["agentAssignment"] == ["1"]
                status = query.get("status", [None])[0]
                self.respond({
                    "items": [
                        {key: value for key, value in item.items() if key not in {"body", "metadata"}}
                        for item in sorted(
                            inbox_messages.values(),
                            key=lambda item: item.get("lastActivityAt", item["createdAt"]),
                            reverse=True,
                        )
                        if status is None or item["status"] == status
                    ],
                    "nextCursor": None, "privateAvailable": True,
                    "projects": [{"id": pid, "name": "Native fixture"}],
                    **({"detailsSupported": True} if inbox_details_supported else {}),
                    **({"threadsSupported": True} if inbox_threads_supported else {}),
                })
        elif self.path.startswith("/v2/inbox/"):
            path, _, query = self.path.partition("?")
            query = parse_qs(query)
            assert query.pop("agent") == ["1"]
            assert query.pop("agentIdentity") == ["1"]
            assert query.pop("images") == ["1"]
            source_agent = self.headers.get("X-Orka-Inbox-Agent")
            if path.endswith("/replies"):
                if not inbox_threads_supported:
                    self.respond({"error": "Inbox replies unavailable"}, 404)
                    return
                message_id = path.split("/")[-2]
                message = inbox_messages[message_id]
                replies = inbox_replies.setdefault(message_id, {})
                if self.command == "POST":
                    assert set(body) == {"id", "body"}
                    request_id = str(uuid.UUID(body["id"]))
                    assert request_id == body["id"]
                    if request_id not in replies:
                        reply = {
                            "id": str(uuid.uuid4()), "messageId": message_id,
                            "body": body["body"], "authorName": "Fixture member",
                            "createdAt": f"2026-01-01T00:00:0{len(replies) + 1}Z",
                        }
                        if source_agent:
                            reply["sourceAgent"] = source_agent
                        replies[request_id] = reply
                        message.update(replyCount=len(replies), lastActivityAt=reply["createdAt"])
                    self.respond(replies[request_id])
                else:
                    assert source_agent is None
                    items = list(reversed(replies.values()))
                    cursor = "older&more=1"
                    if query:
                        assert query == {"cursor": [cursor]}
                        self.respond({"items": items[1:], "nextCursor": None})
                    else:
                        self.respond({"items": items[:1], "nextCursor": cursor if len(items) > 1 else None})
                return
            assert source_agent is None
            assignment = self.command == "POST" and body["action"] == "assign"
            if self.command == "GET" or assignment:
                assert query.pop("agentAssignment") == ["1"]
            assert query == {"details": ["1"], "threads": ["1"]}
            message = inbox_messages[path.rsplit("/", 1)[1]]
            if self.command == "POST":
                if assignment:
                    assert inbox_assignment_supported and set(body) == {"action", "expectedRevision", "agentConnectionId"}
                    if body["expectedRevision"] != message["revision"] or message["status"] != "open":
                        self.respond({"error": "The handoff changed"}, 409)
                        return
                    if body["agentConnectionId"] != inbox_target["id"]:
                        self.respond({"error": "Agent no longer available"}, 404)
                        return
                    message["assignedAgentName"] = inbox_target["name"]
                elif "assignedAgentName" in message:
                    self.respond({"error": "The handoff belongs to its assigned connection"}, 409)
                    return
                else:
                    assert body == {"action": "claim", "expectedRevision": message["revision"]}
                message.update(status="claimed", revision=2, claimedByName="Fixture member", claimedByYou=True)
            if inbox_assignment_supported and self.command == "GET" and message["status"] == "open":
                self.respond(dict(message, assignableAgents=[inbox_target]))
            else:
                self.respond(message)
        elif self.path == "/v2/instance":
            instance = {"desktopConnector": desktop_connector_capability, "inbox": 1, "productFeedback": feedback_capability}
            if hosted_assistants is not None:
                instance.update(
                    version=1, auth={}, mode="self-hosted", hostedMcp=1,
                    hostedMcpServer={"url": origin + "/mcp/hosted", "localAssistants": hosted_assistants},
                )
            self.respond(instance)
        elif self.path == "/v2/projects/capabilities":
            self.respond({"deviceHardware": 0, "selectedSharing": 1})
        elif self.path == "/v2/devices":
            self.respond([] if self.command == "GET" else {})
        elif self.path.startswith("/v2/projects?"):
            self.respond(
                [
                    {
                        "id": pid,
                        "name": "Native fixture",
                        "role": "owner",
                        "governed": False,
                        "policyRevision": 0,
                        "lifecycleRevision": 0,
                    }
                ]
            )
        elif self.path == "/v2/sync/push":
            assert body["id"] == changeid
            resource = dict(
                body["resource"],
                projectId=pid,
                revision=1,
                owner=uid,
                updatedBy=uid,
                updatedAt="2026-11-13T00:00:00Z",
            )
            self.respond(
                {"conflict": False, "event": {"resource": resource, "conflicts": []}}
            )
        elif self.path.startswith("/v2/sync/pull?"):
            self.respond(
                {
                    "events": [],
                    "cursor": 1,
                    "hasMore": False,
                    "reset": False,
                    "policyRevision": 0,
                    "requests": [],
                    "presence": [],
                }
            )
        elif self.path == "/v2/governance/action" and body["action"] == "installation":
            assert body["input"]["resourceId"] == skill["resourceId"]
            if installation_mode == "deny":
                self.respond({"error": "Access removed"}, 403)
            elif installation_mode == "stale":
                self.respond({"error": "Resource revision changed"}, 409)
            else:
                assert body["input"]["expectedRevision"] == skill["revision"]
                self.respond({"resource": skill, "access": {"canRead": True}})
        else:
            self.respond({"error": "Unexpected fixture route: " + self.path}, 500)

    do_GET = do_POST = do_PUT = handle_call

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
origin = (
    service_fixture["serviceOrigin"]
    if service_fixture
    else f"http://127.0.0.1:{server.server_port}"
)
with tempfile.TemporaryDirectory(prefix="orka-plugin-native-") as temp:
    root = pathlib.Path(temp)
    home = root / "home"
    project = root / "project"
    home.mkdir()
    project.mkdir()
    env = dict(
        os.environ,
        ORKA_TEST_HOME=str(home),
        CODEX_HOME=str(home / ".codex"),
        CLAUDE_CONFIG_DIR=str(home / ".claude"),
    )
    proc = subprocess.Popen(
        [str(BINARY), "--orka-native-test"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )
    replies = queue.Queue()
    threading.Thread(
        target=lambda: [replies.put(line) for line in proc.stdout], daemon=True
    ).start()
    bridges = []

    def native(value, allow_error=False):
        proc.stdin.write(compact(value) + "\n")
        proc.stdin.flush()
        response = json.loads(replies.get(timeout=50))
        if not allow_error:
            assert "error" not in response, response
        return response

    class Bridge:
        def __init__(self, name="Native fixture assistant", separate_parent=False):
            command = [str(BINARY), "--orka-plugin"]
            if separate_parent:
                command = [
                    sys.executable, "-c",
                    "import subprocess,sys;sys.exit(subprocess.call(sys.argv[1:]))",
                    *command,
                ]
            self.proc = subprocess.Popen(
                command,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                env=env,
            )
            self.queue = queue.Queue()
            self.counter = 0
            self.killed = False
            bridges.append(self)
            threading.Thread(
                target=lambda: [self.queue.put(line) for line in self.proc.stdout],
                daemon=True,
            ).start()
            initialized = self.rpc(
                "initialize",
                {
                    "protocolVersion": "2025-03-26",
                    "clientInfo": {"name": name, "version": "1"},
                },
            )
            assert "error" not in initialized, initialized

        def rpc(self, method, params={}):
            self.counter += 1
            self.proc.stdin.write(
                compact(
                    {
                        "jsonrpc": "2.0",
                        "id": self.counter,
                        "method": method,
                        "params": params,
                    }
                )
                + "\n"
            )
            self.proc.stdin.flush()
            response = json.loads(self.queue.get(timeout=95))
            assert response["id"] == self.counter, response
            return response

        def tool(self, name, args={}, error=None):
            response = self.rpc("tools/call", {"name": name, "arguments": args})
            result = response.get("result", {})
            if error is not None:
                assert result.get("isError") is True, response
                text = result["content"][0]["text"]
                assert error in text, text
                return text
            assert "error" not in response and not result.get("isError"), response
            return result["structuredContent"]

        def close(self):
            if self.proc.poll() is None:
                self.proc.stdin.close()
                try:
                    self.proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
                    raise
            assert self.proc.returncode == (-9 if self.killed else 0), self.proc.stderr.read()

        def kill(self):
            self.killed = True
            self.proc.kill()
            self.proc.wait(timeout=10)

    def approve(bridge, approved=scopes, operation="approve"):
        status = bridge.tool("get_connection_status")
        ident = status["connection"]["id"]
        pending = native({"action": "plugin-requests"})["value"]
        preview = next(p for p in pending if p["client"]["id"] == ident)
        preview = native(
            {
                "action": "plugin-authorization",
                "operation": "preview",
                "input": {"requestId": preview["requestId"]},
            }
        )["value"]
        assert (
            preview["account"]["id"] == active_user
            and preview["serviceOrigin"] == origin
        ), preview
        assert preview["scopes"] == requested_scopes, preview["scopes"]
        assert "secret" not in compact(preview)
        result = native(
            {
                "action": "plugin-authorization",
                "operation": operation,
                "input": {"requestId": preview["requestId"], "scopes": approved},
            }
        )["value"]
        assert result == (
            {"approved": True} if operation == "approve" else {"cancelled": True}
        ), result
        assert native(
            {
                "action": "plugin-authorization",
                "operation": operation,
                "input": {"requestId": preview["requestId"]},
            },
        )["value"] is None
        return preview

    bridge = None

    def call(value, allow_error=False):
        if value["action"] != "plugin":
            return native(value, allow_error)
        response = bridge.rpc(
            "tools/call", {"name": value["tool"], "arguments": value["input"]}
        )["result"]
        if response.get("isError"):
            result = {"error": response["content"][0]["text"]}
            assert allow_error, result
            return result
        return {"value": response["structuredContent"]}

    if service_fixture:

        def seed(account):
            global active_user
            active_user = account["id"]
            session = {
                "user": {"id": account["id"], "email": account.get("email")},
                "access_token": account["accessToken"],
                "refresh_token": account["refreshToken"],
                "expires_at": int(time.time()) + 3600,
            }
            native(
                {
                    "action": "setup",
                    "url": origin,
                    "user": account["id"],
                    "projectId": pid,
                    "path": str(project),
                    "session": session,
                }
            )
            return session

        try:
            first, second = service_fixture["accounts"][:2]
            session = seed(first)
            native({"action": "plugin-start"})
            bridge = Bridge("Actual API read session")
            approve(bridge, ["orka.read"])
            assert bridge.tool("get_profile")["id"] == first["id"]
            assert any(p["id"] == pid for p in bridge.tool("list_projects")["items"])
            write = {
                "projectId": pid,
                "requestId": str(uuid.uuid4()),
                "title": "Desktop connector chain",
                "text": "Synthetic account-bound knowledge",
            }
            bridge.tool("create_memory", write, error="orka.write")
            feedback = {"category": "bug", "text": "Synthetic connector feedback"}
            bridge.tool("get-feedback", feedback, error="orka.feedback")
            writer = Bridge("Actual API write session")
            approve(writer, ["orka.read", "orka.write"])
            result = writer.tool("create_memory", write)
            assert result["status"] == "published", result
            assert writer.tool("create_memory", write) == result
            writer.tool("get-feedback", feedback, error="orka.feedback")
            native({"action": "plugin-stop"})
            writer.tool("get_profile", error="unavailable")
            native({"action": "plugin-start"})
            assert writer.tool("get_profile")["id"] == first["id"]
            native({"action": "plugin-refresh", "session": session})
            assert writer.tool("get_profile")["id"] == first["id"]
            seed(second)
            writer.tool("get_profile", error="Reconnect")
            second_bridge = Bridge("Actual API second account")
            approve(second_bridge, ["orka.read"])
            assert second_bridge.tool("get_profile")["id"] == second["id"]
            assert any(
                p["id"] == pid for p in second_bridge.tool("list_projects")["items"]
            )
            writer.tool("get_profile", error="Reconnect")
            seed(first)
            third = Bridge("Actual API first account again")
            approve(third, ["orka.read"])
            assert third.tool("get_profile")["id"] == first["id"]
            writer.tool("get_profile", error="Reconnect")
            second_bridge.tool("get_profile", error="Reconnect")
            native({"action": "plugin-sign-out"})
            third.tool("get_profile", error="Reconnect")
            print(
                json.dumps(
                    {
                        "result": "passed",
                        "chain": "thin stdio MCP → real desktop Unix broker → actual API → actual GoTrue",
                        "coverage": [
                            "native account identity",
                            "project permissions",
                            "read scope blocks write",
                            "idempotent published memory",
                            "same-account refresh and broker restart",
                            "A→B→A and old session isolation",
                            "signout",
                        ],
                    }
                )
            )
        finally:
            for child in bridges:
                child.close()
            proc.stdin.close()
            proc.wait(timeout=10)
            assert proc.returncode == 0, proc.stderr.read()
            server.shutdown()
            server.server_close()
        raise SystemExit(0)
    conn = None
    try:
        setup = {
            "action": "setup",
            "url": origin,
            "user": uid,
            "projectId": pid,
            "path": str(project),
            "session": {
                "user": {"id": uid, "email": "native-fixture@example.test"},
                "access_token": "native-fixture-token",
                "refresh_token": "unused-native-fixture",
                "expires_at": 4102444800,
            },
        }
        native(setup)
        location = native({"action": "plugin-start"})["value"]["directory"]
        assert (pathlib.Path(location).stat().st_mode & 0o777) == 0o700
        assert (
            (pathlib.Path(location) / "broker.sock").stat().st_mode & 0o777
        ) == 0o600

        config = home / ".config"
        cli_env = dict(
            HOME=str(home), PATH=os.defpath, XDG_CONFIG_HOME=str(config),
            XDG_DATA_HOME=str(home / ".local/share"),
            XDG_STATE_HOME=str(home / ".local/state"),
            XDG_CACHE_HOME=str(home / ".cache"),
        )
        if options.pi:
            pi_env = dict(
                env, HOME=str(home), PI_CODING_AGENT_DIR=str(home / ".pi" / "agent"),
            )
            repo = pathlib.Path(__file__).resolve().parents[1]
            archive = root / "orka.zip"
            subprocess.run(
                ["node", str(repo / "plugins/orka/scripts/package.mjs"), str(archive), str(BINARY)],
                check=True, timeout=30,
            )
            subprocess.run(
                ["unzip", "-q", str(archive), "-d", str(root)], check=True, timeout=30,
            )

            def pi(*args, input=None):
                result = subprocess.run(
                    [str(options.pi.absolute()), *args], cwd=project, env=pi_env,
                    input=input, text=True, capture_output=True, timeout=40,
                )
                assert result.returncode == 0, (args, result.stdout, result.stderr)
                return result.stdout

            pi("install", str(root / "orka"))
            output = pi(
                "--mode", "rpc", "--no-session",
                input=compact({"type": "get_commands"}) + "\n",
            )
            responses = [json.loads(line) for line in output.splitlines()]
            skills = {
                command["name"]
                for response in responses
                if response.get("command") == "get_commands" and response.get("success")
                for command in response["data"]["commands"]
                if command["source"] == "skill"
            }
            expected_skills = {
                f"skill:{path.parent.name}"
                for path in (root / "orka/skills").glob("*/SKILL.md")
            }
            assert expected_skills and expected_skills <= skills, (expected_skills, skills)
            pi(
                "mcp", "add", "orka", "--exposure", "direct", "--", str(BINARY), "--orka-plugin",
            )
            servers = json.loads(pi("mcp", "list", "--json"))
            assert "get_connection_status" in compact(servers), servers
            assert "list_projects" in compact(servers), servers
            print("Pi installed the Orka package and discovered the native bridge tools")

            # Orka's own install, update and removal, as Settings runs them,
            # with this CLI, which Orka finds first in the test home.
            launcher = home / ".local/bin/pi"
            launcher.parent.mkdir(parents=True, exist_ok=True)
            launcher.write_text(f"#!/bin/sh\nexec {shlex.quote(str(options.pi.absolute()))} \"$@\"\n")
            launcher.chmod(0o755)

            def pi_setup(operation):
                # The outer PATH, so that a Pi installed with npm finds `node`.
                result = subprocess.run(
                    [str(BINARY), "--orka-test"],
                    input=compact({"action": "pi-extension", "operation": operation}),
                    text=True, capture_output=True, timeout=120,
                    env={**env, **cli_env, "PATH": env.get("PATH", os.defpath)},
                )
                assert result.returncode == 0, (operation, result.stdout, result.stderr)
                return json.loads(result.stdout)

            def pi_servers():
                return json.loads((home / ".pi/agent/mcp.json").read_text())["mcpServers"]

            entry = pi_servers()["orka"]
            hosted = origin + "/mcp/hosted"
            sidecar = home / ".pi/agent/extensions/orka/orka-hook.json"
            remote = {"url": hosted, "exposure": "direct"}
            # The service offers Hosted MCP for Pi: Install moves the local
            # bridge above, which runs this Orka, to the remote server.
            hosted_assistants = ["pi"]
            status = pi_setup("install")
            assert (status["status"], status.get("transport")) == ("installed", "hosted"), status
            assert pi_servers()["orka"] == remote, pi_servers()
            assert json.loads(sidecar.read_text())["url"] == hosted
            assert pi_setup("status")["status"] == "up_to_date"
            # Settings says how Pi connects only while its `orka` server is
            # Orka's, so not once the person deletes it.
            pi_json = home / ".pi/agent/mcp.json"
            kept = pi_json.read_text()
            pi_json.write_text(json.dumps({**json.loads(kept), "mcpServers": {}}))
            status = pi_setup("status")
            assert status["status"] == "up_to_date" and "transport" not in status, status
            pi_json.write_text(kept)
            assert pi_setup("status").get("transport") == "hosted"
            # Another server at the same URL, then the service stops offering it.
            pi("mcp", "add", "thencee", "--url", hosted)
            thencee = pi_servers()["thencee"]
            hosted_assistants = ["codex"]
            status = pi_setup("update")
            moved = (status["status"], status.get("transport"), status.get("transportChanged"))
            assert moved == ("updated", "local", True), status
            assert pi_servers() == {"orka": entry, "thencee": thencee}, pi_servers()
            assert "url" not in json.loads(sidecar.read_text())
            # It offers it again, but `thencee` already reaches it.
            hosted_assistants = ["pi"]
            status = pi_setup("update")
            assert status["status"] == "error" and "“thencee”" in status["message"], status
            assert pi_servers() == {"orka": entry, "thencee": thencee}, pi_servers()
            # Without `thencee`, Orka moves Pi, and Remove takes away only its
            # own remote server.
            pi("mcp", "remove", "thencee")
            status = pi_setup("update")
            moved = (status["status"], status.get("transport"), status.get("transportChanged"))
            assert moved == ("updated", "hosted", True), status
            assert pi_servers() == {"orka": remote}, pi_servers()
            status = pi_setup("remove")
            assert status["status"] == "not_installed" and status["connectorRemoved"], status
            assert pi_servers() == {}, pi_servers()
            # With no record of its setup, Install stops at a remote `orka`
            # server other than the service's and changes nothing.
            pi("mcp", "add", "orka", "--exposure", "direct", "--url", origin + "/mcp/other")
            left = (home / ".pi/agent/mcp.json").read_text()
            status = pi_setup("install")
            assert status["status"] == "install_error" and "“orka”" in status["message"], status
            assert (home / ".pi/agent/mcp.json").read_text() == left
            assert not sidecar.exists()
            hosted_assistants = None
            print("Orka moved Pi between Hosted MCP and the native bridge with its CLI")

        # OpenCode and Antigravity list servers without starting them, so check the
        # exact registered command. The bridge itself is exercised below.
        bridge = [str(BINARY), "--orka-plugin"]
        if options.opencode:
            result = subprocess.run(
                [str(options.opencode.absolute()), "mcp", "add", "--global", "orka", "--", *bridge],
                cwd=project, text=True, capture_output=True, timeout=60,
                env=cli_env,
            )
            assert result.returncode == 0, (result.stdout, result.stderr)
            registered = json.loads((config / "opencode/opencode.json").read_text())
            entry = registered["mcp"]["servers"]["orka"]
            assert entry == {"type": "local", "command": bridge}, registered
            print("OpenCode registered the native bridge")

            # Orka's own install and update, as Settings runs them, with this CLI.
            def opencode_setup(operation):
                result = subprocess.run(
                    [str(BINARY), "--orka-test"],
                    input=compact({"action": "opencode-plugin", "operation": operation}),
                    text=True, capture_output=True, timeout=120,
                    env=dict(env, **cli_env, ORKA_TEST_OPENCODE=str(options.opencode.absolute())),
                )
                assert result.returncode == 0, (operation, result.stdout, result.stderr)
                return json.loads(result.stdout)

            def opencode_servers():
                return json.loads((config / "opencode/opencode.json").read_text())["mcp"]["servers"]

            hosted = origin + "/mcp/hosted"
            sidecar = config / "opencode/plugins/orka/orka-hook.json"
            remote = {"type": "remote", "url": hosted}
            # The service offers Hosted MCP for OpenCode: Install moves the local
            # bridge above, which runs this Orka, to the remote server.
            hosted_assistants = ["opencode"]
            status = opencode_setup("install")
            assert (status["status"], status.get("transport")) == ("installed", "hosted"), status
            assert opencode_servers()["orka"] == remote, opencode_servers()
            assert json.loads(sidecar.read_text())["url"] == hosted
            assert opencode_setup("status")["status"] == "up_to_date"
            # Settings says how OpenCode connects only while its `orka` server is
            # Orka's, so not once the person deletes it.
            opencode_json = config / "opencode/opencode.json"
            opencode_json.write_text(json.dumps({"mcp": {"servers": {}}}))
            status = opencode_setup("status")
            assert status["status"] == "up_to_date" and "transport" not in status, status
            opencode_json.write_text(json.dumps({"mcp": {"servers": {"orka": remote}}}))
            assert opencode_setup("status").get("transport") == "hosted"
            # Another server at the same URL, then the service stops offering it.
            result = subprocess.run(
                [str(options.opencode.absolute()), "mcp", "add", "--global", "thencee", "--url", hosted],
                cwd=project, text=True, capture_output=True, timeout=60, env=cli_env,
            )
            assert result.returncode == 0, (result.stdout, result.stderr)
            hosted_assistants = ["codex"]
            status = opencode_setup("update")
            moved = (status["status"], status.get("transport"), status.get("transportChanged"))
            assert moved == ("updated", "local", True), status
            assert opencode_servers() == {"orka": entry, "thencee": remote}, opencode_servers()
            assert "url" not in json.loads(sidecar.read_text())
            # It offers it again, but `thencee` already reaches it.
            hosted_assistants = ["opencode"]
            status = opencode_setup("update")
            assert status["status"] == "error" and "“thencee”" in status["message"], status
            assert opencode_servers() == {"orka": entry, "thencee": remote}, opencode_servers()
            # Without `thencee`, Orka moves it. After Remove, which OpenCode can't
            # take the server away for, Orka has no record of adding it, so an
            # install for a service that no longer offers it stops there.
            opencode_json.write_text(json.dumps({"mcp": {"servers": {"orka": entry}}}))
            status = opencode_setup("update")
            assert (status["status"], status.get("transportChanged")) == ("updated", True), status
            assert opencode_setup("remove")["status"] == "not_installed"
            hosted_assistants = ["codex"]
            left = opencode_json.read_text()
            status = opencode_setup("install")
            assert status["status"] == "install_error" and "“orka”" in status["message"], status
            assert opencode_json.read_text() == left and json.loads(left)["mcp"]["servers"]["orka"] == remote
            assert not sidecar.exists()
            hosted_assistants = None
            print("Orka moved OpenCode between Hosted MCP and the native bridge with its CLI")
        if options.agy:
            def agy(*args):
                result = subprocess.run(
                    [str(options.agy.absolute()), *args],
                    cwd=project, text=True, capture_output=True, timeout=60, env=cli_env,
                )
                assert result.returncode == 0, (args, result.stdout, result.stderr)
                return result.stdout

            agy("mcp", "add", "orka", *bridge)
            global_config = home / ".gemini/config/mcp_config.json"
            registered = json.loads(global_config.read_text())
            entry = registered["mcpServers"]["orka"]
            assert [entry["command"], *entry["args"]] == bridge, registered
            print("Antigravity registered the native bridge")

            # Orka's own install, update and removal, as Settings runs them,
            # with this CLI, which Orka finds first in the test home.
            launcher = home / ".local/bin/agy"
            launcher.parent.mkdir(parents=True, exist_ok=True)
            launcher.write_text(f"#!/bin/sh\nexec {shlex.quote(str(options.agy.absolute()))} \"$@\"\n")
            launcher.chmod(0o755)

            def antigravity_setup(operation):
                return native({"action": "antigravity-plugin", "operation": operation})["value"]

            def plugin_servers():
                return json.loads((plugin / "mcp_config.json").read_text())["mcpServers"]

            plugin = home / ".gemini/config/plugins/orka"
            sidecar = plugin / "orka-hook.json"
            hosted = origin + "/mcp/hosted"
            # The service offers Hosted MCP for Antigravity: Install gives the
            # plugin the remote server, and `agy mcp remove` takes away the
            # global bridge above, which runs this Orka.
            hosted_assistants = ["antigravity"]
            status = antigravity_setup("install")
            assert (status["status"], status.get("transport")) == ("installed", "hosted"), status
            assert plugin_servers() == {"orka": {"serverUrl": hosted}}, plugin_servers()
            assert json.loads(global_config.read_text())["mcpServers"] == {}
            assert json.loads(sidecar.read_text())["url"] == hosted
            assert antigravity_setup("status")["status"] == "up_to_date"
            # So Antigravity loads one Orka server, the plugin's.
            [listed] = json.loads(agy("plugin", "list", "--json"))
            assert (listed["name"], listed["enabled"], listed["mcpServers"]) == ("orka", True, ["orka"]), listed
            # Another server at the same URL, then the service stops offering
            # it: the plugin runs this Orka again.
            agy("mcp", "add", "thencee", hosted)
            hosted_assistants = ["codex"]
            status = antigravity_setup("update")
            moved = (status["status"], status.get("transport"), status.get("transportChanged"))
            assert moved == ("updated", "local", True), status
            local = plugin_servers()["orka"]
            assert [local["command"], *local["args"]] == bridge, local
            assert "url" not in json.loads(sidecar.read_text())
            # It offers it again, but `thencee` already reaches it.
            hosted_assistants = ["antigravity"]
            status = antigravity_setup("update")
            assert status["status"] == "error" and "“thencee”" in status["message"], status
            assert plugin_servers() == {"orka": local}, plugin_servers()
            # Without `thencee`, Orka moves it, and Remove takes the plugin away.
            agy("mcp", "remove", "thencee")
            status = antigravity_setup("update")
            moved = (status["status"], status.get("transport"), status.get("transportChanged"))
            assert moved == ("updated", "hosted", True), status
            assert plugin_servers() == {"orka": {"serverUrl": hosted}}, plugin_servers()
            status = antigravity_setup("remove")
            assert status["status"] == "not_installed" and status["connectorRemoved"], status
            assert not plugin.exists()
            hosted_assistants = None
            print("Orka moved Antigravity between Hosted MCP and the native bridge with its CLI")

        def ipc(value=None, raw=None):
            with socket.socket(socket.AF_UNIX) as channel:
                channel.settimeout(5)
                channel.connect(str(pathlib.Path(location) / "broker.sock"))
                data = compact(value).encode() if raw is None else raw
                channel.sendall(struct.pack(">I", len(data)) + data)
                length = struct.unpack(">I", channel.recv(4))[0]
                return json.loads(channel.recv(length))

        assert "error" in ipc(raw=b"not json")
        assert "error" in ipc(
            {
                "version": 1,
                "sessionId": str(uuid.uuid4()),
                "secret": "a" * 64,
                "operation": "call",
                "name": "get_profile",
                "arguments": {},
            }
        )
        assert "error" in ipc(
            {
                "version": 1,
                "sessionId": str(uuid.uuid4()),
                "secret": "a" * 64,
                "operation": "approve",
            }
        )
        worker = Bridge("Concurrent assistant")
        sibling = Bridge("Concurrent assistant")
        connection = worker.tool("get_connection_status")["connection"]["id"]
        assert sibling.tool("get_connection_status")["connection"]["id"] == connection, "helpers of one assistant must share one logical connection"
        pending = native({"action": "plugin-requests"})["value"]
        assert len(pending) == 1, pending
        approve(worker, ["orka.read"])
        assert sibling.tool("get_profile")["accountId"] == uid
        scope_error = sibling.tool("retry_sync", {"projectId": pid}, error="orka.write")
        assert "revoke its access" in scope_error, scope_error
        joined = Bridge("Concurrent assistant")
        assert joined.tool("get_profile")["accountId"] == uid
        status = native({"action": "plugin-status"})["value"]
        assert len(status["connections"]) == 1 and status["connections"][0]["sessionCount"] == 3, status
        worker.close()
        assert sibling.tool("get_profile")["accountId"] == uid

        independent = Bridge("Concurrent assistant", separate_parent=True)
        assert independent.tool("get_connection_status")["connection"]["id"] != connection
        independent.tool("get_profile", error="Approve")
        independent.close()
        fake_id, fake_secret = str(uuid.uuid4()), "f" * 64
        fake = {"version": 1, "sessionId": fake_id, "secret": fake_secret, "operation": "initialize", "clientName": "Concurrent assistant", "parentPid": os.getpid()}
        assert ipc(fake)["value"]["state"] == "pending"
        assert len(native({"action": "plugin-requests"})["value"]) == 1
        assert "value" in ipc(dict(fake, operation="close"))

        native({"action": "plugin-authorization", "operation": "revoke", "input": {"connectionId": connection}})
        sibling.tool("get_profile", error="Reconnect")
        joined.tool("get_profile", error="Reconnect")
        replacement = Bridge("Concurrent assistant")
        replacement.tool("get_profile", error="Approve")
        approve(replacement, ["orka.read", "orka.write"])
        replacement.tool("create_memory", {"projectId": pid, "requestId": str(uuid.uuid4()), "title": "Changed connector access", "text": "Synthetic scoped content"})
        sibling.tool("get_profile", error="Reconnect")
        replacement.close()
        mixed = native({"action": "plugin-status"})["value"]
        assert mixed["state"] == "reconnect_required" and mixed["reconnectRequired"] is True and "Reconnect" in mixed["reason"], mixed
        sibling.kill()
        joined.kill()
        status = native({"action": "plugin-status"})["value"]
        assert len(status["connections"]) == 1 and status["connections"][0]["state"] == "idle" and status["state"] == "not_linked", status
        assert status["reconnectRequired"] is False and "No active" in status["reason"], status
        resumed = Bridge("Concurrent assistant")
        assert resumed.tool("get_profile")["accountId"] == uid
        assert native({"action": "plugin-requests"})["value"] == []
        connection = resumed.tool("get_connection_status")["connection"]["id"]
        resumed.close()
        native({"action": "plugin-authorization", "operation": "revoke", "input": {"connectionId": connection}})
        assert native({"action": "plugin-status"})["value"]["connections"] == []

        orphan = Bridge("Abruptly exited assistant")
        approve(orphan)
        connection = orphan.tool("get_connection_status")["connection"]["id"]
        orphan.kill()
        status = native({"action": "plugin-status"})["value"]
        assert status["connections"][0]["state"] == "idle" and status["state"] == "not_linked", status
        assert native({"action": "plugin-requests"})["value"] == []
        native({"action": "plugin-authorization", "operation": "revoke", "input": {"connectionId": connection}})

        parent = Bridge("Exited assistant parent", separate_parent=True)
        approve(parent)
        helper_pid = int(subprocess.check_output(["pgrep", "-P", str(parent.proc.pid)], text=True).strip())
        try:
            parent.kill()
            parent.tool("get_profile", error="Reconnect")
            assert native({"action": "plugin-status"})["value"]["connections"] == []
        finally:
            parent.proc.stdin.close()
            try:
                os.kill(helper_pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        print("same-assistant concurrent/sequential consent, independent/spoofed parents, least scopes, grouped revoke, helper and parent exit cleanup passed")

        bridge = Bridge()
        listed = bridge.rpc("tools/list")
        assert "error" not in listed, listed
        catalog = listed["result"]["tools"]
        assert len(catalog) == len({t["name"] for t in catalog}) == TOOL_COUNT
        assert all(
            "connectionProof" not in compact(t)
            and "accountId" not in t["inputSchema"]["properties"]
            for t in catalog
        )
        [feedback_tool] = [tool for tool in catalog if "feedback" in tool["name"]]
        assert feedback_tool["name"] == "get-feedback"
        assert set(feedback_tool["inputSchema"]["properties"]) == {"category", "text", "tool", "context", "requestId"}
        assert feedback_tool["inputSchema"]["required"] == ["category", "text"]
        assert feedback_tool["annotations"] == {
            "title": "Send Orka feedback", "readOnlyHint": False, "destructiveHint": False,
            "idempotentHint": False, "openWorldHint": False,
        }
        before = len(requests)
        bridge.tool("get_profile", error="Approve")
        assert len(requests) == before
        cancelled = Bridge("Denied session")
        approve(cancelled, operation="cancel")
        cancelled.tool("get_profile", error="denied")
        readonly = Bridge("Read-only session")
        approve(readonly, ["orka.read"])
        assert readonly.tool("get_profile")["accountId"] == uid
        before = len(requests)
        readonly.tool("retry_sync", {"projectId": pid}, error="orka.write")
        feedback = {"category": "bug", "text": "Synthetic connector feedback"}
        readonly.tool("get-feedback", feedback, error="orka.feedback")
        readonly.tool("list_inbox_messages", error="orka.inbox")
        open_session = {
            "projectId": pid,
            "resourceId": str(uuid.uuid4()),
            "tool": "codex",
        }
        readonly.tool("open_session", open_session, error="orka.open_session")
        readonly.tool(
            "update_permissions",
            {
                "projectId": pid,
                "requestId": str(uuid.uuid4()),
                "expectedPolicyRevision": 0,
                "action": "policy",
            },
            error="orka.manage",
        )
        assert len(requests) == before
        writer_without_launch = Bridge("Write access only")
        approve(writer_without_launch, ["orka.read", "orka.write"])
        writer_without_launch.tool("open_session", open_session, error="orka.open_session")
        writer_without_launch.tool("get-feedback", feedback, error="orka.feedback")
        writer_without_launch.close()
        approve(bridge)
        for reported_client in ["Codex", "Claude Code"]:
            sender = Bridge(reported_client)
            assert approve(sender, ["orka.read", "orka.feedback"])["verified"] is False
            before = len(requests)
            sender.tool(
                "get-feedback", dict(feedback, client=reported_client), error="Unknown tool argument: client",
            )
            assert len(requests) == before
            feedback_capability = 0
            sender.tool("get-feedback", feedback, error="updated Orka Cloud service")
            feedback_capability = 1
            feedback_with_context = dict(feedback, context="Synthetic agent session")
            assert sender.tool("get-feedback", feedback_with_context) == {
                "message": FEEDBACK_MESSAGE, "feedbackId": FEEDBACK_ID,
            }
            assert [body for _, path, body in requests[before:] if path == "/v2/connector/tools"] == [
                {"name": "get-feedback", "arguments": feedback_with_context},
            ]
            sender.close()
        draft = {"id": str(uuid.uuid4()), "title": "Review build", "body": "Check the fixture."}
        inbox_reader = Bridge("Inbox reader")
        approve(inbox_reader, ["orka.read", "orka.inbox"])
        old_list = inbox_reader.tool("list_inbox_messages")
        assert old_list["items"] == [] and {"detailsSupported", "threadsSupported"}.isdisjoint(old_list)
        before = len(requests)
        inbox_reader.tool("send_inbox_message", dict(draft, audience="private"), error="orka.write")
        assert len(requests) == before
        private = bridge.tool("send_inbox_message", dict(draft, audience="private"))
        assert {"author", "metadata", "sourceAgent"}.isdisjoint(private)
        assert "assignableAgents" not in inbox_reader.tool("read_inbox_message", {"id": private["id"]})
        inbox_reader.tool("list_inbox_replies", {"messageId": private["id"]}, error="404")
        inbox_details_supported = True
        inbox_threads_supported = True
        inbox_messages[private["id"]].update(replyCount=0, lastActivityAt=private["createdAt"])
        authored = dict(draft, id=str(uuid.uuid4()), audience="team", projectId=pid, author="Release assistant")
        before = len(requests)
        bridge.tool("send_inbox_message", dict(authored, metadata=[]), error="Invalid tool argument: metadata")
        assert len(requests) == before
        metadata = {"repositoryName": "sample", "review": {"files": ["README.md"], "draft": True}}
        team = bridge.tool("send_inbox_message", dict(authored, metadata=metadata, sourceAgent="release-bot"))
        assert private["projectId"] is None and team["projectId"] == pid
        assert team["author"] == "Release assistant" and team["authorName"] == "Fixture member"
        assert team["sourceAgent"] == "release-bot"
        assert "sourceAgentFromConnection" not in team
        assert team["metadata"] == dict(metadata, projectId=pid, projectName="Native fixture")
        messages = inbox_reader.tool("list_inbox_messages", {"status": "open"})
        assert messages["detailsSupported"] is True and messages["threadsSupported"] is True
        assert [item["id"] for item in messages["items"]] == [private["id"], team["id"]]
        assert all("body" not in item and "metadata" not in item for item in messages["items"])
        assert messages["items"][1]["author"] == "Release assistant"
        read = inbox_reader.tool("read_inbox_message", {"id": team["id"]})
        assert read["body"] == draft["body"] and read["metadata"] == team["metadata"]
        assert read["sourceAgent"] == team["sourceAgent"]
        claimed = bridge.tool("update_inbox_message", {
            "id": team["id"], "action": "claim", "expectedRevision": team["revision"],
        })
        assert claimed["status"] == "claimed" and claimed["revision"] == 2
        inbox_assignment_supported = True
        handoff = bridge.tool("read_inbox_message", {"id": private["id"]})
        assert handoff["assignableAgents"] == [inbox_target]
        assert "assignableAgents" not in inbox_reader.tool("read_inbox_message", {"id": private["id"]})
        selection = {"id": handoff["id"], "action": "assign", "expectedRevision": handoff["revision"]}
        before = len(requests)
        bridge.tool("update_inbox_message", selection, error="agentConnectionId")
        bridge.tool("update_inbox_message", dict(selection, agentConnectionId="not-a-uuid"), error="agentConnectionId")
        selected = dict(selection, agentConnectionId=inbox_target["id"])
        inbox_reader.tool("update_inbox_message", selected, error="orka.write")
        assert len(requests) == before
        bridge.tool("update_inbox_message", dict(selected, agentConnectionId=str(uuid.uuid4())), error="404")
        assigned = bridge.tool("update_inbox_message", selected)
        assert assigned["status"] == "claimed" and assigned["revision"] == 2
        assert assigned["assignedAgentName"] == "Claude" and assigned["claimedByYou"] is False
        assert assigned["authorName"] == private["authorName"]
        assert bridge.tool("read_inbox_message", {"id": assigned["id"]}) == assigned
        assigned_rows = inbox_reader.tool("list_inbox_messages", {"status": "claimed"})["items"]
        by_id = {row["id"]: row for row in assigned_rows}
        assert by_id[assigned["id"]]["assignedAgentName"] == "Claude"
        assert by_id[assigned["id"]]["claimedByYou"] is False
        assert by_id[claimed["id"]]["claimedByYou"] is True
        for action in ["claim", "release", "complete"]:
            bridge.tool("update_inbox_message", {"id": assigned["id"], "action": action, "expectedRevision": assigned["revision"]}, error="409")
        thread = {"messageId": team["id"]}
        draft_reply = dict(thread, id=str(uuid.uuid4()), body="The build is ready.", sourceAgent="release-bot")
        before = len(requests)
        readonly.tool("list_inbox_replies", thread, error="orka.inbox")
        inbox_reader.tool("reply_to_inbox_message", draft_reply, error="orka.write")
        assert len(requests) == before
        assert inbox_reader.tool("list_inbox_replies", thread) == {"items": [], "nextCursor": None}
        first_reply = bridge.tool("reply_to_inbox_message", draft_reply)
        assert first_reply["messageId"] == team["id"] and first_reply["authorName"] == "Fixture member"
        assert first_reply["sourceAgent"] == "release-bot"
        assert bridge.tool("reply_to_inbox_message", draft_reply) == first_reply
        second_reply = bridge.tool(
            "reply_to_inbox_message", dict(draft_reply, id=str(uuid.uuid4()), body="Checks passed.")
        )
        latest = inbox_reader.tool("list_inbox_replies", thread)
        assert latest["items"] == [second_reply]
        older = inbox_reader.tool("list_inbox_replies", dict(thread, cursor=latest["nextCursor"]))
        assert older == {"items": [first_reply], "nextCursor": None}
        newest_thread = inbox_reader.tool("list_inbox_messages")["items"][0]
        assert newest_thread["id"] == team["id"] and newest_thread["replyCount"] == 2
        assert newest_thread["lastActivityAt"] == second_reply["createdAt"] and newest_thread["revision"] == 2
        inbox_reader.close()
        bridge.tool("open_session", open_session, error="Resource unavailable")
        assert bridge.tool("get_profile")["accountId"] == uid
        assert bridge.tool("list_projects")["items"][0]["id"] == pid
        bridge.tool("list_skills", {"projectId": pid})
        handoff_schema = next(
            tool["inputSchema"] for tool in readonly.rpc("tools/list")["result"]["tools"]
            if tool["name"] == "prepare_claude_handoff"
        )
        assert handoff_schema["properties"]["decisionSourceId"]["format"] == "uuid"
        assert "decisionSourceId" not in handoff_schema["required"]

        def handoff_calls(start):
            return [payload for _, path, payload in requests[start:] if path == "/v2/connector/tools"]

        original = {
            "projectId": pid, "goal": "Resume ingestion",
            "sessionIds": [], "resourceIds": [selected_memory],
        }
        start = len(requests)
        original_handoff = readonly.tool("prepare_claude_handoff", original)
        assert handoff_calls(start) == [{"name": "prepare_claude_handoff", "arguments": original}]
        scoped = dict(original, decisionSourceId=decision_source, decisionScope="ingestion/jobs")
        start = len(requests)
        result = readonly.tool("prepare_claude_handoff", scoped)
        calls = handoff_calls(start)
        assert [c["name"] for c in calls] == [
            "get_project_context", "get_project_context", "prepare_claude_handoff",
            "get_project_context", "get_project_context",
        ], calls
        assert calls[0]["arguments"]["scope"] == "ingestion/jobs"
        assert calls[2]["arguments"]["resourceIds"] == [root_decision, folder_decision, selected_memory]
        assert [source["id"] for source in result["sources"]] == [root_decision, folder_decision, selected_memory]
        assert "worker pool" in result["markdown"]

        start = len(requests)
        result = readonly.tool("prepare_claude_handoff", dict(original, decisionSourceId=decision_source))
        assert [source["id"] for source in result["sources"]] == [root_decision, selected_memory]
        assert handoff_calls(start)[0]["arguments"]["scope"] == ""

        for mode, expected in [
            ("context_unavailable", ["get_project_context", "prepare_claude_handoff"]),
            ("decision_revoked", ["get_project_context", "get_project_context", "prepare_claude_handoff", "prepare_claude_handoff"]),
            ("decision_changed", ["get_project_context", "get_project_context", "prepare_claude_handoff", "prepare_claude_handoff"]),
            ("decision_superseded", [
                "get_project_context", "get_project_context", "prepare_claude_handoff",
                "get_project_context", "prepare_claude_handoff",
            ]),
        ]:
            handoff_mode = mode
            start = len(requests)
            assert readonly.tool("prepare_claude_handoff", scoped) == original_handoff
            calls = handoff_calls(start)
            assert [c["name"] for c in calls] == expected, calls
            assert calls[-1]["arguments"] == original

        handoff_mode = "context_forbidden"
        start = len(requests)
        readonly.tool("prepare_claude_handoff", scoped, error="Project access denied")
        assert [c["name"] for c in handoff_calls(start)] == ["get_project_context"]
        handoff_mode = "available"
        start = len(requests)
        readonly.tool(
            "prepare_claude_handoff", dict(original, decisionScope="ingestion"),
            error="Choose a repository",
        )
        readonly.tool(
            "prepare_claude_handoff", dict(scoped, decisionScope="../other"),
            error="Unsafe relative path",
        )
        readonly.tool(
            "prepare_claude_handoff", dict(scoped, decisionScope="ingestion/."),
            error="Use a repository-relative decision scope",
        )
        assert handoff_calls(start) == []

        start = len(requests)
        capacity = dict(scoped, resourceIds=[str(uuid.uuid4()) for _ in range(10)])
        result = readonly.tool("prepare_claude_handoff", capacity)
        assert [source["id"] for source in result["sources"]] == capacity["resourceIds"]
        assert [c["name"] for c in handoff_calls(start)] == ["prepare_claude_handoff"]
        print("connector handoff decision lookup, source scope, provenance and fallback passed")

        bridge.tool("list_local_skills", {"projectId": pid})
        bridge.tool("list_local_resources", {"projectId": pid, "kind": "memory"})
        bridge.tool(
            "create_memory",
            {
                "projectId": pid,
                "requestId": str(uuid.uuid4()),
                "title": "Fixture",
                "text": "Synthetic knowledge",
            },
        )
        large = bridge.tool(
            "review_request", {"projectId": pid, "requestId": str(uuid.uuid4())}
        )
        assert (
            sum(len(base64.b64decode(file["contentBase64"])) for file in large["files"])
            == 4_000_000
        )
        bridge.tool(
            "update_permissions",
            {
                "projectId": pid,
                "requestId": str(uuid.uuid4()),
                "expectedPolicyRevision": 0,
                "action": "policy",
            },
        )
        native({"action": "plugin-stop"})
        bridge.tool("get_profile", error="unavailable")
        assert not (pathlib.Path(location) / "broker.sock").exists()
        native({"action": "plugin-start"})
        assert bridge.tool("get_profile")["accountId"] == uid
        native({"action": "plugin-refresh", "session": setup["session"]})
        assert bridge.tool("get_profile")["accountId"] == uid
        account_db = None
        for candidate in home.rglob("sync.sqlite"):
            check = sqlite3.connect(candidate)
            exists = check.execute(
                "SELECT count(*) FROM projects WHERE id=?", (pid,)
            ).fetchone()[0]
            check.close()
            if exists:
                account_db = candidate
        assert account_db
        conn = sqlite3.connect(account_db)
        file = blob(b"Original pending knowledge\n", "content.md")
        resource = {
            "resourceId": rid,
            "kind": "memory",
            "source": "shared",
            "logicalPath": "instructions/PLUGIN-RETRY.md",
            "title": "Retry fixture",
            "files": [file],
            "deleted": False,
        }
        change = {
            "version": 2,
            "id": changeid,
            "projectId": pid,
            "deviceId": deviceid,
            "baseRevision": 0,
            "resource": resource,
        }
        original = compact(change)
        conn.execute(
            "INSERT INTO outbox VALUES(?,?,?,?,?)",
            (
                changeid,
                pid,
                "/v2/sync/push",
                original,
                "503: fixture transient failure",
            ),
        )
        conn.commit()
        blob_dir = home / "orka" / "blobs"
        blob_dir.mkdir(exist_ok=True)
        (blob_dir / file["hash"]).write_bytes(blobs[file["hash"]])
        binding = {"projectId": pid}
        response = call({"action": "plugin", "tool": "retry_sync", "input": binding})[
            "value"
        ]
        assert response["status"] == "completed", response
        assert response["after"]["queuedCount"] == 0, response
        assert (
            project / "PLUGIN-RETRY.md"
        ).read_bytes() == b"Original pending knowledge\n"
        sent = [body for method, path, body in requests if path == "/v2/sync/push"]
        assert len(sent) == 1 and compact(sent[0]) == original
        assert conn.execute("SELECT count(*) FROM outbox").fetchone()[0] == 0
        assert (
            conn.execute(
                "SELECT value FROM meta WHERE key='syncHandledRequest'"
            ).fetchone()
            is None
        )
        files = [
            blob(
                b"---\nname: installed-example\ndescription: Native fixture\n---\nComplete skill.\n",
                "SKILL.md",
            ),
            blob(b"#!/bin/sh\nexit 0\n", "scripts/run.sh", True),
        ]
        skill = {
            "resourceId": str(uuid.uuid4()),
            "projectId": pid,
            "kind": "skill",
            "source": "shared",
            "logicalPath": "installed-example",
            "title": "Install fixture",
            "files": files,
            "revision": 3,
            "deleted": False,
        }
        expected = hashlib.sha256(compact(files).encode()).hexdigest()
        install = dict(
            binding,
            skillId=skill["resourceId"],
            origin="shared",
            target="project",
            snapshotHash=expected,
            expectedRevision=3,
        )
        installed = call(
            {"action": "plugin", "tool": "install_skill", "input": install}
        )["value"]
        assert installed["status"] == "installed", installed
        for folder in [
            ".agents/skills/installed-example",
            ".claude/skills/installed-example",
        ]:
            directory = project / folder
            for file in files:
                target = directory / file["path"]
                assert target.read_bytes() == blobs[file["hash"]]
                assert bool(target.stat().st_mode & 0o111) == file["executable"]
        before_downloads = len(
            [
                1
                for method, path, _ in requests
                if method == "GET" and path.startswith("/v2/blobs/")
            ]
        )
        for mode in ["deny", "stale"]:
            installation_mode = mode
            denied = call(
                {"action": "plugin", "tool": "install_skill", "input": install},
                allow_error=True,
            )
            assert "error" in denied, denied
            assert ("403:" if mode == "deny" else "409:") in denied["error"], denied
        after_downloads = len(
            [
                1
                for method, path, _ in requests
                if method == "GET" and path.startswith("/v2/blobs/")
            ]
        )
        assert before_downloads == after_downloads
        assert (
            len(
                [
                    1
                    for _, path, body in requests
                    if path == "/v2/governance/action"
                    and body["action"] == "installation"
                ]
            )
            == 3
        )

        pending_bridge = Bridge("Pending before account switch")
        assert pending_bridge.tool("get_connection_status")["state"] == "pending"
        pending = native({"action": "plugin-requests"})["value"][0]
        other = dict(setup, user=str(uuid.uuid4()))
        other["session"] = dict(setup["session"], user={"id": other["user"]})
        active_user = other["user"]
        native(other)
        before = len(requests)
        bridge.tool("get_profile", error="Reconnect")
        assert len(requests) == before
        native(setup)
        active_user = uid
        assert native(
            {
                "action": "plugin-authorization",
                "operation": "approve",
                "input": {"requestId": pending["requestId"]},
            },
        )["value"] is None
        fresh = Bridge("Fresh approved session")
        approve(fresh)
        assert fresh.tool("get_profile")["accountId"] == uid
        bridge.tool("get_profile", error="Reconnect")
        pending_bridge.tool("get_profile", error="Reconnect")
        native({"action": "plugin-sign-out"})
        signedout = Bridge("Signed-out session")
        assert signedout.tool("get_connection_status")["state"] == "signed_out"
        signedout.tool("get_profile", error="Sign in")
        native(setup)
        signedout.tool("get_profile", error="Reconnect")
        after_signin = Bridge("Signed in again")
        approve(after_signin)
        assert after_signin.tool("get_profile")["accountId"] == uid
        alternate = dict(setup, url=origin + "/other")
        native(alternate)
        native(setup)
        after_signin.tool("get_profile", error="Reconnect")
        revoked = Bridge("Revoked session")
        approve(revoked)
        ident = revoked.tool("get_connection_status")["connection"]["id"]
        native(
            {
                "action": "plugin-authorization",
                "operation": "revoke",
                "input": {"connectionId": ident},
            }
        )
        revoked.tool("get_profile", error="Reconnect")
        native(setup)
        old_service = Bridge("Older API service")
        approve(old_service)
        desktop_connector_capability = 0
        old_service.tool("get_profile", error="Upgrade your Orka service")
        desktop_connector_capability = 1
        assert old_service.tool("get_profile")["accountId"] == uid
        state = (home / "orka/plugin-connection.json").read_text()
        assert "native-fixture-token" not in state and "access_token" not in state
        native({"action": "plugin-stop"})
        revoked.tool("get_profile", error="unavailable")
        time.sleep(0.3)
        assert not (pathlib.Path(location) / "broker.sock").exists()
        unavailable = Bridge("Unavailable desktop")
        listed = unavailable.rpc("tools/list")
        assert len(listed["result"]["tools"]) == TOOL_COUNT, listed
        assert unavailable.tool("get_connection_status")["state"] == "unavailable"
        assert not (pathlib.Path(location) / "broker.sock").exists()
        native({"action": "plugin-start"})
        deadline = time.monotonic() + 8
        while not native({"action": "plugin-requests"})["value"]:
            assert time.monotonic() < deadline, "startup registration did not recover"
            time.sleep(0.05)
        assert unavailable.tool("get_connection_status")["state"] == "pending"
        approve(unavailable)
        assert unavailable.tool("get_profile")["accountId"] == uid
        unavailable.close()
        with (home / "orka/workspace.lock").open("rb") as workspace_lock:
            fcntl.flock(workspace_lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            busy = Bridge("Busy desktop")
            assert len(busy.rpc("tools/list")["result"]["tools"]) == TOOL_COUNT
            assert busy.tool("get_connection_status")["state"] == "busy"
        deadline = time.monotonic() + 8
        while not native({"action": "plugin-requests"})["value"]:
            assert time.monotonic() < deadline, "background registration did not recover"
            time.sleep(0.05)
        assert busy.tool("get_connection_status")["state"] == "pending"
        busy.close()
        native({"action": "plugin-stop"})
        print(
            json.dumps(
                {
                    "result": "passed",
                    "transport": "real desktop-owned Unix broker + thin MCP stdio bridge; peer UID, private socket, bounded malformed input and unknown credential denial",
                    "consent": "pending, denial, exact preview replay, read/write/manage scopes, revocation and signed-out handling",
                    "isolation": "same-account refresh and broker restart retained; A→B→A, service roundtrip, signout and new session grants never revive old sessions",
                    "operations": "shared native JWT reads/writes plus exact queued retry/materialization and complete freshly-authorized skill installation",
                    "requests": len(requests),
                },
                indent=2,
            )
        )
    finally:
        if conn is not None:
            conn.close()
        for child in bridges:
            child.close()
        proc.stdin.close()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
        errors = proc.stderr.read()
        assert proc.returncode == 0, errors
        if errors:
            print(errors)
server.shutdown()
server.server_close()
