package server

import (
	"bytes"
	"compress/gzip"
	"context"
	"encoding/base64"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"
)

func teamSessionTestBytes(t *testing.T, plain string) []byte {
	t.Helper()
	var payload bytes.Buffer
	compress := gzip.NewWriter(&payload)
	compress.ModTime = time.Unix(1000, 0)
	if _, err := compress.Write([]byte(plain)); err != nil {
		t.Fatal(err)
	}
	if err := compress.Close(); err != nil {
		t.Fatal(err)
	}
	return payload.Bytes()
}

func TestTeamCompactSessionTypedCompression(t *testing.T) {
	base := Object{"projectId": newID(), "resourceId": newID(), "requestId": newID(), "deviceId": newID(),
		"title": "Readable session", "contentEncoding": "gzip-v1"}
	valid := `{"format":"orka-transcript-v1","provider":"codex","turns":[{"role":"assistant","text":"完整的对话。"}]}`
	exact := teamSessionTestBytes(t, valid)
	base["content"] = base64.StdEncoding.EncodeToString(exact)
	_, transcript, saved, err := validatedTeamSessionUpload(jsonBytes(base))
	if err != nil || !bytes.Equal(exact, saved) || transcript.Turns[0].Text != "完整的对话。" {
		t.Fatalf("validated compressed bytes were altered: %v", err)
	}
	for _, badJSON := range []string{
		strings.Replace(valid, `"turns":`, `"turns":[{"role":"analysis","text":"Hidden"}],"Turns":`, 1),
		strings.Replace(valid, `"text":`, `"reasoning":"hidden","text":`, 1),
		strings.Replace(valid, `"text":`, `"tools":[{"name":"ls"}],"text":`, 1),
	} {
		base["content"] = base64.StdEncoding.EncodeToString(teamSessionTestBytes(t, badJSON))
		if _, _, _, err := validatedTeamSessionUpload(jsonBytes(base)); err == nil {
			t.Fatal("staged compressed session with hidden or ambiguous fields")
		}
	}
	withFiles := strings.Replace(valid, `"turns":`, `"files":["src/parse.rs","tests/parse_test.rs"],"turns":`, 1)
	base["content"] = base64.StdEncoding.EncodeToString(teamSessionTestBytes(t, withFiles))
	if _, transcript, _, err := validatedTeamSessionUpload(jsonBytes(base)); err != nil || len(transcript.Files) != 2 {
		t.Fatalf("touched file paths were rejected: %v", err)
	}
	for _, files := range []string{`["/Users/a/src/parse.rs"]`, `["../outside.txt"]`, `["src/a.rs","src/a.rs"]`, `["config/AKIAIOSFODNN7EXAMPLE.txt"]`} {
		bad := strings.Replace(valid, `"turns":`, `"files":`+files+`,"turns":`, 1)
		base["content"] = base64.StdEncoding.EncodeToString(teamSessionTestBytes(t, bad))
		if _, _, _, err := validatedTeamSessionUpload(jsonBytes(base)); err == nil {
			t.Fatalf("accepted unsafe touched files %s", files)
		}
	}
	messages := teamSessionMessages(cloudTranscript{Turns: []cloudTurn{{Role: "assistant", Text: "Done"}}, Files: []string{"src/parse.rs"}})
	if len(messages) != 1 || messages[0].Text != "Done" {
		t.Fatal("file paths leaked into conversation turns")
	}
}

type teamSessionFixture struct {
	store                  *Store
	api                    *API
	owner, device, project string
}

func newTeamSessionFixture(t *testing.T) teamSessionFixture {
	t.Helper()
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for PostgreSQL-backed compact sessions")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	fixture := teamSessionFixture{store: store, owner: newID(), device: newID()}
	if _, err := store.transaction(t.Context(), func(q *Queries) any {
		fixture.project, _ = store.createProject(q, fixture.owner, "Team compact fixture", false, nil, nil, false)
		q.Exec("insert into orka.devices(id,owner,name) values($1,$2,'Fixture Mac')", fixture.device, fixture.owner)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	fixture.api = NewAPI(store, AuthSettings{}, "")
	fixture.api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	return fixture
}

func (fixture teamSessionFixture) request(t *testing.T, method, path, user string, body any, status int) Object {
	t.Helper()
	req := httptest.NewRequestWithContext(t.Context(), method, path, bytes.NewReader(jsonBytes(body)))
	req.Header.Set("Authorization", "Bearer "+user)
	res := httptest.NewRecorder()
	fixture.api.ServeHTTP(res, req)
	if res.Code != status {
		t.Fatalf("%s %s status %d, want %d: %s", method, path, res.Code, status, res.Body.String())
	}
	decoded, err := decode(res.Body.Bytes())
	if err != nil {
		t.Fatal(err)
	}
	return object(decoded)
}

func TestTeamCompactSessionSelectedPublication(t *testing.T) {
	fixture := newTeamSessionFixture(t)
	store, api, owner, device, project := fixture.store, fixture.api, fixture.owner, fixture.device, fixture.project
	other, id, requestID := newID(), newID(), newID()
	request := func(method, path, user string, body any, status int) Object {
		t.Helper()
		return fixture.request(t, method, path, user, body, status)
	}
	files := []string{"src/parse.rs"}
	for i := range 240 {
		files = append(files, fmt.Sprintf("src/%03d-%s.rs", i, strings.Repeat("fixture", 10)))
	}
	plain := strings.Replace(`{"format":"orka-transcript-v1","provider":"pi","includeToolCalls":true,"files":null,"turns":[{"role":"user","text":"Readable request"},{"role":"assistant","text":"","tools":[{"name":"ls","output":"README.md"}]},{"role":"assistant","text":"Readable answer"}]}`, `"files":null`, `"files":`+string(jsonBytes(files)), 1)
	exact := teamSessionTestBytes(t, plain)
	upload := Object{"projectId": project, "resourceId": id, "requestId": requestID, "deviceId": device,
		"title": "Fixture session", "contentEncoding": "gzip-v1", "content": base64.StdEncoding.EncodeToString(exact)}
	request(http.MethodPost, teamSessionBlobsPath, owner, upload, 404)
	api.Settings.teamCompactSessions = true
	if caps := request(http.MethodGet, "/v2/projects/capabilities", owner, nil, 200); number(caps["teamCompactSessions"]) != 1 {
		t.Fatal("flagged API did not advertise compact sessions")
	}
	if refused := request(http.MethodPost, teamSessionBlobsPath, owner, upload, 409); refused["code"] != "session_tools_disabled" {
		t.Fatal("missing account preference allowed tool staging")
	}
	request(http.MethodPut, cloudSessionPreferencesPath, owner, Object{"includeToolCalls": true}, 200)
	request(http.MethodPost, teamSessionBlobsPath, other, upload, 403)
	staged := request(http.MethodPost, teamSessionBlobsPath, owner, upload, 200)
	file := object(staged["file"])
	if file["hash"] != bytesHash(exact) || number(file["size"]) != int64(len(exact)) {
		t.Fatal("team upload changed the reviewed bytes")
	}
	body, err := store.Blobs.Read(project, text(file["hash"]))
	if err != nil || !bytes.Equal(body, exact) {
		t.Fatalf("staged storage verification failed: %v", err)
	}
	change := Object{"version": 2, "id": requestID, "projectId": project, "deviceId": device, "baseRevision": 0,
		"resource": Object{"resourceId": id, "kind": "session", "source": "pi", "logicalPath": "pi/" + id,
			"title": upload["title"], "sessionFormat": cloudTranscriptFormat,
			"files": []any{file}, "deleted": false}}
	resource := object(change["resource"])
	request(http.MethodPost, "/v2/sharing/selected", owner, merge(change, Object{"id": newID()}), 409)
	request(http.MethodPut, cloudSessionPreferencesPath, owner, Object{"includeToolCalls": false}, 200)
	if refused := request(http.MethodPost, "/v2/sharing/selected", owner, change, 409); refused["code"] != "session_tools_disabled" {
		t.Fatal("global preference was not rechecked at publication")
	}
	request(http.MethodPut, cloudSessionPreferencesPath, owner, Object{"includeToolCalls": true}, 200)
	if published := request(http.MethodPost, "/v2/sharing/selected", owner, change, 200); published["status"] != "published" {
		t.Fatal("sharing did not use the canonical publication")
	}
	if result, err := store.read(t.Context(), func(q *Queries) any {
		return store.readSession(q, store.resource(q, project, id))
	}); err != nil || len(result.([]SessionMessage)) != 2 || result.([]SessionMessage)[1].Text != "Readable answer" {
		t.Fatalf("compact artifact reading did not project the conversation: result %v, error %v", result, err)
	}
	if caps := request(http.MethodGet, "/v2/projects/capabilities", owner, nil, 200); number(caps["sessionFiles"]) != 1 {
		t.Fatal("flagged API did not advertise session files")
	}
	reader := Reader{store, owner, "https://orka.example"}
	if result, err := store.read(t.Context(), func(q *Queries) any {
		return reader.content(q, store.resource(q, project, id))
	}); err != nil || !strings.Contains(text(result), filesTouchedHeading+"- src/parse.rs") ||
		!strings.HasSuffix(text(result), "- "+files[len(files)-1]) {
		t.Fatalf("session reader did not list all touched files: %v", err)
	}
	handoff, err := reader.run(t.Context(), "prepare_claude_handoff", Object{
		"projectId": project, "sessionIds": []any{id}, "goal": "Continue the test session",
	})
	markdown := text(object(handoff)["markdown"])
	sources := array(object(handoff)["sources"])
	if err != nil || len(sources) != 1 || object(sources[0])["truncated"] != true ||
		!strings.Contains(markdown, "### assistant\n\nReadable answer") ||
		!strings.Contains(markdown, filesTouchedHeading+"- src/parse.rs") ||
		strings.Contains(markdown, files[len(files)-1]) {
		t.Fatalf("handoff did not retain the latest reply and a bounded file list: err=%v sources=%v answer=%t first path=%t last path=%t",
			err, sources, strings.Contains(markdown, "### assistant\n\nReadable answer"),
			strings.Contains(markdown, filesTouchedHeading+"- src/parse.rs"), strings.Contains(markdown, files[len(files)-1]))
	}
	old := clone(resource)
	delete(old, "sessionFormat")
	old["files"] = []any{merge(file, Object{"path": "session.jsonl"})}
	request(http.MethodPost, "/v2/sharing/selected", owner,
		merge(change, Object{"id": newID(), "baseRevision": 1, "resource": old}), 409)
}

// The staged intent has to store every provider the transcript check accepts.
func TestTeamCompactSessionProviders(t *testing.T) {
	fixture := newTeamSessionFixture(t)
	fixture.api.Settings.teamCompactSessions = true
	for _, provider := range cloudTranscriptProviders {
		t.Run(provider, func(t *testing.T) {
			id, requestID := newID(), newID()
			exact := teamSessionTestBytes(t, `{"format":"orka-transcript-v1","provider":"`+provider+
				`","turns":[{"role":"user","text":"Readable request"},{"role":"assistant","text":"Readable answer"}]}`)
			upload := Object{"projectId": fixture.project, "resourceId": id, "requestId": requestID, "deviceId": fixture.device,
				"title": "Fixture session", "contentEncoding": "gzip-v1", "content": base64.StdEncoding.EncodeToString(exact)}
			staged := fixture.request(t, http.MethodPost, teamSessionBlobsPath, fixture.owner, upload, 200)
			var stored string
			if err := fixture.store.Pool.QueryRow(t.Context(), `select provider from orka.team_session_blob_intents
				where project_id=$1 and author=$2 and request_id=$3`, fixture.project, fixture.owner, requestID).Scan(&stored); err != nil || stored != provider {
				t.Fatalf("staged provider %q, want %q: %v", stored, provider, err)
			}
			change := Object{"version": 2, "id": requestID, "projectId": fixture.project, "deviceId": fixture.device, "baseRevision": 0,
				"resource": Object{"resourceId": id, "kind": "session", "source": provider, "logicalPath": provider + "/" + id,
					"title": upload["title"], "sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}
			if published := fixture.request(t, http.MethodPost, "/v2/sharing/selected", fixture.owner, change, 200); published["status"] != "published" {
				t.Fatalf("staged %s session was not published: %v", provider, published)
			}
			result, err := fixture.store.read(t.Context(), func(q *Queries) any {
				return fixture.store.readSession(q, fixture.store.resource(q, fixture.project, id))
			})
			if messages, _ := result.([]SessionMessage); err != nil || len(messages) != 2 || messages[1].Text != "Readable answer" {
				t.Fatalf("published %s session is not readable: result %v, error %v", provider, result, err)
			}
		})
	}
}

// Compact team sessions are on unless the operator sets false, 0, off or no, in
// any case, in both editions, and the capture settings are served whatever the
// setting.
func TestTeamCompactSessionsOnByDefault(t *testing.T) {
	fixture := newTeamSessionFixture(t)
	editions := map[bool]map[string]string{
		false: {},
		true:  {"PUBLIC_URL": "https://api.orka.example", "RESEND_API_KEY": "fixture", "RESEND_FROM": "login@example.test", "SEND_EMAIL_HOOK_SECRET": "fixture"},
	}
	// "unset" leaves the variable out of the environment.
	values := map[string]bool{"unset": true, "": true, "true": true, "1": true, "on": true, "yes": true, "enabled": true,
		"false": false, "False": false, "FALSE": false, "0": false, "off": false, "Off": false, "no": false, "NO": false}
	for managed, base := range editions {
		for value, enabled := range values {
			env := cloneStrings(base)
			if value != "unset" {
				env["ORKA_TEAM_COMPACT_SESSIONS"] = value
			}
			settings, err := SettingsFromEnv(env, managed)
			if err != nil || settings.teamCompactSessions != enabled {
				t.Fatalf("managed %v, ORKA_TEAM_COMPACT_SESSIONS %q: compact %v, error %v", managed, value, settings.teamCompactSessions, err)
			}
			fixture.api.Settings = settings
			instance := fixture.request(t, http.MethodGet, "/v2/instance", "", nil, 200)
			caps := fixture.request(t, http.MethodGet, "/v2/projects/capabilities", fixture.owner, nil, 200)
			for name, advertised := range map[string]bool{
				"instance teamCompactSessions":     number(instance["teamCompactSessions"]) == 1,
				"capabilities teamCompactSessions": number(caps["teamCompactSessions"]) == 1,
				"capabilities sessionFiles":        number(caps["sessionFiles"]) == 1,
			} {
				if advertised != enabled {
					t.Errorf("%s ORKA_TEAM_COMPACT_SESSIONS %q: %s advertised %v", settings.Mode, value, name, advertised)
				}
			}
			if number(instance[itemCaptureCapability]) != 1 || number(caps[itemCaptureCapability]) != 1 {
				t.Errorf("%s ORKA_TEAM_COMPACT_SESSIONS %q: itemCapture missing from %v or %v", settings.Mode, value, instance, caps)
			}
		}
	}

	// With the default, a current desktop's readable session is staged and
	// shared, and an earlier desktop's native session is asked to update.
	settings, err := SettingsFromEnv(map[string]string{}, false)
	if err != nil {
		t.Fatal(err)
	}
	fixture.api.Settings = settings
	id, requestID := newID(), newID()
	staged := fixture.request(t, http.MethodPost, teamSessionBlobsPath, fixture.owner, Object{"projectId": fixture.project, "resourceId": id,
		"requestId": requestID, "deviceId": fixture.device, "title": "Readable session", "content": Object{"format": cloudTranscriptFormat,
			"provider": "codex", "turns": []Object{{"role": "user", "text": "Start"}, {"role": "assistant", "text": "Readable answer"}}}}, 200)
	change := Object{"version": 2, "id": requestID, "projectId": fixture.project, "deviceId": fixture.device, "baseRevision": 0,
		"resource": Object{"resourceId": id, "kind": "session", "source": "codex", "logicalPath": "codex/" + id, "title": "Readable session",
			"sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}
	if published := fixture.request(t, http.MethodPost, "/v2/sharing/selected", fixture.owner, change, 200); published["status"] != "published" {
		t.Fatalf("the readable session was not shared: %v", published)
	}
	native := newID()
	change = Object{"version": 2, "id": newID(), "projectId": fixture.project, "deviceId": fixture.device, "baseRevision": 0,
		"resource": Object{"resourceId": native, "kind": "session", "source": "codex", "logicalPath": "codex/" + native, "title": "Native session",
			"files": []any{Object{"path": "session.jsonl", "hash": strings.Repeat("a", 64), "size": 12, "executable": false}}, "deleted": false}}
	if refused := fixture.request(t, http.MethodPost, "/v2/sharing/selected", fixture.owner, change, 409); refused["error"] != "Update Orka to share a readable session update" {
		t.Fatalf("an earlier desktop's native session: %v", refused)
	}
}

// A native session suggested while readable sessions were off can't be
// approved once they are required, because it carries tool calls. The reviewer
// is told to reject it, the request stays pending until then, and rejecting it
// works.
func TestTeamCompactSessionsHeldNativeSuggestion(t *testing.T) {
	f := newOneSpaceFixture(t)
	owner, author, device := newID(), newID(), newID()
	body := "{}\n"
	var project, hash string
	f.run(func(q *Queries) {
		project, _ = f.store.createProject(q, owner, "Reviewed sessions", true, nil, nil, false)
		q.Exec("insert into orka.members values($1,$2,'member')", project, author)
		q.Exec("insert into orka.member_policy values($1,$2,'session',$3)", project, author, Object{"mode": "suggest", "create": "suggest", "canShare": false})
		f.store.device(q, author, device, "Fixture", nil)
		hash = f.store.putBlob(q, project, []byte(body))
		q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, hash, len(body))
		q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, hash, author)
	})
	t.Cleanup(func() {
		_, _ = f.store.Pool.Exec(context.WithoutCancel(t.Context()), "delete from orka.projects where id=$1", project)
	})
	id := newID()
	suggestion := Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": 0, "resource": Object{
		"resourceId": id, "kind": "session", "source": "codex", "logicalPath": "codex/" + id, "title": "Native session", "deleted": false,
		"files": []any{Object{"path": "session.jsonl", "hash": hash, "size": len(body), "executable": false}}}}
	if held := f.request(http.MethodPost, "/v2/sharing/selected", author, suggestion, 200); held["status"] != "approval_required" {
		t.Fatalf("the native session was not held for review: %v", held)
	}

	// The server now requires readable sessions, as after an upgrade.
	f.api.Settings.teamCompactSessions = true
	request := Object{"projectId": project, "id": suggestion["id"]}
	held := object(f.governance(owner, "request", request, 200)["request"])
	decide := func(decision string, status int) Object {
		t.Helper()
		return f.governance(owner, "decide", merge(request, Object{
			"decision": decision, "previewHash": held["previewHash"], "expectedPolicyRevision": held["policyRevision"],
		}), status)
	}
	want := "This session was suggested before readable sessions were required, so it includes tool calls. Reject it and ask its author to share it again from a current version of Orka."
	if refused := decide("approve", 409); refused["error"] != want {
		t.Fatalf("approving the held session: %v", refused)
	}
	if pending := object(f.governance(owner, "request", request, 200)["request"]); pending["status"] != "pending" {
		t.Fatalf("a refused approval changed the request: %v", pending)
	}
	if rejected := decide("reject", 200); rejected["status"] != "rejected" {
		t.Fatalf("rejecting the held session: %v", rejected)
	}
	var shared Object
	f.run(func(q *Queries) { shared = f.store.resource(q, project, id) })
	if shared != nil {
		t.Fatalf("the team holds the rejected session: %v", shared)
	}
}
