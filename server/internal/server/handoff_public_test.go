package server

import (
	"archive/zip"
	"bytes"
	"io"
	"mime"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestHandoffBridgeGatesAndCapability(t *testing.T) {
	for _, tc := range []struct {
		name, method, path, key, mode string
		status                        int
	}{
		{"direct public read", "GET", handoffPublicPath, handoffTestBridgeKey, "cloud", 404},
		{"direct prompt read", "GET", handoffPublicPath + "?view=prompt", handoffTestBridgeKey, "cloud", 404},
		{"direct download", "GET", handoffDownloadPath + "?format=md", handoffTestBridgeKey, "cloud", 404},
		{"wrong key", "GET", dashboardBridgePrefix + handoffPublicPath, "wrong", "cloud", 404},
		{"post not allowed", "POST", dashboardBridgePrefix + handoffPublicPath, handoffTestBridgeKey, "cloud", 404},
		{"HEAD not allowed", "HEAD", dashboardBridgePrefix + handoffDownloadPath, handoffTestBridgeKey, "cloud", 404},
		{"OSS public absent", "GET", dashboardBridgePrefix + handoffPublicPath, handoffTestBridgeKey, "self-hosted", 404},
		{"bad token", "GET", dashboardBridgePrefix + handoffPublicPath + "?token=bad", handoffTestBridgeKey, "cloud", 404},
		{"bad format", "GET", dashboardBridgePrefix + handoffDownloadPath + "?format=json&token=" + strings.Repeat("a", 64), handoffTestBridgeKey, "cloud", 400},
	} {
		t.Run(tc.name, func(t *testing.T) {
			settings := handoffTestSettings()
			settings.Mode = tc.mode
			api := NewAPI(nil, settings, "")
			r := httptest.NewRequest(tc.method, tc.path, nil)
			r.Header.Set("X-Orka-Dashboard-Key", tc.key)
			w := httptest.NewRecorder()
			api.ServeHTTP(w, r)
			expectHandoffResponse(t, w, tc.status)
		})
	}
	withoutBridge := handoffTestSettings()
	withoutBridge.dashboardKey = ""
	for _, settings := range []AuthSettings{handoffTestSettings(), withoutBridge, {Mode: "self-hosted"}} {
		body := expectHandoffResponse(t, handoffTestRequest(NewAPI(nil, settings, ""), "GET", "/v2/instance", "", nil), 200)
		want := settings.Mode == "cloud" && settings.dashboardKey != ""
		for _, capability := range []string{"browserHandoffs", "browserHandoffSkills"} {
			flag, present := body[capability]
			if present != want || (want && number(flag) != 1) {
				t.Fatalf("%s = %v, present=%v for mode %s", capability, flag, present, settings.Mode)
			}
		}
	}
}

func TestHandoffBridgePostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner := newID()
	api := handoffTestAPI(t, s, owner)
	api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	s.analytics = api.analytics
	input := handoffTestInput()
	input["title"], input["handoffNote"], input["includeToolCalls"] = "NUL", "Continue only the reader", true
	input["memories"] = []Object{{"slug": "notes", "title": "Notes", "scope": "shared", "content": "Project rules"}}
	input["turns"] = []Object{{"role": "user", "text": "Continue?"}, {"role": "assistant", "text": "I read the file.", "tools": []Object{handoffTestTool()}}}
	create := func(status int) Object {
		t.Helper()
		return expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), status)
	}
	receipt := create(201)
	id := text(receipt["id"])
	tokenOf := func(result Object) string {
		return strings.TrimPrefix(text(result["url"]), handoffTestDashboard+"/handoff/")
	}
	token := tokenOf(receipt)
	public := func(path, token string) *httptest.ResponseRecorder {
		return handoffTestRequest(api, "GET", dashboardBridgePrefix+path+"token="+token, "", nil)
	}
	viewer := func(token string, status int) Object {
		t.Helper()
		return expectHandoffResponse(t, public(handoffPublicPath+"?", token), status)
	}
	promptView := func(token string, status int) Object {
		t.Helper()
		return expectHandoffResponse(t, public(handoffPublicPath+"?view=prompt&", token), status)
	}
	view := viewer(token, 200)
	if _, present := view["id"]; present {
		t.Fatal("public handoff JSON includes an internal ID")
	}
	want := clone(input)
	delete(want, "requestId")
	want["createdAt"], want["expiresAt"] = receipt["createdAt"], receipt["expiresAt"]
	markdown := text(view["handoffMarkdown"])
	delete(view, "handoffMarkdown")
	instructions := text(view["continuationInstructions"])
	delete(view, "continuationInstructions")
	if instructions == "" || !strings.Contains(markdown, "## Continuation Instructions\n\n"+instructions+"\n\n") {
		t.Fatal("public continuation instructions differ from the Markdown section")
	}
	if !bytes.Equal(jsonBytes(view), jsonBytes(want)) || !strings.Contains(markdown, "# Orka Browser Handoff: NUL\n") ||
		!strings.Contains(markdown, "<summary>Tool calls (1: Read)</summary>") || !strings.Contains(markdown, "Project rules") {
		t.Fatalf("unexpected view body: %v", view)
	}
	summary := promptView(token, 200)
	prompt := text(summary["handoffPrompt"])
	delete(summary, "handoffPrompt")
	wantSummary := Object{"title": input["title"], "source": input["source"], "expiresAt": receipt["expiresAt"], "memoryCount": 1}
	if !bytes.Equal(jsonBytes(summary), jsonBytes(wantSummary)) {
		t.Fatalf("unexpected prompt view fields: %v", summary)
	}
	pageURL := text(receipt["url"])
	if !strings.Contains(prompt, pageURL) || !strings.Contains(prompt, "`memories/notes.md` (Notes)") ||
		!strings.Contains(prompt, "> Continue only the reader") || strings.Contains(prompt, "Project rules") ||
		strings.Contains(prompt, "I read the file.") || strings.Contains(prompt, "Continue?") {
		t.Fatalf("unexpected prompt:\n%s", prompt)
	}
	for _, format := range []string{"md", "zip"} {
		w := public(handoffDownloadPath+"?format="+format+"&", token)
		contentType := "text/markdown; charset=utf-8"
		if format == "zip" {
			contentType = "application/zip"
		}
		disposition, params, err := mime.ParseMediaType(w.Header().Get("Content-Disposition"))
		if w.Code != http.StatusOK || w.Header().Get("Cache-Control") != "no-store" || w.Header().Get("Referrer-Policy") != "no-referrer" ||
			w.Header().Get("X-Orka-Handoff-Prompt") != "1" ||
			w.Header().Get("Content-Type") != contentType || err != nil || disposition != "attachment" || params["filename"] != "nul-handoff."+format {
			t.Fatalf("unexpected %s download, status=%d headers=%v", format, w.Code, w.Header())
		}
		if format == "md" {
			if w.Body.String() != prompt {
				t.Fatal("download does not match the prompt view")
			}
			continue
		}
		reader, err := zip.NewReader(bytes.NewReader(w.Body.Bytes()), int64(w.Body.Len()))
		if err != nil {
			t.Fatal(err)
		}
		file, err := reader.Open("HANDOFF.md")
		if err != nil {
			t.Fatal(err)
		}
		contents, err := io.ReadAll(file)
		_ = file.Close()
		if err != nil || string(contents) != prompt || len(reader.File) != 4 {
			t.Fatalf("ZIP does not contain the public handoff and its companion files: %v", err)
		}
	}
	viewer(strings.Repeat("f", 64), 404)
	next := tokenOf(create(200))
	viewer(token, 404)
	promptView(token, 404)
	expectHandoffResponse(t, public(handoffDownloadPath+"?format=md&", token), 404)
	viewer(next, 200)
	if nextPrompt := text(promptView(next, 200)["handoffPrompt"]); !strings.Contains(nextPrompt, next) || strings.Contains(nextPrompt, token) {
		t.Fatal("rotated token did not replace the prompt links")
	}

	var hash string
	if err := s.Pool.QueryRow(t.Context(), "select payload_hash from orka.handoffs where id=$1", id).Scan(&hash); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(s.handoffBlobs.root, "handoffs", id, hash), []byte(`{"title":"do not serve corrupted content"}`), 0600); err != nil {
		t.Fatal(err)
	}
	viewer(next, 500)
	expectHandoffResponse(t, public(handoffDownloadPath+"?format=zip&", next), 500)
	expectHandoffResponse(t, handoffTestRequest(api, "DELETE", handoffsPath+"/"+id, owner, nil), 204)
	viewer(next, 404)
	promptView(next, 404)
	expectHandoffResponse(t, public(handoffDownloadPath+"?format=md&", next), 404)

	input["requestId"] = newID()
	expiring := create(201)
	if _, err := s.Pool.Exec(t.Context(), "update orka.handoffs set expires_at=now() where id=$1", expiring["id"]); err != nil {
		t.Fatal(err)
	}
	viewer(tokenOf(expiring), 404)
	promptView(tokenOf(expiring), 404)
	expectHandoffResponse(t, public(handoffDownloadPath+"?format=zip&", tokenOf(expiring)), 404)
	create(409)
	expectHandoffResponse(t, handoffTestRequest(api, "GET", handoffsPath, owner, nil), 200)
	wantEvents := []string{handoffCreated, handoffDownloaded, handoffDownloaded, handoffRevoked, handoffCreated}
	if len(api.analytics.usageQueue) != len(wantEvents) {
		t.Fatalf("expected %d successful lifecycle events, got %d", len(wantEvents), len(api.analytics.usageQueue))
	}
	for _, expected := range wantEvents {
		got := <-api.analytics.usageQueue
		if got.name != expected || got.distinctID != api.analytics.distinctID(owner) || got.source != sourceAPI || len(got.properties) != 0 || got.verifiedEmail != "" {
			t.Fatalf("invalid event for %s", expected)
		}
	}
}

func TestHandoffReadsOneCopyOfIdenticalMemoriesPostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner := newID()
	api := handoffTestAPI(t, s, owner)
	input := handoffTestInput()
	input["memories"] = []Object{
		{"slug": "agents", "title": "AGENTS.md", "scope": "shared", "content": "Read the bundled guide."},
		{"slug": "notes", "title": "Notes", "scope": "local", "content": "Release notes."},
		{"slug": "agents", "title": "AGENTS.md", "scope": "shared", "content": "Read the bundled guide."},
	}
	receipt := expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 201)
	// The stored payload is exactly what was sent, so a retry is still the same handoff.
	retry := expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 200)
	if retry["id"] != receipt["id"] {
		t.Fatalf("retry created a different handoff: %v", retry)
	}
	token := strings.TrimPrefix(text(retry["url"]), handoffTestDashboard+"/handoff/")
	public := func(path string) *httptest.ResponseRecorder {
		return handoffTestRequest(api, "GET", dashboardBridgePrefix+path+"token="+token, "", nil)
	}
	summary := expectHandoffResponse(t, public(handoffPublicPath+"?view=prompt&"), 200)
	prompt := text(summary["handoffPrompt"])
	if number(summary["memoryCount"]) != 2 || strings.Contains(prompt, "agents-2.md") ||
		!strings.Contains(prompt, "`memories/agents.md` (AGENTS.md)") || !strings.Contains(prompt, "`memories/notes.md` (Notes)") {
		t.Fatalf("unexpected prompt view: %v", summary)
	}
	w := public(handoffDownloadPath + "?format=zip&")
	if w.Code != 200 {
		t.Fatalf("ZIP status %d", w.Code)
	}
	archive, err := zip.NewReader(bytes.NewReader(w.Body.Bytes()), int64(w.Body.Len()))
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, entry := range archive.File {
		names = append(names, entry.Name)
	}
	if strings.Join(names, "|") != "HANDOFF.md|session.md|memories/agents.md|memories/notes.md|manifest.json" {
		t.Fatalf("ZIP entries = %q", names)
	}
}
