package server

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

func TestInboxHTTPVisibilityAndHandoffs(t *testing.T) {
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
	owner, member, outsider, project := newID(), newID(), newID(), newID()
	exec := func(sql string, args ...any) {
		t.Helper()
		if _, err := store.Pool.Exec(t.Context(), sql, args...); err != nil {
			t.Fatal(err)
		}
	}
	exec("insert into orka.profiles (user_id,display_name,source) values ($1,'Ava','user'),($2,'Jo','user')", owner, member)
	exec("insert into orka.projects (id,name,created_by) values ($1,'Release Team',$2)", project, owner)
	exec("insert into orka.members (project_id,user_id,role) values ($1,$2,'owner'),($1,$3,'member')", project, owner, member)
	t.Cleanup(func() {
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.inbox_messages where author_id in ($1,$2,$3)", owner, member, outsider)
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", project)
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.profiles where user_id in ($1,$2)", owner, member)
	})
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: "inbox-test-bridge"}, "")
	api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	request := func(method, path, user string, payload any) *httptest.ResponseRecorder {
		r := httptest.NewRequestWithContext(t.Context(), method, path, bytes.NewReader(jsonBytes(payload)))
		if user != "" {
			r.Header.Set("Authorization", "Bearer "+user)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			r.Header.Set("X-Orka-Dashboard-Key", api.Settings.dashboardKey)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, r)
		return rec
	}
	call := func(method, path, user string, payload any, want int) Object {
		t.Helper()
		rec := request(method, path, user, payload)
		if rec.Code != want {
			t.Fatalf("%s %s -> %d want %d: %s", method, path, rec.Code, want, rec.Body)
		}
		if rec.Header().Get("Cache-Control") != "no-store" {
			t.Fatal("inbox response can be cached")
		}
		value, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(value)
	}
	get, post := http.MethodGet, http.MethodPost
	bridge := dashboardBridgePrefix + inboxPath

	if cap := call(get, "/v2/instance", "", nil, 200); number(cap["inbox"]) != 1 {
		t.Fatal("Inbox capability is missing")
	}
	call(get, inboxPath, "", nil, 401)
	call(get, bridge, "", nil, 401)
	call(get, inboxPath+"?status=unknown", owner, nil, 400)
	call(get, inboxPath+"?cursor=bogus", owner, nil, 400)

	body := "  " + strings.Repeat("Private handoff notes. ", 10) + "The rest is visible after opening.\n"
	input := Object{"id": newID(), "title": "Private handoff", "body": body}
	private := call(post, inboxPath, owner, input, 200)
	privateID := text(private["id"])
	if !validUUID(privateID) || privateID == input["id"] || private["projectId"] != nil || private["body"] != body {
		t.Fatalf("unexpected private message: %v", private)
	}
	if retry := call(post, bridge, owner, input, 200); retry["id"] != privateID || number(retry["revision"]) != 1 {
		t.Fatalf("retry made a second message: %v", retry)
	}
	call(post, inboxPath, owner, merge(input, Object{"body": "Different text"}), 409)
	if other := call(post, inboxPath, outsider, input, 200); other["id"] == privateID {
		t.Fatal("request UUID leaks across accounts")
	}
	call(get, inboxPath+"/"+privateID, member, nil, 404)
	call(post, inboxPath+"/"+privateID, outsider, Object{"action": "claim", "expectedRevision": 1}, 404)
	call(post, inboxPath, owner, Object{"id": newID(), "title": "  ", "body": "Message"}, 400)
	call(post, inboxPath, owner, Object{"id": newID(), "title": "Message", "body": "A\x00B"}, 400)

	teamInput := Object{"id": newID(), "projectId": project, "title": "Team handoff", "body": "Verify the update."}
	call(post, inboxPath, outsider, teamInput, 404)
	team := call(post, bridge, owner, teamInput, 200)
	teamID := text(team["id"])
	teamPath := inboxPath + "/" + teamID
	if team["projectName"] != "Release Team" || team["authorName"] != "Ava" || team["status"] != "open" {
		t.Fatalf("unexpected team message: %v", team)
	}
	call(get, teamPath, outsider, nil, 404)

	ownerInbox := call(get, bridge, owner, nil, 200)
	items := array(ownerInbox["items"])
	if len(items) != 2 || field(items[0], "id") != teamID || field(items[1], "id") != privateID ||
		field(items[1], "body") != nil || len(text(field(items[1], "preview"))) != 160 ||
		len(array(ownerInbox["projects"])) != 1 || !flag(ownerInbox["privateAvailable"]) {
		t.Fatalf("list does not combine destinations safely: %v", ownerInbox)
	}
	memberInbox := call(get, inboxPath, member, nil, 200)
	if len(array(memberInbox["items"])) != 1 || field(array(memberInbox["items"])[0], "id") != teamID {
		t.Fatalf("member inbox exposed private messages: %v", memberInbox)
	}
	claim := Object{"action": "claim", "expectedRevision": 1}
	type outcome struct {
		user string
		code int
	}
	start := make(chan struct{})
	results := make(chan outcome, 2)
	for _, user := range []string{owner, member} {
		go func() {
			<-start
			results <- outcome{user, request(post, teamPath, user, claim).Code}
		}()
	}
	close(start)
	first, second := <-results, <-results
	if first.code != 200 {
		first, second = second, first
	}
	if first.code != 200 || second.code != 409 {
		t.Fatalf("concurrent claims did not produce exactly one winner: %v %v", first, second)
	}
	release := Object{"action": "release", "expectedRevision": 2}
	call(post, teamPath, second.user, release, 409)
	winner := call(get, dashboardBridgePrefix+teamPath, first.user, nil, 200)
	if winner["status"] != "claimed" || !flag(winner["claimedByYou"]) || winner["claimedByName"] == nil || number(winner["revision"]) != 2 {
		t.Fatalf("winner does not own the claim: %v", winner)
	}
	call(post, teamPath, first.user, release, 200)
	call(post, teamPath, second.user, Object{"action": "claim", "expectedRevision": 3}, 200)
	call(post, teamPath, second.user, Object{"action": "complete", "expectedRevision": 4}, 200)
	if done := call(get, inboxPath+"?status=done", owner, nil, 200); len(array(done["items"])) != 1 || field(array(done["items"])[0], "status") != "done" {
		t.Fatalf("complete did not persist the handoff: %v", done)
	}
	recoveryInput := merge(teamInput, Object{"id": newID(), "title": "Needs a new claimant"})
	recovery := call(post, inboxPath, owner, recoveryInput, 200)
	recoveryPath := inboxPath + "/" + text(recovery["id"])
	call(post, recoveryPath, member, claim, 200)
	exec("delete from orka.members where project_id=$1 and user_id=$2", project, member)
	call(get, teamPath, member, nil, 404)
	call(post, recoveryPath, member, Object{"action": "complete", "expectedRevision": 2}, 404)
	call(post, inboxPath, member, teamInput, 404)
	if reopened := call(get, recoveryPath, owner, nil, 200); reopened["status"] != "open" || reopened["claimedByName"] != nil || number(reopened["revision"]) != 3 {
		t.Fatalf("removing a member did not reopen their claim: %v", reopened)
	}
	call(post, recoveryPath, owner, Object{"action": "claim", "expectedRevision": 2}, 409)
	call(post, recoveryPath, owner, Object{"action": "claim", "expectedRevision": 3}, 200)
	if completed := call(get, teamPath, owner, nil, 200); completed["status"] != "done" {
		t.Fatalf("removing a member changed completed handoff history: %v", completed)
	}
	exec("update orka.projects set archived_at=now() where id=$1", project)
	call(get, teamPath, owner, nil, 404)
	call(post, inboxPath, owner, teamInput, 404)

	for range inboxPageSize {
		call(post, inboxPath, owner, Object{"id": newID(), "title": "Page fixture", "body": "List test."}, 200)
	}
	page := call(get, inboxPath, owner, nil, 200)
	if len(array(page["items"])) != inboxPageSize || text(page["nextCursor"]) == "" || len(array(page["projects"])) != 0 {
		t.Fatalf("first page does not report eligible messages and destinations: %v", page)
	}
	page = call(get, inboxPath+"?cursor="+text(page["nextCursor"]), owner, nil, 200)
	if tail := array(page["items"]); len(tail) != 1 || field(tail[0], "id") != privateID || page["nextCursor"] != nil {
		t.Fatalf("cursor lost or duplicated a message: %v", page)
	}
}
