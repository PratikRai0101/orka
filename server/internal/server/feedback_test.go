package server

import (
	"bytes"
	"context"
	"log"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

func TestFeedbackConnectorAndDashboard(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for a disposable PostgreSQL database")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	reporter, admin, delegate, project := newID(), newID(), newID(), newID()
	const adminEmail = "feedback-owner@example.com"
	withDashboardOwner(t, adminEmail)
	const delegateEmail = "feedback-delegate@example.test"
	exec := func(sql string, args ...any) {
		t.Helper()
		if _, err := store.Pool.Exec(t.Context(), sql, args...); err != nil {
			t.Fatal(err)
		}
	}
	exec(`insert into orka.projects(id,name,created_by) values($1,'Alpha',$2)`, project, reporter)
	exec(`insert into orka.members(project_id,user_id,role) values($1,$2,'owner')`, project, reporter)
	exec(`insert into orka.feedback(id,project_id,user_id,client,text) values($1,$2,$3,'unknown','Historical project feedback')`, newID(), project, reporter)
	exec(`insert into orka.profiles(user_id,display_name,source) values ($1,'Ava','user')`, reporter)
	exec(`insert into orka.dashboard_access_grants(email,releases,health,manage) values($1,'none','none','manage')`, delegateEmail)
	t.Cleanup(func() {
		ctx := context.Background()
		_, _ = store.Pool.Exec(ctx, "delete from orka.projects where id=$1", project)
		_, _ = store.Pool.Exec(ctx, "delete from orka.profiles where user_id=$1", reporter)
		_, _ = store.Pool.Exec(ctx, "delete from orka.product_feedback where user_id=$1", reporter)
		_, _ = store.Pool.Exec(ctx, "delete from orka.dashboard_access_grants where email=$1", delegateEmail)
	})

	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		user, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		switch user {
		case admin, delegate, reporter:
			email := map[string]string{admin: adminEmail, delegate: delegateEmail, reporter: "feedback-reporter@example.test"}[user]
			_, _ = w.Write(jsonBytes(Object{"id": user, "email": email, "email_confirmed_at": "confirmed"}))
		default:
			w.WriteHeader(http.StatusUnauthorized)
		}
	}))
	defer auth.Close()
	const key = "feedback-test-bridge"
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: key}, auth.URL)
	api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	oss := NewAPI(store, AuthSettings{Mode: "oss"}, auth.URL)
	oss.Authenticate = api.Authenticate
	post, get := http.MethodPost, http.MethodGet
	const connector = "/v2/connector/tools"
	const bridge = dashboardBridgePrefix + productFeedbackPath
	call := func(service *API, method, path, user, bridgeKey, client string, body any, want int) Object {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, path, bytes.NewReader(jsonBytes(body)))
		if user != "" {
			req.Header.Set("Authorization", "Bearer "+user)
		}
		req.Header.Set("X-Orka-Dashboard-Key", bridgeKey)
		req.Header.Set(feedbackClientHeader, client)
		response := httptest.NewRecorder()
		service.ServeHTTP(response, req)
		if response.Code != want || response.Header().Get("Cache-Control") != "no-store" {
			t.Fatalf("%s %s -> %d want %d: %s", method, path, response.Code, want, response.Body)
		}
		result, err := decode(response.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(result)
	}
	submit := func(arguments Object, want int) Object {
		t.Helper()
		return object(call(api, post, connector, reporter, "", "claude",
			Object{"name": feedbackTool, "arguments": arguments}, want)["structuredContent"])
	}
	var events bytes.Buffer
	previousOutput := log.Writer()
	log.SetOutput(&events)
	t.Cleanup(func() { log.SetOutput(previousOutput) })
	const reportText = "Synthetic connector problem"
	const note = "Synthetic agent summary"
	requestID := newID()
	args := Object{"category": "bug", "tool": "list_projects", "text": "  " + reportText + "  ", "context": note, "requestId": requestID}
	// A reporter has no project membership when submitting.
	exec(`delete from orka.members where project_id=$1 and user_id=$2`, project, reporter)
	receipt := submit(args, 200)
	id := text(receipt["feedbackId"])
	if !validUUID(id) || receipt["message"] != "Feedback sent to Orka administrators." {
		t.Fatalf("invalid receipt: %v", receipt)
	}
	if retry := submit(args, 200); retry["feedbackId"] != id {
		t.Fatalf("different retry receipt: %v", retry)
	}
	submit(merge(args, Object{"text": "Different report"}), 409)
	submit(Object{"text": "Legacy audience", "projectId": project}, 400)
	submit(merge(args, Object{"projectId": project}), 400)
	submit(merge(args, Object{"userId": delegate}), 400)
	submit(merge(args, Object{"text": "  "}), 400)
	for _, line := range strings.Split(strings.TrimSpace(events.String()), "\n") {
		_, payload, _ := strings.Cut(line, "mcp_call ")
		data, err := decode([]byte(payload))
		if err != nil || field(data, "tool") != feedbackTool || field(data, "user") != reporter ||
			field(data, "team") != "" || field(data, "client") != "claude" ||
			strings.Contains(line, reportText) || strings.Contains(line, note) {
			t.Fatalf("invalid feedback log event: %q", line)
		}
	}
	capabilities := call(api, get, "/v2/instance", "", "", "", nil, 200)
	if number(capabilities["feedback"]) != 1 || number(capabilities["productFeedback"]) != 1 {
		t.Fatalf("historical and product feedback capabilities: %v", capabilities)
	}
	call(oss, post, connector, reporter, "", "", Object{"name": feedbackTool, "arguments": args}, 404)
	for _, tool := range array(call(oss, get, connector, reporter, "", "", nil, 200)["tools"]) {
		if name := text(field(tool, "name")); name == feedbackTool || isHandoffMCPTool(name) {
			t.Errorf("self-hosted catalog advertised managed tool %s", name)
		}
	}

	exec(`insert into orka.members(project_id,user_id,role) values($1,$2,'owner')`, project, reporter)
	legacyBridge := dashboardBridgePrefix + feedbackPath
	legacy := array(call(api, get, legacyBridge, reporter, key, "", nil, 200)["items"])
	if len(legacy) != 1 || field(legacy[0], "text") != "Historical project feedback" {
		t.Fatalf("legacy feedback audience changed: %v", legacy)
	}
	call(api, get, productFeedbackPath, admin, key, "", nil, 404)
	call(api, get, bridge, admin, "wrong", "", nil, 404)
	call(api, get, bridge, "", key, "", nil, 401)
	call(api, get, bridge, reporter, key, "", nil, 403)
	call(api, post, bridge, reporter, key, "", Object{"id": id, "reviewed": true}, 403)
	call(api, post, connector, admin, "", "", Object{"name": "list_feedback", "arguments": Object{}}, 400)
	find := func(path, user string) Object {
		t.Helper()
		for _, row := range array(call(api, get, path, user, key, "", nil, 200)["items"]) {
			if field(row, "id") == id {
				return object(row)
			}
		}
		return nil
	}
	row := find(bridge, delegate)
	if row == nil || row["text"] != reportText || row["context"] != note || row["category"] != "bug" ||
		row["client"] != "claude" || row["tool"] != "list_projects" || row["userName"] != "Ava" || row["userId"] != reporter {
		t.Fatalf("unexpected report: %v", row)
	}
	if historical := array(call(api, get, legacyBridge, admin, key, "", nil, 200)["items"]); len(historical) != 0 {
		t.Fatalf("platform admin received private project feedback: %v", historical)
	}
	review := call(api, post, bridge, delegate, key, "", Object{"id": id, "reviewed": true}, 200)
	if review["reviewedAt"] == nil || find(bridge+"?status=reviewed", admin) == nil || find(bridge, admin) != nil {
		t.Fatal("report did not move to reviewed")
	}
	repeat := call(api, post, bridge, admin, key, "", Object{"id": id, "reviewed": true}, 200)
	if repeat["reviewedAt"] != review["reviewedAt"] {
		t.Fatal("duplicate review replaced the original review time")
	}
	exec(`update orka.dashboard_access_grants set manage='view' where email=$1`, delegateEmail)
	call(api, get, bridge, delegate, key, "", nil, 403)
	call(api, post, bridge, delegate, key, "", Object{"id": id, "reviewed": false}, 403)
	call(api, post, bridge, admin, key, "", Object{"id": id, "reviewed": false}, 200)
	if find(bridge, admin) == nil || find(bridge+"?status=reviewed", admin) != nil {
		t.Fatal("report did not reopen")
	}
}

func TestLocalFeedbackClientNamesSupportedAssistants(t *testing.T) {
	client := func(values ...string) string {
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/v2/connector/tools", nil)
		for _, value := range values {
			req.Header.Add(feedbackClientHeader, value)
		}
		return localFeedbackClient(req)
	}
	for _, id := range []string{"claude", "codex", "pi", "opencode", "antigravity"} {
		if got := client(id); got != id {
			t.Errorf("feedback client %q recorded as %q", id, got)
		}
	}
	for _, values := range [][]string{{}, {""}, {"Pi"}, {"cursor"}, {"pi", "codex"}} {
		if got := client(values...); got != "unknown" {
			t.Errorf("feedback client %q recorded as %q", values, got)
		}
	}
}
