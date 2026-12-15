package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"
)

func TestHostedMCPCLIHandoffProtocolFixture(t *testing.T) {
	fixture := cliFixtureData(t)
	for name, value := range map[string]any{"cliHandoffRequest": fixture["handoffRequest"], "cliHandoffResponse": fixture["handoffResponse"]} {
		if _, err := ValidateContract(name, value); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
	}
	for _, request := range array(fixture["invalidHandoffRequests"]) {
		if _, err := ValidateContract("cliHandoffRequest", request); err == nil {
			t.Fatalf("accepted %v", request)
		}
	}
}

func TestHostedMCPCLIHandoff(t *testing.T) {
	testCLIHandoff(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIHandoff(t *testing.T) {
	testCLIHandoff(t, newCLIFixture(t, "self-hosted"))
}

func TestCLISessionCopy(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) {
			f := newCLIFixture(t, mode)
			meta := `{"type":"session_meta","payload":{"id":"` + newID() + `"}}`
			tools := `{"type":"response_item","payload":{"type":"function_call_output","output":"internal tool output"}}`
			secret := secretSamples()["api_key"]
			source := strings.Join([]string{
				meta,
				`{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>internal setup</environment_context>Read the parser tests"},{"type":"input_image","image_url":"internal attachment"}]}}`,
				tools,
				`{"type":"response_item","payload":{"type":"message","role":"assistant","channel":"analysis","content":[{"type":"output_text","text":"internal analysis"}]}}`,
				`{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"The parser tests are ready."}]}}`,
				`{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Use ` + secret + `"}]}}`,
			}, "\n") + "\n"
			legacy, revision := f.push(f.alice, f.project, "session", "session.jsonl", source)
			empty, _ := f.push(f.alice, f.project, "session", "session.jsonl", meta+"\n"+tools+"\n")
			large, _ := f.push(f.alice, f.project, "session", "session.jsonl", source)
			f.exec("update orka.resources set payload=jsonb_set(payload,'{files,0,size}','32000001') where project_id=$1 and id=$2", f.project, large)
			outside, _ := f.push(f.bob, f.otherProject, "session", "session.jsonl", source)

			access, connection := f.connect(f.alice, []string{"sessions", hostedMCPCLILogin}, []string{f.project}, false, false)
			cli := f.signIn(access)
			open := func(token string, input Object, status int) Object {
				t.Helper()
				rec := f.request(http.MethodPost, cliHandoffPath,
					map[string]string{"Authorization": "Bearer " + token, "Accept": cliSessionCopyType}, string(jsonBytes(input)))
				if rec.Code != status {
					t.Fatalf("session copy: status %d, want %d", rec.Code, status)
				}
				wantType := "application/json"
				if status == http.StatusOK {
					wantType = cliSessionCopyType
				}
				if got := rec.Header().Get("Content-Type"); got != wantType {
					t.Fatalf("session copy content type %q, want %q", got, wantType)
				}
				if rec.Header().Get("Cache-Control") != "no-store" {
					t.Fatal("session copy must not be cached")
				}
				answer, err := decode(rec.Body.Bytes())
				if err != nil {
					t.Fatal(err)
				}
				return object(answer)
			}
			input := func(project, id string) Object { return Object{"projectId": project, "sessionId": id} }
			check := func(got Object, id string, rev int64, turns []SessionMessage) {
				t.Helper()
				want := Object{"projectId": f.project, "sessionId": id, "revision": rev, "turns": turns}
				if Canonical(got) != Canonical(want) {
					t.Fatal("session projection changed readable turns or exposed other fields")
				}
			}
			check(open(cli, merge(input(f.project, legacy), Object{"expectedRevision": revision}), 200), legacy, revision, []SessionMessage{
				{Role: "user", Text: "Read the parser tests"},
				{Role: "assistant", Text: "The parser tests are ready."},
				{Role: "assistant", Text: handoffRedacted},
			})
			expectCLIError(t, open(cli, merge(input(f.project, legacy), Object{"expectedRevision": revision + 1}), 409), "sessionChanged")
			expectCLIError(t, open(cli, input(f.otherProject, outside), 403), "projectNotGranted")
			expectCLIError(t, open(cli, input(f.project, large), 413), "sessionTooLarge")
			expectCLIError(t, open(cli, merge(input(f.project, legacy), Object{"padding": strings.Repeat("x", 4096)}), 413), "requestTooLarge")
			if result := open(cli, input(f.project, empty), 422); result["code"] != "session_empty" {
				t.Fatalf("empty session copy: %v", result)
			}
			contextAccess, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
			expectCLIError(t, open(f.signIn(contextAccess), input(f.project, legacy), 403), "sessionsNotGranted")

			// Compact snapshots can contain separately consented tool records
			// and touched paths. The projection remains readable text only.
			f.api.Settings.teamCompactSessions = true
			device, compact, request := f.desktop(f.alice, "Fixture Mac"), newID(), newID()
			f.call(http.MethodPut, cloudSessionPreferencesPath, f.alice, Object{"includeToolCalls": true}, 200)
			staged := f.call(http.MethodPost, teamSessionBlobsPath, f.alice, Object{"projectId": f.project, "resourceId": compact,
				"requestId": request, "deviceId": device, "title": "Hidden session metadata", "content": Object{
					"format": cloudTranscriptFormat, "provider": "codex", "includeToolCalls": true, "files": []string{"docs/private-notes.md"},
					"turns": []Object{
						{"role": "assistant", "text": "", "tools": []Object{{"name": "fixture", "input": "internal input", "output": "internal output", "isError": false}}},
						{"role": "assistant", "text": "The compact conversation is ready."},
					},
				}}, 200)
			published := f.call(http.MethodPost, "/v2/sharing/selected", f.alice, Object{"version": 2, "id": request, "projectId": f.project,
				"deviceId": device, "baseRevision": 0, "resource": Object{"resourceId": compact, "kind": "session", "source": "codex", "logicalPath": "codex/" + compact,
					"title": "Hidden session metadata", "sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}, 200)
			check(open(cli, input(f.project, compact), 200), compact, eventRevision(published["receipt"]),
				[]SessionMessage{{Role: "assistant", Text: "The compact conversation is ready."}})
			f.exec("update orka.hosted_mcp_connections set revoked_at=now() where id=$1", connection)
			expectCLIError(t, open(cli, input(f.project, legacy), 401), "credentialInvalid")
		})
	}
}

func TestCLISessionCopyRechecksBlockedGrant(t *testing.T) {
	for _, change := range []struct {
		name, target, lock, update, code string
		status                           int
	}{
		{"project access", "project", "select pg_backend_pid() from orka.projects where id=$1 for update",
			"update orka.hosted_mcp_project_access set enabled=false where project_id=$1", "not_granted", 403},
		{"membership", "project", "select pg_backend_pid() from orka.projects where id=$1 for update",
			"delete from orka.members where project_id=$1", "not_member", 403},
		{"session consent", "connection", "select pg_backend_pid() from orka.hosted_mcp_connections where id=$1 for update",
			"update orka.hosted_mcp_connections set data_types=array_remove(data_types,'sessions') where id=$1", "not_granted", 403},
		{"connection revocation", "connection", "select pg_backend_pid() from orka.hosted_mcp_connections where id=$1 for update",
			"update orka.hosted_mcp_connections set revoked_at=now() where id=$1", "cli_credential_invalid", 401},
		{"credential revocation", "credential", "select pg_backend_pid() from orka.cli_credentials where id=$1 for update",
			"update orka.cli_credentials set revoked_at=now() where id=$1", "cli_credential_invalid", 401},
	} {
		t.Run(change.name, func(t *testing.T) {
			f := newCLIFixture(t, "cloud")
			f.api.Settings.teamCompactSessions = true
			session, _ := f.shareSession(f.alice, f.project, "Fixture title", "Readable private fixture answer.")
			access, connection := f.connect(f.alice, []string{"context", "sessions", hostedMCPCLILogin}, []string{f.project}, false, false)
			cli := f.signIn(access)
			// An already recorded use makes the preliminary authentication
			// skip its last_used_at update while the credential row is locked.
			credential := f.call(http.MethodGet, cliCredentialPath, cli, nil, 200)["credentialId"]
			target := map[string]any{"project": f.project, "connection": connection, "credential": credential}[change.target]
			tx, err := f.store.Pool.Begin(t.Context())
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = tx.Rollback(context.WithoutCancel(t.Context())) }()
			var holder int
			if err := tx.QueryRow(t.Context(), change.lock, target).Scan(&holder); err != nil {
				t.Fatal(err)
			}
			if _, err := tx.Exec(t.Context(), change.update, target); err != nil {
				t.Fatal(err)
			}
			response := make(chan *httptest.ResponseRecorder, 1)
			go func() {
				response <- f.request(http.MethodPost, cliHandoffPath,
					map[string]string{"Authorization": "Bearer " + cli, "Accept": cliSessionCopyType},
					string(jsonBytes(Object{"projectId": f.project, "sessionId": session})))
			}()
			for deadline := time.Now().Add(10 * time.Second); f.count("select count(*) from pg_stat_activity where $1=any(pg_blocking_pids(pid))", holder) == 0; {
				if time.Now().After(deadline) {
					t.Fatal("copy never waited for the authorization change")
				}
				time.Sleep(10 * time.Millisecond)
			}
			if err := tx.Commit(t.Context()); err != nil {
				t.Fatal(err)
			}
			got := <-response
			body, err := decode(got.Body.Bytes())
			if err != nil || got.Code != change.status || field(body, "code") != change.code ||
				got.Header().Get("Content-Type") != "application/json" || got.Body.Len() > 512 || field(body, "turns") != nil {
				t.Fatalf("copy used the stale grant: status %d, code %v", got.Code, field(body, "code"))
			}
		})
	}
}

func TestCLISessionCopyEncodedLimit(t *testing.T) {
	session := Object{"resourceId": newID(), "projectId": newID(), "revision": 1}
	turns := []SessionMessage{{Role: "user", Text: strings.Repeat("\x00", 36)}}
	q := &Queries{}
	body := encodeCLISessionCopy(q, session, turns, cliSessionCopyLimit)
	if len(body) <= len(turns[0].Text) || q.err != nil {
		t.Fatalf("JSON control characters did not expand: %v", q.err)
	}
	q = &Queries{}
	if exact := encodeCLISessionCopy(q, session, turns, len(body)); q.err != nil || len(exact) != len(body) {
		t.Fatalf("encoded copy at limit was refused: %v", q.err)
	}
	q = &Queries{}
	tooLarge := encodeCLISessionCopy(q, session, turns, len(body)-1)
	failure, ok := q.err.(*HTTPError)
	if tooLarge != nil || !ok || failure.Status != 413 || failure.Code != "session_copy_too_large" {
		t.Fatalf("oversize encoded copy was not refused: %v", q.err)
	}
}

// shareSession publishes a team session from user's Mac and returns its ID
// and revision.
func (f *cliFixture) shareSession(user, project, title, answer string) (string, int64) {
	f.t.Helper()
	device, id, request := newID(), newID(), newID()
	f.call(http.MethodPost, "/v2/devices", user, Object{"id": device, "name": "Mac", "privateName": "Fixture Mac"}, 200)
	staged := f.call(http.MethodPost, teamSessionBlobsPath, user, Object{"projectId": project, "resourceId": id, "requestId": request,
		"deviceId": device, "title": title, "content": Object{"format": cloudTranscriptFormat, "provider": "codex",
			"turns": []Object{{"role": "user", "text": "Start " + title}, {"role": "assistant", "text": answer}}}}, 200)
	published := f.call(http.MethodPost, "/v2/sharing/selected", user, Object{"version": 2, "id": request, "projectId": project,
		"deviceId": device, "baseRevision": 0, "resource": Object{"resourceId": id, "kind": "session", "source": "codex", "logicalPath": "codex/" + id,
			"title": title, "sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}, 200)
	revision := number(field(field(field(published["receipt"], "event"), "resource"), "revision"))
	if published["status"] != "published" || revision == 0 {
		f.t.Fatalf("sharing %s: %v", title, published)
	}
	return id, revision
}

// push shares an item from user's Mac as the provider's own files and returns
// its ID and revision.
func (f *cliFixture) push(user, project, kind, name, body string) (string, int64) {
	f.t.Helper()
	device, id := newID(), newID()
	f.call(http.MethodPost, "/v2/devices", user, Object{"id": device, "name": "Mac", "privateName": "Fixture Mac"}, 200)
	receipt := f.call(http.MethodPost, "/v2/sync/push", user, cliChange(project, device, cliResource(kind, id, f.upload(user, project, name, body, 200))), 200)
	revision := number(field(field(receipt["event"], "resource"), "revision"))
	if flag(receipt["conflict"]) || revision == 0 {
		f.t.Fatalf("pushing a %s: %v", kind, receipt)
	}
	return id, revision
}

// thencee opens a session as the handoff that Hosted MCP's
// prepare_claude_handoff prepares for the connection that signed it in.
func testCLIHandoff(t *testing.T, f *cliFixture) {
	// Unless the server turns on compact team sessions, it stores a session as
	// the provider's own files, which hold tool calls and their output.
	codexSession := func() string {
		return strings.Join([]string{
			`{"type":"session_meta","payload":{"id":"` + newID() + `"}}`,
			`{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fix the flaky parser test"}]}}`,
			`{"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"cat parser_test.go\"}","call_id":"call_parser"}}`,
			`{"type":"response_item","payload":{"type":"function_call_output","call_id":"call_parser","output":"func TestParserOutput(t *testing.T) {}"}}`,
			`{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Fixed the parser test."}]}}`,
		}, "\n") + "\n"
	}
	stored, _ := f.push(f.alice, f.project, "session", "session.jsonl", codexSession())
	large, _ := f.push(f.alice, f.project, "session", "session.jsonl", codexSession())
	memory, memoryRevision := f.push(f.alice, f.project, "memory", "content.md", "Parser notes\n")
	plan, _ := f.push(f.alice, f.project, "plan", "content.md", "Parser plan\n")

	f.api.Settings.teamCompactSessions = true
	// In Bob's project with knowledge roles, Alice is a consumer.
	converted := text(f.call(http.MethodPost, "/v2/projects", f.bob, Object{"name": "Converted", "knowledgeRoles": 1}, 200)["id"])
	t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", converted); err != nil {
			t.Log(err)
		}
	})
	f.exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,'member','consumer')", converted, f.alice)
	// The answer is long enough that the handoff keeps only its end.
	session, revision := f.shareSession(f.alice, f.project, "Parser rewrite", strings.Repeat("Earlier step. ", 1500)+"Latest step.")
	consumed, consumedRevision := f.shareSession(f.bob, converted, "Release notes", "Drafted the notes.")
	ungranted, _ := f.shareSession(f.bob, f.otherProject, "Billing", "Checked the invoices.")
	private := newID()
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": private, "kind": "session", "title": "Only me session", "projectId": f.project,
		"content": Object{"format": cloudTranscriptFormat, "provider": "codex", "turns": []Object{{"role": "user", "text": "Only for me"}}}}, 200)

	// A read-only sign-in with sessions but not their tool records, and with
	// Only me items.
	access, _ := f.connect(f.alice, []string{"context", "sessions", hostedMCPCLILogin}, []string{f.project, converted}, true, false)
	cli := f.signIn(access)
	open := func(token, project, id string, extra Object, status int) Object {
		t.Helper()
		return f.call(http.MethodPost, cliHandoffPath, token, merge(Object{"projectId": project, "sessionId": id}, extra), status)
	}
	prepare := func(id, goal string) (Object, string, bool) {
		t.Helper()
		return f.tool(access, "prepare_claude_handoff", Object{"projectId": f.project, "sessionIds": []string{id}, "goal": goal})
	}

	handoff := open(cli, f.project, session, nil, 200)
	if _, err := ValidateContract("cliHandoffResponse", handoff); err != nil {
		t.Fatalf("the handoff breaks the contract: %v %v", handoff, err)
	}
	want, message, failed := prepare(session, "Continue Parser rewrite")
	if failed {
		t.Fatalf("prepare_claude_handoff failed: %s", message)
	}
	// thencee's handoff is prepare_claude_handoff's, except that it names no
	// assistant, because people continue in Claude Code, Codex or another one.
	// The tool keeps its wording. Both share a starter prompt that names none.
	prepared := regexp.MustCompile(`(?m)^Prepared .*$`)
	neutral, claude := prepared.ReplaceAllString(text(handoff["markdown"]), ""), prepared.ReplaceAllString(text(want["markdown"]), "")
	named := []string{"# Continue CLI fixture in Claude Code\n", "This is a new Claude Code conversation;", "This handoff does not include an unseen ChatGPT conversation."}
	for _, phrase := range named {
		if !strings.Contains(claude, phrase) {
			t.Fatalf("prepare_claude_handoff lost %q:\n%s", phrase, claude)
		}
	}
	anyAssistant := strings.NewReplacer(named[0], "# Continue CLI fixture\n", named[1], "This is a new conversation;",
		named[2], "This handoff does not include an unseen conversation.")
	if neutral != anyAssistant.Replace(claude) || strings.Contains(neutral, "Claude Code") || strings.Contains(neutral, "ChatGPT") {
		t.Fatalf("thencee's Markdown should be prepare_claude_handoff's without an assistant's name:\n%s\n---\n%s", handoff["markdown"], want["markdown"])
	}
	for _, key := range []string{"filename", "sources", "starterPrompt"} {
		if string(jsonBytes(handoff[key])) != string(jsonBytes(want[key])) {
			t.Fatalf("%s: got %v, want %v", key, handoff[key], want[key])
		}
	}
	if prompt := text(handoff["starterPrompt"]); strings.Contains(prompt, "Claude") || strings.Contains(prompt, "ChatGPT") || strings.Contains(prompt, "Codex") {
		t.Fatalf("thencee's starter prompt names an assistant: %s", prompt)
	}
	source := object(array(handoff["sources"])[0])
	if len(handoff) != 4 || source["truncated"] != true || !strings.Contains(text(handoff["markdown"]), "Latest step.\n</orka_source>") {
		t.Fatalf("the handoff should hold only the four fields and the end of a long session: %v", handoff)
	}

	// A session stored as the provider's files opens without its tool calls
	// or their output.
	markdown := text(open(cli, f.project, stored, nil, 200)["markdown"])
	if !strings.Contains(markdown, "Fix the flaky parser test") || !strings.Contains(markdown, "Fixed the parser test.") {
		t.Fatalf("the handoff lost the conversation:\n%s", markdown)
	}
	for _, record := range []string{"exec_command", "parser_test.go", "call_parser", "TestParserOutput"} {
		if strings.Contains(markdown, record) {
			t.Fatalf("the handoff holds the tool record %q:\n%s", record, markdown)
		}
	}
	// Without session tools the sign-in's pull leaves sessions out, so their
	// IDs come through the assistant's Hosted MCP connection, from list_sessions.
	listed, message, failed := f.tool(access, "list_sessions", Object{"projectId": f.project})
	if f.pulled(cli, f.project)[stored] != nil || failed || !slices.ContainsFunc(array(listed["sessions"]), func(s any) bool { return field(s, "id") == stored }) {
		t.Fatalf("a session should be listed by list_sessions, not pulled: %v %s", listed, message)
	}

	// A stale revision gets 409.
	open(cli, f.project, session, Object{"expectedRevision": revision}, 200)
	expectCLIError(t, open(cli, f.project, session, Object{"expectedRevision": revision + 1}, 409), "sessionChanged")

	// prepare_claude_handoff reads team sessions only, so an Only me session
	// is unavailable to both, though the grant includes Only me items.
	expectCLIError(t, open(cli, f.project, private, nil, 404), "sourceUnavailable")
	if _, message, failed := prepare(private, "Continue Only me session"); !failed || message != "Source unavailable" {
		t.Fatalf("prepare_claude_handoff opened an Only me session: %s", message)
	}

	// A consumer reads, so she opens Bob's session too, until a rule hides it
	// from her.
	if read := open(cli, converted, consumed, nil, 200); !strings.Contains(text(read["markdown"]), "Drafted the notes.") {
		t.Fatalf("a consumer's handoff: %v", read)
	}
	f.exec("insert into orka.resource_access values($1,$2,$3,jsonb_build_object('mode','hidden'))", converted, consumed, f.alice)
	expectCLIError(t, open(cli, converted, consumed, nil, 404), "sourceUnavailable")
	// A session she can't open gets 404 whatever the revision says.
	expectCLIError(t, open(cli, converted, consumed, Object{"expectedRevision": consumedRevision + 1}, 404), "sourceUnavailable")
	expectCLIError(t, open(cli, f.project, private, Object{"expectedRevision": 1}, 404), "sourceUnavailable")

	// This sign-in reads memories, so it learns that one isn't a session,
	// whatever the revision says.
	expectCLIError(t, open(cli, f.project, memory, Object{"expectedRevision": memoryRevision + 1}, 400), "notASession")
	// Sign-ins with sessions but not context open sessions, and get the same
	// 404 for a memory, a plan and an unknown ID, whatever the revision says.
	// Without session tools, the grant lists no kinds and the pull no sessions.
	for _, tools := range []bool{true, false} {
		types := []string{"sessions", hostedMCPCLILogin}
		if tools {
			types = append(types, "session_tools")
		}
		sessionsAccess, _ := f.connect(f.alice, types, []string{f.project}, false, false)
		signedIn := f.signIn(sessionsAccess)
		if read := open(signedIn, f.project, stored, nil, 200); !strings.Contains(text(read["markdown"]), "Fixed the parser test.") {
			t.Fatalf("%v: %v", types, read)
		}
		for _, id := range []string{memory, plan, newID()} {
			expectCLIError(t, open(signedIn, f.project, id, nil, 404), "sourceUnavailable")
		}
		expectCLIError(t, open(signedIn, f.project, memory, Object{"expectedRevision": memoryRevision + 1}, 404), "sourceUnavailable")
		kinds, pulled := stringsOf(field(f.alive(signedIn, 200)["grant"], "kinds")), f.pulled(signedIn, f.project)
		pulledSession := slices.ContainsFunc([]string{stored, large, session}, func(id string) bool { return pulled[id] != nil })
		if tools && (!slices.Equal(kinds, []string{"session"}) || !pulledSession) || !tools && (len(kinds) != 0 || pulledSession) {
			t.Fatalf("%v: kinds %v, pulled %v", types, kinds, pulled)
		}
	}

	// A large request and a session over the reading limit get 413 with
	// different codes.
	expectCLIError(t, open(cli, f.project, session, Object{"padding": strings.Repeat("x", 4096)}, 413), "requestTooLarge")
	f.exec("update orka.resources set payload=jsonb_set(payload,'{files,0,size}','32000001') where project_id=$1 and id=$2", f.project, large)
	expectCLIError(t, open(cli, f.project, large, nil, 413), "sessionTooLarge")

	// Alice belongs to Bob's other project, but the grant leaves it out.
	expectCLIError(t, open(cli, f.otherProject, ungranted, nil, 403), "projectNotGranted")
	for _, request := range array(cliFixtureData(t)["invalidHandoffRequests"]) {
		expectCLIError(t, f.call(http.MethodPost, cliHandoffPath, cli, request, 400), "invalidRequest")
	}
	expectCLIError(t, f.call(http.MethodGet, cliHandoffPath, cli, nil, 403), "routeUnavailable")

	// Without sessions in the grant, thencee can't open one.
	contextAccess, _ := f.connect(f.alice, []string{"context", "skills", hostedMCPCLILogin}, []string{f.project}, true, false)
	expectCLIError(t, open(f.signIn(contextAccess), f.project, session, nil, 403), "sessionsNotGranted")

	// The route belongs to thencee: the desktop and the Dashboard get 404.
	open(f.alice, f.project, session, nil, 404)
	if f.api.Settings.dashboardBridgeEnabled() {
		f.call(http.MethodPost, dashboardBridgePrefix+cliHandoffPath, f.alice, Object{"projectId": f.project, "sessionId": session}, 404)
	}
}
