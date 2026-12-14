package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"
)

func TestPrivateCloudTranscriptValidation(t *testing.T) {
	base := Object{"format": cloudTranscriptFormat, "provider": "codex", "turns": []any{
		Object{"role": "user", "text": "Explain the selected changes."},
		Object{"role": "assistant", "text": "The tests cover all paths."},
	}}
	write := Object{"id": newID(), "kind": "session", "title": "Fixture session", "content": base}
	if _, _, needsPreference, err := validatedPrivateCloudWrite(jsonBytes(write)); err != nil || needsPreference {
		t.Fatalf("plain transcript: preference required %v, error %v", needsPreference, err)
	}
	assistant := object(array(base["turns"])[1])
	assistant["tools"] = []any{Object{"name": "read", "input": "settings", "output": "Parsed", "isError": false}}
	if _, _, _, err := validatedPrivateCloudWrite(jsonBytes(write)); err == nil {
		t.Fatal("accepted unopted tool records")
	}
	base["includeToolCalls"] = true
	if _, _, needsPreference, err := validatedPrivateCloudWrite(jsonBytes(write)); err != nil || !needsPreference {
		t.Fatalf("tool details with account policy: preference required %v, error %v", needsPreference, err)
	}
	write["toolDetailsConsent"] = "selected"
	if _, _, needsPreference, err := validatedPrivateCloudWrite(jsonBytes(write)); err != nil || needsPreference {
		t.Fatalf("manually selected details: preference required %v, error %v", needsPreference, err)
	}
	assistant["reasoning"] = "private internal records"
	if _, _, _, err := validatedPrivateCloudWrite(jsonBytes(write)); err == nil {
		t.Fatal("accepted an unsupported reasoning field")
	}
	delete(assistant, "reasoning")
	assistant["text"] = "Authorization: Bear" + "er " + strings.Repeat("a", 24)
	if _, _, _, err := validatedPrivateCloudWrite(jsonBytes(write)); err == nil {
		t.Fatal("accepted recognizable credential")
	}
}

func TestAutomaticPrivateCaptureHonorsNoticeAndCurrentPolicy(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) {
			f := newCLIFixture(t, mode)
			path := privateCloudItemsPath + "?metadata=1&automatic=1"
			write := Object{"id": newID(), "projectId": f.project, "kind": "instructions", "title": "Rules", "content": Object{"text": "Run the checks."}}
			call := func(status int) Object { return f.call(http.MethodPost, path, f.alice, write, status) }
			preferences := func(update Object) { f.call(http.MethodPost, privateCloudSettingsPath, f.alice, update, 200) }

			call(http.StatusForbidden)
			if f.count("select count(*) from orka.intake where author=$1", f.alice) != 0 {
				t.Fatal("a blocked automatic save recorded an intake receipt before the notice")
			}
			manual := merge(write, Object{"id": newID()})
			f.call(http.MethodPost, privateCloudItemsPath, f.alice, manual, http.StatusOK)

			preferences(Object{"noticeSeen": true, "captureItems": false})
			call(http.StatusForbidden)
			preferences(Object{"captureItems": true, "captureKinds": []string{"session"}})
			call(http.StatusForbidden)
			preferences(Object{"captureKinds": []string{"session", "memory"}})
			if got := call(http.StatusOK); got["projectId"] != f.project || got["content"] != nil {
				t.Fatalf("automatic capture returned unexpected metadata: %v", got)
			}
			if got := f.call(http.MethodGet, "/v2/projects/capabilities", f.alice, nil, 200); number(got["automaticItemCapture"]) != 1 {
				t.Fatalf("automatic capture capability missing: %v", got)
			}

			// An automatic save must never move a private copy to another project.
			move := merge(write, Object{"projectId": f.otherProject, "expectedRevision": 1})
			f.call(http.MethodPost, path, f.alice, move, http.StatusConflict)
			got := f.call(http.MethodGet, privateCloudItemsPath+"/"+text(write["id"]), f.alice, nil, 200)
			if got["projectId"] != f.project || number(got["revision"]) != 1 {
				t.Fatalf("automatic capture reassigned the private copy: %v", got)
			}

			transcript := Object{"format": cloudTranscriptFormat, "provider": "codex", "includeToolCalls": true,
				"turns": []any{Object{"role": "user", "text": "Summarize the release."}}}
			session := Object{"id": newID(), "projectId": f.project, "kind": "session", "title": "Release", "content": transcript, "toolDetailsConsent": "selected"}
			f.call(http.MethodPost, path, f.alice, session, http.StatusBadRequest)
			delete(transcript, "includeToolCalls")
			delete(session, "toolDetailsConsent")
			f.call(http.MethodPost, path, f.alice, session, http.StatusOK)
			unfiled := merge(session, Object{"id": newID()})
			delete(unfiled, "projectId")
			f.call(http.MethodPost, path, f.alice, unfiled, http.StatusBadRequest)
			f.exec("update orka.projects set private_saving=false where id=$1", f.project)
			write["id"] = newID()
			if got := call(http.StatusForbidden); got["code"] != "private_saving_disabled" {
				t.Fatalf("automatic capture ignored the Owner switch: %v", got)
			}
		})
	}
}

func TestAutomaticPrivateCaptureWaitsForProjectChanges(t *testing.T) {
	for _, change := range []struct{ name, sql string }{
		{"archive", "update orka.projects set archived_at=now() where id=$1"},
		{"remove member", "delete from orka.members where project_id=$1 and role='member'"},
	} {
		t.Run(change.name, func(t *testing.T) {
			f := newCLIFixture(t, "cloud")
			f.call(http.MethodPost, privateCloudSettingsPath, f.alice, Object{"noticeSeen": true}, 200)
			tx, err := f.store.Pool.Begin(t.Context())
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = tx.Rollback(context.WithoutCancel(t.Context())) }()
			var holder int
			if err := tx.QueryRow(t.Context(), "select pg_backend_pid() from orka.projects where id=$1 for update", f.otherProject).Scan(&holder); err != nil {
				t.Fatal(err)
			}
			if _, err := tx.Exec(t.Context(), change.sql, f.otherProject); err != nil {
				t.Fatal(err)
			}
			body := Object{"id": newID(), "projectId": f.otherProject, "kind": "memory", "title": "A new note", "content": Object{"text": "A new note."}}
			answer := make(chan *httptest.ResponseRecorder, 1)
			go func() {
				answer <- f.request(http.MethodPost, privateCloudItemsPath+"?automatic=1", map[string]string{"Authorization": "Bearer " + f.alice}, string(jsonBytes(body)))
			}()
			for deadline := time.Now().Add(10 * time.Second); f.count("select count(*) from pg_stat_activity where $1=any(pg_blocking_pids(pid))", holder) == 0; {
				if time.Now().After(deadline) {
					t.Fatal("capture never waited for project changes")
				}
				time.Sleep(10 * time.Millisecond)
			}
			if err := tx.Commit(t.Context()); err != nil {
				t.Fatal(err)
			}
			res := <-answer
			if res.Code < 400 || f.count("select count(*) from orka.private_cloud_items where owner_id=$1 and project_id=$2", f.alice, f.otherProject) != 0 {
				t.Fatalf("automatic capture was saved after the project changed: %d %s", res.Code, res.Body)
			}
		})
	}
}

func TestPrivateCloudCompressionIntegrity(t *testing.T) {
	working := jsonBytes(Object{"text": strings.Repeat("A complete readable cloud snapshot.\n", 400)})
	compressed, err := encodePrivateCloudContent(working)
	if err != nil || len(compressed) >= len(working)/10 {
		t.Fatalf("compression: stored %d of %d raw bytes, error %v", len(compressed), len(working), err)
	}
	size, hash := int64(len(working)), bytesHash(working)
	decoded, err := decodePrivateCloudContent(privateCloudEncoding, compressed, size, hash)
	if err != nil || !bytes.Equal(jsonBytes(decoded), working) {
		t.Fatalf("compression round trip error %v", err)
	}
	for _, test := range []struct {
		name, codec string
		bytes       []byte
		size        int64
		hash        string
	}{
		{"trailing stream", privateCloudEncoding, append(bytes.Clone(compressed), compressed...), size, hash},
		{"truncated", privateCloudEncoding, compressed[:len(compressed)-1], size, hash},
		{"over declared size", privateCloudEncoding, compressed, size - 1, hash},
		{"invalid hash", privateCloudEncoding, compressed, size, bytesHash([]byte("wrong"))},
		{"unknown codec", "new-unrecognized", compressed, size, hash},
	} {
		t.Run(test.name, func(t *testing.T) {
			if _, err := decodePrivateCloudContent(test.codec, test.bytes, test.size, test.hash); err == nil {
				t.Fatal("accepted invalid compressed row")
			}
		})
	}
}

func TestPrivateCloudSkillPackagePaths(t *testing.T) {
	skill := Object{"files": []Object{
		{"path": "SKILL.md", "content": "A complete skill"},
		{"path": "media/icon.bin", "content": "AAEC", "encoding": "base64"},
		{"path": "scripts/run.sh", "content": "#!/bin/sh", "executable": true},
	}}
	if result, valid := validatedPrivateCloudSkill(jsonBytes(skill)); !valid || !result.Files[2].Executable {
		t.Fatal("valid skill package lost its binary/executable files")
	}
	for _, path := range []string{"scripts", "scripts/RUN.sh", "media/.env.main", "docs/../../data"} {
		invalid := Object{"files": append(append([]Object(nil), skill["files"].([]Object)...), Object{"path": path, "content": "additional file"})}
		if _, valid := validatedPrivateCloudSkill(jsonBytes(invalid)); valid {
			t.Fatalf("accepted conflicting or disallowed file %q", path)
		}
	}
}

func TestPrivateCloudHTTPIsolationAndLifecycle(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for PostgreSQL-backed private cloud")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://example.test", dashboardKey: "private-cloud-test-bridge"}, "")
	api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	request := func(method, path, user string, body any, status int) Object {
		t.Helper()
		r := httptest.NewRequestWithContext(t.Context(), method, path, bytes.NewReader(jsonBytes(body)))
		if user != "" {
			r.Header.Set("Authorization", "Bearer "+user)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			r.Header.Set("X-Orka-Dashboard-Key", api.Settings.dashboardKey)
		}
		res := httptest.NewRecorder()
		api.ServeHTTP(res, r)
		if res.Code != status {
			t.Fatalf("%s %s status %d, want %d: %s", method, path, res.Code, status, res.Body.String())
		}
		parsed, err := decode(res.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(parsed)
	}
	owner, other, id, second := newID(), newID(), newID(), newID()
	itemPath := privateCloudItemsPath + "/" + id
	cloudSession := Object{"format": cloudTranscriptFormat, "provider": "pi", "turns": []any{
		Object{"role": "assistant", "text": strings.Repeat("Readable cloud fixture.", 300)},
	}}
	write := Object{"id": id, "kind": "session", "title": "Owner fixture", "content": cloudSession}
	request(http.MethodGet, privateCloudItemsPath, "", nil, 401)
	if pref := request(http.MethodGet, cloudSessionPreferencesPath, owner, nil, 200); flag(pref["includeToolCalls"]) {
		t.Fatal("new account opts into tool details")
	}
	for range 2 {
		if saved := request(http.MethodPost, privateCloudItemsPath, owner, write, 200); number(saved["revision"]) != 1 {
			t.Fatal("idempotent create changed revision")
		}
	}
	var size, stored int
	if err := store.Pool.QueryRow(t.Context(), "select content_bytes, octet_length(content) from orka.private_cloud_items where owner_id=$1 and id=$2", owner, id).Scan(&size, &stored); err != nil || stored >= size/10 {
		t.Fatalf("private content storage: stored %d of %d bytes, error %v", stored, size, err)
	}
	request(http.MethodGet, itemPath, other, nil, 404)
	request(http.MethodGet, itemPath+"?metadata=1", other, nil, 404)
	request(http.MethodDelete, itemPath+"?expectedRevision=1", other, nil, 404)
	if listed := request(http.MethodGet, privateCloudItemsPath, other, nil, 200); len(array(listed["items"])) != 0 {
		t.Fatal("other account can enumerate private items")
	}
	request(http.MethodPost, privateCloudItemsPath, owner, Object{
		"id": second, "kind": "instructions", "title": "Project notes", "content": Object{"text": "Use the established conventions."},
	}, 200)
	page := request(http.MethodGet, dashboardBridgePrefix+privateCloudItemsPath+"?limit=1", owner, nil, 200)
	items := array(page["items"])
	if len(items) != 1 || field(items[0], "content") != nil || text(page["nextCursor"]) == "" {
		t.Fatalf("expected metadata-only paginated result: %#v", page)
	}
	page = request(http.MethodGet, privateCloudItemsPath+"?limit=1&cursor="+text(page["nextCursor"]), owner, nil, 200)
	if items := array(page["items"]); len(items) != 1 || field(items[0], "id") != id || page["nextCursor"] != nil {
		t.Fatalf("expected last page for same account: %#v", page)
	}
	if updated := request(http.MethodGet, itemPath+"?metadata=1", owner, nil, 200); updated["content"] != nil || number(updated["revision"]) != 1 {
		t.Fatal("metadata route included session content or returned wrong revision")
	}
	cloudSession["includeToolCalls"] = true
	object(array(cloudSession["turns"])[0])["tools"] = []any{Object{"name": "ls", "input": "", "output": "README.md"}}
	write["expectedRevision"] = 1
	if refused := request(http.MethodPost, privateCloudItemsPath, owner, write, 409); refused["code"] != "session_tools_disabled" {
		t.Fatal("required missing tool opt-in")
	}
	request(http.MethodPut, cloudSessionPreferencesPath, owner, Object{"includeToolCalls": true}, 200)
	request(http.MethodPost, privateCloudItemsPath, owner, write, 200)
	request(http.MethodGet, itemPath+"?expectedRevision=1", owner, nil, 409)
	request(http.MethodPut, cloudSessionPreferencesPath, owner, Object{"includeToolCalls": false}, 200)
	for range 2 {
		request(http.MethodDelete, dashboardBridgePrefix+itemPath+"?expectedRevision=2", owner, nil, 200)
	}
	request(http.MethodGet, itemPath, owner, nil, 404)
	if deleted := request(http.MethodGet, itemPath+"?metadata=1", owner, nil, 200); !flag(deleted["deleted"]) || deleted["title"] != nil || number(deleted["revision"]) != 3 {
		t.Fatal("tombstone exposes content or lost its revision")
	}
	write["toolDetailsConsent"] = "selected"
	request(http.MethodPost, privateCloudItemsPath, owner, write, 409)
	write["expectedRevision"] = 3
	if restored := request(http.MethodPost, privateCloudItemsPath, owner, write, 200); number(restored["revision"]) != 4 {
		t.Fatal("intentional re-save did not advance revision")
	}
}

// privateCloudSettingsFixture reads the protocol fixture the desktop, the
// Dashboard and thencee also test against.
func privateCloudSettingsFixture(t *testing.T) Object {
	t.Helper()
	raw, err := os.ReadFile("../../packages/protocol/fixtures/private-cloud-settings.json")
	if err != nil {
		t.Fatal(err)
	}
	fixture, err := decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	return object(fixture)
}

func TestPrivateCloudSettingsProtocolFixture(t *testing.T) {
	fixture := privateCloudSettingsFixture(t)
	for _, name := range []string{"defaults", "settings"} {
		if _, err := ValidateContract("privateCloudSettings", fixture[name]); err != nil {
			t.Errorf("%s: %v", name, err)
		}
	}
	for _, update := range array(fixture["updates"]) {
		if _, err := ValidateContract("privateCloudSettingsUpdate", update); err != nil {
			t.Errorf("refused %v: %v", update, err)
		}
	}
	for _, update := range array(fixture["invalidUpdates"]) {
		if _, err := ValidateContract("privateCloudSettingsUpdate", update); err == nil {
			t.Errorf("accepted %v", update)
		}
	}
}

// Only me settings change one field at a time: the desktop sends PUT, the
// Dashboard and thencee POST. Capture is on for new and existing accounts, and
// starts nothing before the notice, which keeps the first time it was seen.
func TestPrivateCloudSettingsUpdates(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	fixture := privateCloudSettingsFixture(t)
	defaults := object(fixture["defaults"])
	update := func(method, path string, body Object) Object {
		t.Helper()
		return f.call(method, path, f.alice, body, 200)
	}
	expect := func(got, want Object) {
		t.Helper()
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("settings %v, want %v", got, want)
		}
	}
	settings := func(user string) Object {
		t.Helper()
		return f.call(http.MethodGet, privateCloudSettingsPath, user, nil, 200)
	}
	expect(settings(f.alice), defaults)

	// An account saved before capture existed gets the defaults too.
	update(http.MethodPut, cloudSessionPreferencesPath, Object{"includeToolCalls": true})
	expect(settings(f.alice), defaults)
	// What earlier desktops send changes MCP access alone.
	want := merge(defaults, Object{"allowMcpRead": false})
	expect(update(http.MethodPut, privateCloudSettingsPath, Object{"allowMcpRead": false}), want)

	want["captureItems"] = false
	expect(update(http.MethodPost, privateCloudSettingsPath, Object{"captureItems": false}), want)
	// Kinds keep the protocol's order, once each.
	want["captureKinds"] = []any{"session", "memory"}
	expect(update(http.MethodPut, privateCloudSettingsPath, Object{"captureKinds": []string{"memory", "session", "memory"}}), want)
	expect(update(http.MethodPost, privateCloudSettingsPath, Object{}), want)
	if f.count("select count(*) from orka.cloud_session_preferences where owner_id=$1 and include_tool_calls", f.alice) != 1 {
		t.Fatal("a settings update changed the tool-call default")
	}

	// The notice is recorded once. Nothing moves or clears it.
	if seen := update(http.MethodPost, privateCloudSettingsPath, Object{"noticeSeen": true}); text(seen["captureNoticeAt"]) == "" {
		t.Fatalf("the notice was not recorded: %v", seen)
	}
	f.exec("update orka.cloud_session_preferences set capture_notice_at='2026-12-01T08:00:00Z' where owner_id=$1", f.alice)
	want["captureNoticeAt"] = "2026-12-01T08:00:00.000Z"
	want["captureItems"] = true
	expect(update(http.MethodPost, privateCloudSettingsPath, Object{"noticeSeen": true, "captureItems": true}), want)
	want["captureKinds"] = []any{}
	expect(update(http.MethodPut, privateCloudSettingsPath, Object{"captureKinds": []string{}}), want)
	for _, invalid := range array(fixture["invalidUpdates"]) {
		f.call(http.MethodPost, privateCloudSettingsPath, f.alice, invalid, 400)
	}
	expect(settings(f.alice), want)
	expect(settings(f.bob), defaults)

	// The Dashboard reads and changes both settings documents with POST.
	bridge := dashboardBridgePrefix + privateCloudSettingsPath
	expect(update(http.MethodGet, bridge, nil), want)
	want["captureKinds"] = []any{"skill"}
	expect(update(http.MethodPost, bridge, Object{"captureKinds": []string{"skill"}}), want)
	f.call(http.MethodPut, bridge, f.alice, Object{"captureItems": false}, 404)
	update(http.MethodPost, dashboardBridgePrefix+cloudSessionPreferencesPath, Object{"includeToolCalls": false})
	if got := update(http.MethodGet, dashboardBridgePrefix+cloudSessionPreferencesPath, nil); got["includeToolCalls"] != false {
		t.Fatalf("the Dashboard did not change the tool-call default: %v", got)
	}
	expect(settings(f.alice), want)
}

// thencee reads the Only me settings with any sign-in. A writing sign-in
// without the Only me items, because it was approved without them or because
// the account paused them, may only narrow capture: it can't record the
// notice, turn capture on or add a kind. allowMcpRead is never thencee's to
// change, and a read-only sign-in changes nothing.
func TestPrivateCloudSettingsFromThencee(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	writes := []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}
	withItems, _ := f.connect(f.alice, writes, []string{f.project}, true, true)
	withoutItems, _ := f.connect(f.alice, writes, []string{f.project}, false, true)
	reader, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, true, false)
	paused, _ := f.connect(f.bob, writes, []string{f.otherProject}, true, true)
	personal, plain, reading, pausing := f.signIn(withItems), f.signIn(withoutItems), f.signIn(reader), f.signIn(paused)
	owners := map[string]string{personal: f.alice, plain: f.alice, reading: f.alice, pausing: f.bob}
	settings := func(user string) Object {
		t.Helper()
		return f.call(http.MethodGet, privateCloudSettingsPath, user, nil, 200)
	}
	changed := func(credential string, body, want Object) {
		t.Helper()
		if got := f.call(http.MethodPost, privateCloudSettingsPath, credential, body, 200); !reflect.DeepEqual(got, merge(got, want)) {
			t.Fatalf("POST %v: %v, want %v", body, got, want)
		}
	}
	refused := func(method, credential string, body Object, code, message string) {
		t.Helper()
		before := settings(owners[credential])
		if got := f.call(method, privateCloudSettingsPath, credential, body, 403); got["code"] != code || got["error"] != message {
			t.Errorf("%s %v: %v", method, body, got)
		}
		if after := settings(owners[credential]); !reflect.DeepEqual(after, before) {
			t.Errorf("a refused %s %v changed the settings from %v to %v", method, body, before, after)
		}
	}
	withoutOnlyMe := "This thencee sign-in doesn't include Only me items."
	for credential, owner := range owners {
		if got := settings(credential); !reflect.DeepEqual(got, settings(owner)) {
			t.Fatalf("thencee read %v", got)
		}
	}

	// Without the Only me items, a sign-in narrows capture and nothing else.
	refused(http.MethodPost, plain, Object{"noticeSeen": true}, "not_granted", withoutOnlyMe)
	changed(plain, Object{"captureItems": false}, Object{"captureItems": false})
	refused(http.MethodPost, plain, Object{"captureItems": true}, "not_granted", withoutOnlyMe)
	changed(plain, Object{"captureKinds": []string{"memory", "session"}}, Object{"captureKinds": []any{"session", "memory"}})
	changed(plain, Object{"captureKinds": []string{"session", "memory"}}, Object{"captureKinds": []any{"session", "memory"}})
	refused(http.MethodPost, plain, Object{"captureKinds": []string{"skill", "memory"}}, "not_granted", withoutOnlyMe)
	// A refused update changes none of its fields.
	refused(http.MethodPost, plain, Object{"captureKinds": []string{"memory"}, "noticeSeen": true}, "not_granted", withoutOnlyMe)
	changed(plain, Object{"captureKinds": []string{}}, Object{"captureKinds": []any{}, "captureNoticeAt": nil})

	// With them, it turns capture on, adds kinds and records the notice.
	changed(personal, Object{"captureItems": true, "captureKinds": []string{"skill"}}, Object{"captureItems": true, "captureKinds": []any{"skill"}})
	if seen := f.call(http.MethodPost, privateCloudSettingsPath, personal, Object{"noticeSeen": true}, 200); text(seen["captureNoticeAt"]) == "" {
		t.Fatalf("thencee did not record the notice: %v", seen)
	}

	// A pause removes the Only me items from every sign-in, so only narrowing
	// remains until it is lifted.
	f.call(http.MethodPut, privateCloudSettingsPath, f.bob, Object{"allowMcpRead": false}, 200)
	refused(http.MethodPost, pausing, Object{"noticeSeen": true}, "not_granted", withoutOnlyMe)
	changed(pausing, Object{"captureItems": false, "captureKinds": []string{"memory"}}, Object{"captureItems": false, "captureKinds": []any{"memory"}})
	refused(http.MethodPost, pausing, Object{"captureItems": true}, "not_granted", withoutOnlyMe)
	refused(http.MethodPost, pausing, Object{"captureKinds": []string{"memory", "skill"}}, "not_granted", withoutOnlyMe)
	f.call(http.MethodPut, privateCloudSettingsPath, f.bob, Object{"allowMcpRead": true}, 200)
	if lifted := f.call(http.MethodPost, privateCloudSettingsPath, pausing, Object{"noticeSeen": true, "captureItems": true}, 200); text(lifted["captureNoticeAt"]) == "" {
		t.Fatalf("after the pause: %v", lifted)
	}

	cantChange := "thencee can't change whether assistants and thencee use Only me items."
	refused(http.MethodPost, personal, Object{"allowMcpRead": false}, "not_granted", cantChange)
	refused(http.MethodPost, plain, Object{"allowMcpRead": true}, "not_granted", cantChange)
	refused(http.MethodPost, reading, Object{"captureItems": false}, "not_granted", "This thencee sign-in is read-only.")
	refused(http.MethodPut, personal, Object{"captureItems": false}, "cli_route_unavailable", "thencee can't use this request.")
}

// heldSettingsUpdate sends a thencee settings update while a transaction holds
// the account's row, and commits change in that transaction once the update
// waits for it. A settings update reads the row under a lock, so it judges what
// change committed rather than what was there before.
func heldSettingsUpdate(t *testing.T, f *cliFixture, token string, body Object, change string) *httptest.ResponseRecorder {
	t.Helper()
	f.exec("insert into orka.cloud_session_preferences(owner_id) values($1) on conflict (owner_id) do nothing", f.alice)
	tx, err := f.store.Pool.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback(context.WithoutCancel(t.Context())) }()
	var holder int
	if err := tx.QueryRow(t.Context(), `select pg_backend_pid() from orka.cloud_session_preferences
		where owner_id=$1 for share`, f.alice).Scan(&holder); err != nil {
		t.Fatal(err)
	}
	answer := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		answer <- f.request(http.MethodPost, privateCloudSettingsPath, map[string]string{"Authorization": "Bearer " + token}, string(jsonBytes(body)))
	}()
	for deadline := time.Now().Add(10 * time.Second); f.count("select count(*) from pg_stat_activity where $1=any(pg_blocking_pids(pid))", holder) == 0; {
		if time.Now().After(deadline) {
			t.Fatal("the update never waited for the account's row")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if _, err := tx.Exec(t.Context(), change, f.alice); err != nil {
		t.Fatal(err)
	}
	if err := tx.Commit(t.Context()); err != nil {
		t.Fatal(err)
	}
	return <-answer
}

// A sign-in without Only me items narrows capture while another update narrows
// it further. Read before that update commits, narrowing to sessions would add
// sessions back.
func TestPrivateCloudSettingsConcurrentNarrowing(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, false, true)
	token := f.signIn(access)
	f.call(http.MethodPut, privateCloudSettingsPath, f.alice, Object{"captureKinds": []string{"session", "skill", "memory"}}, 200)
	answer := heldSettingsUpdate(t, f, token, Object{"captureKinds": []string{"session"}},
		"update orka.cloud_session_preferences set capture_kinds='{}' where owner_id=$1")
	if answer.Code != http.StatusForbidden || !strings.Contains(answer.Body.String(), "not_granted") {
		t.Fatalf("narrowing after a concurrent update: %d %s", answer.Code, answer.Body)
	}
	if kinds := f.call(http.MethodGet, privateCloudSettingsPath, f.alice, nil, 200)["captureKinds"]; !reflect.DeepEqual(kinds, []any{}) {
		t.Fatalf("capture kinds %v, want none", kinds)
	}
}

// The sign-in's Only me items are worked out before the settings update locks
// the row, so a pause that commits in between must still stop it widening.
func TestPrivateCloudSettingsConcurrentPause(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	token := f.signIn(access)
	answer := heldSettingsUpdate(t, f, token, Object{"noticeSeen": true},
		"update orka.cloud_session_preferences set private_mcp_read=false where owner_id=$1")
	if answer.Code != http.StatusForbidden || !strings.Contains(answer.Body.String(), "not_granted") {
		t.Fatalf("recording the notice during a pause: %d %s", answer.Code, answer.Body)
	}
	if settings := f.call(http.MethodGet, privateCloudSettingsPath, f.alice, nil, 200); settings["allowMcpRead"] != false || settings["captureNoticeAt"] != nil {
		t.Fatalf("settings after a refused update: %v", settings)
	}
}

func TestPrivateCloudSameContentComparesFiles(t *testing.T) {
	plain := func(content any) []byte { return jsonBytes(content) }
	resource := func(kind string, files map[string]string) Object {
		listed := []any{}
		for path, body := range files {
			listed = append(listed, Object{"path": path, "hash": bytesHash([]byte(body))})
		}
		return Object{"kind": kind, "files": listed}
	}
	binary := string([]byte{0xff, 0x00, 0x01})
	skill := plain(Object{"files": []any{
		Object{"path": "SKILL.md", "content": "# Skill\n", "encoding": "utf8"},
		Object{"path": "icon.bin", "content": base64.StdEncoding.EncodeToString([]byte(binary)), "encoding": "base64"},
	}})
	// Operating-system metadata is no part of a skill.
	skillWithMetadata := plain(Object{"files": []any{
		Object{"path": "SKILL.md", "content": "# Skill\n", "encoding": "utf8"},
		Object{"path": ".DS_Store", "content": "Finder", "encoding": "utf8"},
		Object{"path": "icon.bin", "content": base64.StdEncoding.EncodeToString([]byte(binary)), "encoding": "base64"},
	}})
	for name, test := range map[string]struct {
		kind     string
		plain    []byte
		resource Object
		same     bool
	}{
		"same plan":                     {"plan", plain(Object{"text": "# Plan\n"}), resource("plan", map[string]string{"plan.md": "# Plan\n"}), true},
		"edited plan":                   {"plan", plain(Object{"text": "# Plan, edited\n"}), resource("plan", map[string]string{"plan.md": "# Plan\n"}), false},
		"instructions as a memory":      {"instructions", plain(Object{"text": "Use tabs\n"}), resource("memory", map[string]string{"AGENTS.md": "Use tabs\n"}), true},
		"plan text in a memory":         {"plan", plain(Object{"text": "# Plan\n"}), resource("memory", map[string]string{"plan.md": "# Plan\n"}), false},
		"text in a two-file item":       {"memory", plain(Object{"text": "a"}), resource("memory", map[string]string{"a.md": "a", "b.md": "a"}), false},
		"same skill":                    {"skill", skill, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icon.bin": binary}), true},
		"skill with another binary":     {"skill", skill, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icon.bin": "other"}), false},
		"skill with a file added":       {"skill", skill, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icon.bin": binary, "extra.md": ""}), false},
		"skill with a file moved":       {"skill", skill, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icons/icon.bin": binary}), false},
		"skill with team metadata":      {"skill", skill, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icon.bin": binary, "._icon.bin": "AppleDouble", "Thumbs.db": "x"}), true},
		"skill with private metadata":   {"skill", skillWithMetadata, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icon.bin": binary}), true},
		"metadata with another binary":  {"skill", skillWithMetadata, resource("skill", map[string]string{"SKILL.md": "# Skill\n", "icon.bin": "other", ".DS_Store": "Finder"}), false},
		"session transcripts never are": {"session", plain(Object{"turns": []any{}}), resource("session", map[string]string{"session.jsonl": "{}"}), false},
	} {
		if got := samePrivateContent(test.kind, test.plain, test.resource); got != test.same {
			t.Errorf("%s: same = %v, want %v", name, got, test.same)
		}
	}
}
