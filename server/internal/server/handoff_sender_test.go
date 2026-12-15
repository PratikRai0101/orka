package server

import (
	"bytes"
	"context"
	"errors"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

const handoffTestDashboard = "https://dashboard.example.test"
const handoffTestBridgeKey = "trusted-bridge"

func handoffTestSettings() AuthSettings {
	return AuthSettings{Mode: "cloud", DashboardURL: handoffTestDashboard, dashboardKey: handoffTestBridgeKey}
}

func handoffTestInput() Object {
	return Object{
		"requestId": newID(), "title": "Test handoff", "source": "pi", "includeToolCalls": false,
		"memories": []Object{}, "turns": []Object{{"role": "user", "text": "Continue the work."}},
	}
}

func handoffTestTool() Object {
	return Object{"name": "Read", "input": "file.md", "output": "file contents", "isError": false, "truncated": false}
}

func handoffTestRequest(api *API, method, path, user string, raw []byte) *httptest.ResponseRecorder {
	r := httptest.NewRequest(method, path, bytes.NewReader(raw))
	if user != "" {
		r.Header.Set("Authorization", "Bearer "+user)
	}
	if strings.HasPrefix(path, dashboardBridgePrefix+"/") {
		r.Header.Set("X-Orka-Dashboard-Key", handoffTestBridgeKey)
	}
	w := httptest.NewRecorder()
	api.ServeHTTP(w, r)
	return w
}

func expectHandoffResponse(t *testing.T, w *httptest.ResponseRecorder, status int) Object {
	t.Helper()
	if w.Code != status {
		t.Fatalf("status %d, want %d: %.500s", w.Code, status, w.Body.String())
	}
	if w.Header().Get("Cache-Control") != "no-store" || w.Header().Get("Referrer-Policy") != "no-referrer" {
		t.Fatalf("missing private response headers: %v", w.Header())
	}
	if status == http.StatusNoContent {
		if w.Body.Len() != 0 {
			t.Fatal("unexpected body in 204 response")
		}
		return nil
	}
	decoded, err := decode(w.Body.Bytes())
	if err != nil || object(decoded) == nil {
		t.Fatalf("expected JSON object: %.500s", w.Body.String())
	}
	return object(decoded)
}

func TestHandoffSenderGates(t *testing.T) {
	for _, tc := range []struct {
		name, method, path, token string
		mode                      string
		status                    int
	}{
		{"OSS create", "POST", handoffsPath, "signed-in", "self-hosted", 404},
		{"OSS list", "GET", handoffsPath, "signed-in", "self-hosted", 404},
		{"OSS revoke", "DELETE", handoffsPath + "/" + newID(), "signed-in", "self-hosted", 404},
		{"cloud without bridge", "POST", handoffsPath, "signed-in", "unconfigured", 404},
		{"no bearer create", "POST", handoffsPath, "", "cloud", 401},
		{"no bearer list", "GET", handoffsPath, "", "cloud", 401},
		{"no bearer revoke", "DELETE", handoffsPath + "/" + newID(), "", "cloud", 401},
		{"not a bridge route", "POST", dashboardBridgePrefix + handoffsPath, "signed-in", "cloud", 404},
	} {
		t.Run(tc.name, func(t *testing.T) {
			settings := handoffTestSettings()
			if tc.mode == "unconfigured" {
				settings.dashboardKey = ""
			} else {
				settings.Mode = tc.mode
			}
			api := NewAPI(nil, settings, "")
			expectHandoffResponse(t, handoffTestRequest(api, tc.method, tc.path, tc.token, nil), tc.status)
		})
	}
}

func TestHandoffRejectsRecognizedSecretsOnEveryField(t *testing.T) {
	for _, tc := range []struct {
		name string
		edit func(Object)
	}{
		{"title with normalized bearer whitespace", func(p Object) { p["title"] = "Bearer\nfixture-value" }},
		{"note credential", func(p Object) { p["handoffNote"] = "sk-" + strings.Repeat("z", 20) }},
		{"nested handoff link in a message", func(p Object) {
			p["turns"].([]Object)[0]["text"] = "Earlier notes: https://dashboard.example.test/handoff/" + strings.Repeat("a", 64) + "."
		}},
		{"nested handoff link in serialized tool output", func(p Object) {
			tool := handoffTestTool()
			tool["output"] = `{"reference":"https:\/\/dashboard.example.test\/handoff\/` + strings.Repeat("b", 64) + `"}`
			p["turns"].([]Object)[0]["tools"] = []Object{tool}
		}},
		{"memory slug", func(p Object) {
			p["memories"] = []Object{{"slug": "Bearer fixture", "title": "Memory", "scope": "local", "content": "text"}}
		}},
		{"memory title", func(p Object) {
			p["memories"] = []Object{{"slug": "memory", "title": "API_KEY=fixture", "scope": "local", "content": "text"}}
		}},
		{"memory private key", func(p Object) {
			p["memories"] = []Object{{"slug": "memory", "title": "Memory", "scope": "shared", "content": "-----BEGIN RSA PRIVATE KEY-----\nfixture\n-----END RSA PRIVATE KEY-----"}}
		}},
		{"turn assignment", func(p Object) { p["turns"].([]Object)[0]["text"] = "body\rexport API_KEY=fixture" }},
		{"tool name", func(p Object) {
			tool := handoffTestTool()
			tool["name"] = "Bearer fixture"
			p["turns"].([]Object)[0]["tools"] = []Object{tool}
		}},
		{"tool input JSON", func(p Object) {
			tool := handoffTestTool()
			tool["input"] = `{"nested":"{\"pa\u0073sword\":\"fixture\"}"}`
			p["turns"].([]Object)[0]["tools"] = []Object{tool}
		}},
		{"tool output JSON", func(p Object) {
			tool := handoffTestTool()
			tool["output"] = `{"token"` + "\u00a0:\u00a0" + `"fixture"}`
			p["turns"].([]Object)[0]["tools"] = []Object{tool}
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			input := handoffTestInput()
			input["includeToolCalls"] = true
			tc.edit(input)
			_, _, _, err := parseHandoffCreate(jsonBytes(input))
			var failure *HTTPError
			if !errors.As(err, &failure) || failure.Status != 422 || failure.Code != "HANDOFF_SECRET" {
				t.Fatalf("expected HANDOFF_SECRET, got %v", err)
			}
		})
	}
	for _, content := range []string{"export API_KEY=[REDACTED]", `{"private_key":"[REDACTED]","empty":true}`, "Bearer [REDACTED]", `{"token_count":3}`, `{"foo":"this is a normal token count"}`, "/handoff/[REDACTED]", "/handoff/example", "/handoff/" + strings.Repeat("a", 65), "digest " + strings.Repeat("a", 64)} {
		if handoffHasSecret(content) {
			t.Errorf("rejected safe text %q", content)
		}
	}
}

func TestHandoffDiscardsUnsharedToolSecrets(t *testing.T) {
	input := handoffTestInput()
	_, _, withoutTools, err := parseHandoffCreate(jsonBytes(input))
	if err != nil {
		t.Fatal(err)
	}
	tool := handoffTestTool()
	tool["name"], tool["input"], tool["output"] = "Bearer fixture", "API_KEY=fixture", `{"token":"fixture"}`
	input["turns"].([]Object)[0]["tools"] = []Object{tool}
	_, payload, encoded, err := parseHandoffCreate(jsonBytes(input))
	if err != nil {
		t.Fatalf("messages-only handoff rejected discarded tool content: %v", err)
	}
	if len(payload.Turns[0].Tools) != 0 || !bytes.Equal(encoded, withoutTools) {
		t.Fatal("discarded tools changed the stored handoff")
	}
}

func TestHandoffValidatesPayloadLimits(t *testing.T) {
	toolTooLarge := func(key string, size int, truncated bool) func(Object) {
		return func(p Object) {
			tool := handoffTestTool()
			tool[key], tool["truncated"] = strings.Repeat("a", size), truncated
			p["turns"].([]Object)[0]["tools"] = []Object{tool}
		}
	}
	for _, tc := range []struct {
		name string
		edit func(Object)
		code int
	}{
		{"unknown field", func(p Object) { p["createdBy"] = newID() }, 400},
		{"invalid request ID", func(p Object) { p["requestId"] = "not a UUID" }, 400},
		{"source enum", func(p Object) { p["source"] = "outside" }, 400},
		{"empty title", func(p Object) { p["title"] = " " }, 400},
		{"title NUL", func(p Object) { p["title"] = "nul\x00title" }, 400},
		{"exact Unicode title limit", func(p Object) { p["title"] = strings.Repeat("絵", 240) }, 0},
		{"long title", func(p Object) { p["title"] = strings.Repeat("a", 241) }, 400},
		{"long note", func(p Object) { p["handoffNote"] = strings.Repeat("a", 501) }, 400},
		{"tool toggle type", func(p Object) { p["includeToolCalls"] = "false" }, 400},
		{"too many memories", func(p Object) {
			items := make([]Object, 51)
			for i := range items {
				items[i] = Object{"slug": "memory", "title": "Memory", "scope": "shared", "content": "text"}
			}
			p["memories"] = items
		}, 400},
		{"memory byte limit", func(p Object) {
			p["memories"] = []Object{{"slug": "memory", "title": "Memory", "scope": "local", "content": strings.Repeat("é", 256*1024+1)}}
		}, 400},
		{"invalid scope", func(p Object) {
			p["memories"] = []Object{{"slug": "memory", "title": "Memory", "scope": "external", "content": "text"}}
		}, 400},
		{"empty turns", func(p Object) { p["turns"] = []Object{} }, 400},
		{"invalid role", func(p Object) { p["turns"].([]Object)[0]["role"] = "system" }, 400},
		{"input limit", toolTooLarge("input", 4097, false), 400},
		{"discarded tool with NUL", func(p Object) {
			tool := handoffTestTool()
			tool["output"] = "nul\x00output"
			p["turns"].([]Object)[0]["tools"] = []Object{tool}
		}, 400},
		{"output limit", toolTooLarge("output", 8321, true), 400},
		{"truncation marker margin", toolTooLarge("output", 8320, true), 0},
		{"normalized payload limit", func(p Object) { p["turns"].([]Object)[0]["text"] = strings.Repeat("a", 3_500_000) }, 413},
	} {
		t.Run(tc.name, func(t *testing.T) {
			input := handoffTestInput()
			tc.edit(input)
			_, _, _, err := parseHandoffCreate(jsonBytes(input))
			if tc.code == 0 && err == nil {
				return
			}
			var failure *HTTPError
			if !errors.As(err, &failure) || failure.Status != tc.code {
				t.Fatalf("expected status %d, got %v", tc.code, err)
			}
		})
	}
	api := NewAPI(nil, handoffTestSettings(), "")
	api.Authenticate = func(_ context.Context, _ string) (string, error) { return newID(), nil }
	oversize := bytes.Repeat([]byte(" "), handoffBodyLimit+1)
	expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, "test", oversize), 413)
}

func handoffTestAPI(t *testing.T, s *Store, accounts ...string) *API {
	t.Helper()
	people := make(map[string]string)
	for _, account := range accounts {
		people["Bearer "+account] = account
	}
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		id := people[r.Header.Get("Authorization")]
		if r.Method != "GET" || r.URL.Path != "/user" || id == "" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(Object{"id": id}))
	}))
	t.Cleanup(auth.Close)
	return NewAPI(s, handoffTestSettings(), auth.URL)
}

func TestHandoffSenderPostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner, outsider := newID(), newID()
	api := handoffTestAPI(t, s, owner, outsider)
	api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	s.analytics = api.analytics
	call := func(method, path, user string, v Object, want int) Object {
		t.Helper()
		return expectHandoffResponse(t, handoffTestRequest(api, method, path, user, jsonBytes(v)), want)
	}
	checkCount := func(want int) {
		t.Helper()
		var count int
		if err := s.Pool.QueryRow(t.Context(), "select count(*) from orka.handoffs where created_by=$1", owner).Scan(&count); err != nil || count != want {
			t.Fatalf("owner row count %d, expected %d: %v", count, want, err)
		}
	}
	call("GET", handoffsPath, "invalid", nil, 401)
	input := handoffTestInput()
	input["handoffNote"] = "password=fixture"
	if result := call("POST", handoffsPath, owner, input, 422); result["code"] != "HANDOFF_SECRET" {
		t.Fatal(result)
	}
	checkCount(0)
	if _, err := os.Stat(filepath.Join(s.handoffBlobs.root, "handoffs")); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("secret guard left storage: %v", err)
	}
	delete(input, "handoffNote")
	input["memories"] = []Object{
		{"slug": "local", "title": "Local memory", "scope": "local", "content": "Local rules"},
		{"slug": "shared", "title": "Shared memory", "scope": "shared", "content": "Shared rules"},
	}
	input["turns"].([]Object)[0]["tools"] = []Object{handoffTestTool()}
	created := call("POST", handoffsPath, owner, input, 201)
	id := text(created["id"])
	token := strings.TrimPrefix(text(created["url"]), handoffTestDashboard+"/handoff/")
	createdAt, _ := time.Parse(time.RFC3339, text(created["createdAt"]))
	expiresAt, _ := time.Parse(time.RFC3339, text(created["expiresAt"]))
	if !validUUID(id) || !validDigest(token) || expiresAt.Sub(createdAt) != 168*time.Hour {
		t.Fatalf("invalid creation receipt (id or expiry)")
	}
	checkCount(1)
	var storedToken, hash string
	var payloadBytes int
	if err := s.Pool.QueryRow(t.Context(), "select token_hash,payload_hash,payload_bytes from orka.handoffs where id=$1", id).Scan(&storedToken, &hash, &payloadBytes); err != nil || storedToken != bytesHash([]byte(token)) {
		t.Fatalf("expected token hash only: %v", err)
	}
	payload, err := s.handoffBlobs.read(id, hash)
	if err != nil || len(payload) != payloadBytes || bytes.Contains(payload, []byte("file contents")) || bytes.Contains(payload, []byte(token)) {
		t.Fatalf("messages-only payload stored unexpected bytes: %v", err)
	}
	input["handoffNote"] = "  "
	delete(input["turns"].([]Object)[0], "tools")
	retry := call("POST", handoffsPath, owner, input, 200)
	retryToken := strings.TrimPrefix(text(retry["url"]), handoffTestDashboard+"/handoff/")
	if retry["id"] != id || retry["createdAt"] != created["createdAt"] || retry["expiresAt"] != created["expiresAt"] || !validDigest(retryToken) || retryToken == token {
		t.Fatal("retry did not rotate the URL without changing the receipt")
	}
	if err := s.Pool.QueryRow(t.Context(), "select token_hash from orka.handoffs where id=$1", id).Scan(&storedToken); err != nil || storedToken != bytesHash([]byte(retryToken)) {
		t.Fatalf("retry token hash not installed: %v", err)
	}
	input["handoffNote"] = "Changed request contents"
	call("POST", handoffsPath, owner, input, 409)
	checkCount(1)
	list := array(call("GET", handoffsPath, owner, nil, 200)["items"])
	want := Object{"id": id, "title": input["title"], "source": "pi", "memoryCount": 2, "messageCount": 1, "toolCallCount": 0,
		"includeToolCalls": false, "createdAt": created["createdAt"], "expiresAt": created["expiresAt"], "payloadBytes": payloadBytes}
	if len(list) != 1 || !bytes.Equal(jsonBytes(list[0]), jsonBytes(want)) {
		t.Fatalf("unexpected creator list: %v", list)
	}
	if other := call("GET", handoffsPath, outsider, nil, 200); string(jsonBytes(other)) != `{"items":[]}` {
		t.Fatal("outsider has a nonempty list")
	}
	call("DELETE", handoffsPath+"/"+id, outsider, nil, 404)
	call("DELETE", handoffsPath+"/invalid-id", owner, nil, 400)
	call("DELETE", handoffsPath+"/"+id, owner, nil, 204)
	call("DELETE", handoffsPath+"/"+id, owner, nil, 404)
	delete(input, "handoffNote")
	call("POST", handoffsPath, owner, input, 409)
	if other := call("GET", handoffsPath, owner, nil, 200); string(jsonBytes(other)) != `{"items":[]}` {
		t.Fatal("revoked handoff still listed")
	}
	if _, err := s.handoffBlobs.read(id, hash); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("revocation did not remove disk content: %v", err)
	}
	var revoked, cleaned bool
	if err := s.Pool.QueryRow(t.Context(), "select revoked_at is not null,blobs_cleaned_at is not null from orka.handoffs where id=$1", id).Scan(&revoked, &cleaned); err != nil || !revoked || !cleaned {
		t.Fatalf("missing audit row or markers: %v, %v, %v", revoked, cleaned, err)
	}
	if len(api.analytics.usageQueue) != 2 {
		t.Fatal("expected one creation and one revocation event")
	}
	for _, name := range []string{handoffCreated, handoffRevoked} {
		got := <-api.analytics.usageQueue
		if got.name != name || got.source != sourceAPI || got.distinctID != api.analytics.distinctID(owner) || len(got.properties) != 0 {
			t.Fatalf("unexpected analytics event for %s", name)
		}
	}
}

func TestCreatorHandoffPaginationPostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner, otherOwner := newID(), newID()
	prefix := newID()[:35]
	first, second, third := prefix+"1", prefix+"2", prefix+"0"
	other, expired, revoked := prefix+"3", prefix+"4", prefix+"5"
	stamp := "2026-01-01T00:00:00.000002Z"
	for _, fixture := range []struct {
		id, creator, createdAt string
		expired, revoked       bool
	}{
		{first, owner, stamp, false, false},
		{second, owner, stamp, false, false},
		{third, owner, "2026-01-01T00:00:00.000001Z", false, false},
		{other, otherOwner, stamp, false, false},
		{expired, owner, stamp, true, false},
		{revoked, owner, stamp, false, true},
	} {
		_, err := s.Pool.Exec(t.Context(), `insert into orka.handoffs
			(id,created_by,request_id,token_hash,title,source,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,created_at,expires_at,revoked_at)
			values ($1,$2,$3,$4,'Synthetic handoff','pi',0,1,0,$4,1,$5::text::timestamptz,
			case when $6 then now()-interval '1 day' else now()+interval '1 day' end,case when $7 then now() end)`,
			fixture.id, fixture.creator, newID(), bytesHash([]byte(fixture.id)), fixture.createdAt, fixture.expired, fixture.revoked)
		if err != nil {
			t.Fatal(err)
		}
	}

	page := func(creator string, after *handoffListCursor, want string, hasNext bool) *handoffListCursor {
		t.Helper()
		var items []Object
		var next *handoffListCursor
		_, err := s.read(t.Context(), func(q *Queries) any {
			items, next = creatorHandoffPage(q, creator, 1, after)
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
		if len(items) != 1 || items[0]["id"] != want || (next != nil) != hasNext {
			t.Fatalf("expected %s and next cursor %v, got %v and %v", want, hasNext, items, next)
		}
		for _, field := range []string{"cursor_at", "token_hash", "payload_hash", "url", "turns"} {
			if _, present := items[0][field]; present {
				t.Errorf("unexpected field in list: %s", field)
			}
		}
		return next
	}
	firstPage := page(owner, nil, first, true)
	secondPage := page(owner, firstPage, second, true)
	page(owner, secondPage, third, false)
	page(otherOwner, firstPage, other, false)
}

// The stored check has to admit every source the request shape accepts.
func TestHandoffSourcesPostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner := newID()
	api := handoffTestAPI(t, s, owner)
	for _, source := range handoffCreateShape["source"].Choices {
		t.Run(source, func(t *testing.T) {
			input := handoffTestInput()
			input["source"] = source
			created := expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 201)
			var stored string
			if err := s.Pool.QueryRow(t.Context(), "select source from orka.handoffs where id=$1", created["id"]).Scan(&stored); err != nil || stored != source {
				t.Fatalf("stored source %q, want %q: %v", stored, source, err)
			}
		})
	}
}

func TestHandoffFailedCommitPostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner := newID()
	api := handoffTestAPI(t, s, owner)
	if _, err := s.Pool.Exec(t.Context(), `create function orka.fixture_handoff_commit_failure() returns trigger
		language plpgsql as $$ begin raise check_violation using message='fixture failed commit'; end $$;
		create constraint trigger fixture_handoff_commit_failure after insert on orka.handoffs
		deferrable initially deferred for each row when (new.title='Fixture failed commit')
		execute function orka.fixture_handoff_commit_failure()`); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.WithoutCancel(t.Context()), 5*time.Second)
		defer cancel()
		if _, err := s.Pool.Exec(ctx, "drop function orka.fixture_handoff_commit_failure() cascade"); err != nil {
			t.Error(err)
		}
	})
	input := handoffTestInput()
	input["title"] = "Fixture failed commit"
	expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 500)
	entries, err := os.ReadDir(filepath.Join(s.handoffBlobs.root, "handoffs"))
	if err != nil || len(entries) != 0 {
		t.Fatalf("rejected commit stranded a payload: %v, %v", entries, err)
	}
	input["title"] = "Retry after the rejected commit"
	expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 201)
}

func TestHandoffQuotasPostgres(t *testing.T) {
	s := handoffTestStore(t)
	atCap, atRate, other := newID(), newID(), newID()
	api := handoffTestAPI(t, s, atCap, atRate, other)
	seed := func(owner string, count int, recent, revoked bool) {
		t.Helper()
		_, err := s.Pool.Exec(t.Context(), `insert into orka.handoffs
			(id,created_by,request_id,token_hash,title,source,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,created_at,expires_at,revoked_at)
			select gen_random_uuid(),$1::uuid,gen_random_uuid(),repeat(md5($1::uuid::text||':'||n::text),2),'fixture','pi',0,1,0,repeat('f',64),1,
			case when $3 then now() else now()-interval '2 hours' end,now()+interval '2 days',case when $4 then now() end
			from generate_series(1,$2) n`, owner, count, recent, revoked)
		if err != nil {
			t.Fatal(err)
		}
	}
	seed(atCap, 99, false, false)
	seed(atRate, 30, true, true)
	// Only one concurrent create may use the last active slot.
	codes := make(chan int, 2)
	var submissions sync.WaitGroup
	for range 2 {
		submissions.Go(func() {
			codes <- handoffTestRequest(api, "POST", handoffsPath, atCap, jsonBytes(handoffTestInput())).Code
		})
	}
	submissions.Wait()
	first, second := <-codes, <-codes
	if min(first, second) != 201 || max(first, second) != 429 {
		t.Fatalf("expected one create and one active limit refusal, got %d and %d", first, second)
	}
	rate := expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, atRate, jsonBytes(handoffTestInput())), 429)
	if !strings.Contains(text(rate["error"]), "hourly limit") {
		t.Fatal(rate)
	}
	expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, other, jsonBytes(handoffTestInput())), 201)
}
