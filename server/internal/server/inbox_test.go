package server

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"testing"
)

type inboxHTTPFixture struct {
	owner, member, outsider, project string
	exec                             func(string, ...any)
	request                          func(string, string, string, any, ...string) *httptest.ResponseRecorder
	call                             func(string, string, string, any, int, ...string) Object
}

func newInboxHTTPFixture(t *testing.T) inboxHTTPFixture {
	t.Helper()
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
	request := func(method, path, user string, payload any, agentHeaders ...string) *httptest.ResponseRecorder {
		r := httptest.NewRequestWithContext(t.Context(), method, path, bytes.NewReader(jsonBytes(payload)))
		if user != "" {
			r.Header.Set("Authorization", "Bearer "+user)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			r.Header.Set("X-Orka-Dashboard-Key", api.Settings.dashboardKey)
		}
		for _, header := range agentHeaders {
			r.Header.Add(inboxAgentHeader, header)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, r)
		return rec
	}
	call := func(method, path, user string, payload any, want int, agentHeaders ...string) Object {
		t.Helper()
		rec := request(method, path, user, payload, agentHeaders...)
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
	return inboxHTTPFixture{owner: owner, member: member, outsider: outsider, project: project, exec: exec, request: request, call: call}
}

func TestInboxHTTPSourceAgent(t *testing.T) {
	fixture := newInboxHTTPFixture(t)
	call, owner, member := fixture.call, fixture.owner, fixture.member
	get, post := http.MethodGet, http.MethodPost
	const legacy = "?details=1&threads=1"
	const optedIn = legacy + "&agent=1"
	const extended = optedIn + "&agentIdentity=1"
	assertAgent := func(row Object, want string) {
		t.Helper()
		value, present := row["sourceAgent"]
		if want == "" && present || want != "" && value != want {
			t.Fatalf("sourceAgent=%v present=%v want=%q in %v", value, present, want, row)
		}
	}
	newDraft := func() Object {
		return Object{"id": newID(), "title": "Delivery context", "body": "Check the build."}
	}

	humanDraft := newDraft()
	human := call(post, inboxPath+optedIn, owner, humanDraft, 200)
	assertAgent(human, "")
	humanRetry := call(post, inboxPath+optedIn, owner, humanDraft, 200, inboxAgentCodex)
	if humanRetry["id"] != human["id"] {
		t.Fatal("retry of an older write created another message")
	}
	assertAgent(humanRetry, "")

	agentDraft := merge(newDraft(), Object{"projectId": fixture.project, "author": "Release helper"})
	sent := call(post, inboxPath+legacy, owner, agentDraft, 200, inboxAgentCodex)
	assertAgent(sent, "")
	messageID := text(sent["id"])
	threadPath := inboxPath + "/" + messageID
	detail := call(get, threadPath+optedIn, member, nil, 200)
	assertAgent(detail, inboxAgentCodex)
	if detail["authorName"] != "Ava" || detail["author"] != "Release helper" {
		t.Fatalf("agent provenance changed the sender or author label: %v", detail)
	}
	assertAgent(call(get, threadPath+legacy, member, nil, 200), "")
	agentRetry := call(post, inboxPath+optedIn, owner, agentDraft, 200, inboxAgentClaude)
	if agentRetry["id"] != messageID {
		t.Fatal("retry from a different agent created another message")
	}
	assertAgent(agentRetry, inboxAgentCodex)
	call(post, inboxPath+optedIn, owner, merge(agentDraft, Object{"body": "Different content"}), 409, inboxAgentClaude)
	call(get, threadPath+optedIn, fixture.outsider, nil, 404)
	for _, options := range []struct{ query, want string }{
		{legacy, ""}, {optedIn, inboxAgentCodex}, {extended, inboxAgentCodex},
	} {
		page := call(get, dashboardBridgePrefix+inboxPath+options.query, member, nil, 200)
		items := array(page["items"])
		if len(items) != 1 || object(items[0])["id"] != messageID {
			t.Fatalf("did not find the team message: %v", page)
		}
		assertAgent(object(items[0]), options.want)
	}

	for _, headers := range [][]string{{"Codex"}, {"name with spaces"}, {inboxAgentCodex, inboxAgentClaude}} {
		assertAgent(call(post, inboxPath+extended, owner, newDraft(), 200, headers...), "")
	}
	assertAgent(call(post, dashboardBridgePrefix+inboxPath+extended, owner, newDraft(), 200, inboxAgentCodex), "")
	call(post, inboxPath+optedIn, owner, merge(newDraft(), Object{"sourceAgent": inboxAgentCodex}), 400)

	replies := threadPath + "/replies"
	agentReplyDraft := Object{"id": newID(), "body": "Build confirmed."}
	reply := call(post, replies, member, agentReplyDraft, 200, inboxAgentClaude)
	assertAgent(reply, "")
	retry := call(post, replies+optedIn, member, agentReplyDraft, 200)
	if retry["id"] != reply["id"] || retry["authorName"] != "Jo" {
		t.Fatalf("reply retry changed identity or author: %v", retry)
	}
	assertAgent(retry, inboxAgentClaude)
	call(post, replies+optedIn, member, merge(agentReplyDraft, Object{"body": "Different content"}), 409)
	humanReplyDraft := Object{"id": newID(), "body": "Recorded by a human."}
	humanReply := call(post, dashboardBridgePrefix+replies+optedIn, owner, humanReplyDraft, 200, inboxAgentClaude)
	assertAgent(humanReply, "")
	assertAgent(call(post, replies+optedIn, owner, humanReplyDraft, 200, inboxAgentCodex), "")
	page := call(get, dashboardBridgePrefix+replies+optedIn, member, nil, 200)
	items := array(page["items"])
	if len(items) != 2 {
		t.Fatalf("expected the two original replies: %v", page)
	}
	assertAgent(object(items[0]), "")
	assertAgent(object(items[1]), inboxAgentClaude)
	page = call(get, replies, member, nil, 200)
	for _, item := range array(page["items"]) {
		assertAgent(object(item), "")
	}
	call(post, replies+optedIn, member, merge(agentReplyDraft, Object{"sourceAgent": inboxAgentCodex}), 400)

	customDraft := newDraft()
	custom := call(post, inboxPath+extended, owner, customDraft, 200, "release-bot")
	assertAgent(custom, "release-bot")
	if custom["sourceAgentFromConnection"] != nil || custom["authorName"] != "Ava" {
		t.Fatalf("an authenticated HTTP header should only declare the agent: %v", custom)
	}
	customPath := inboxPath + "/" + text(custom["id"])
	assertAgent(call(get, customPath+optedIn, owner, nil, 200), "")
	assertAgent(call(get, customPath+legacy+"&agentIdentity=1", owner, nil, 200), "")
	assertAgent(call(get, customPath+extended, owner, nil, 200), "release-bot")
	customReplyPath := customPath + "/replies"
	customReply := call(post, customReplyPath+extended, owner,
		Object{"id": newID(), "body": "Release checked."}, 200, "release-bot")
	assertAgent(customReply, "release-bot")
	for _, options := range []struct{ query, want string }{{optedIn, ""}, {extended, "release-bot"}} {
		items := array(call(get, customReplyPath+options.query, owner, nil, 200)["items"])
		assertAgent(object(items[0]), options.want)
	}
}

func TestInboxHTTPVisibilityAndHandoffs(t *testing.T) {
	fixture := newInboxHTTPFixture(t)
	owner, member, outsider, project := fixture.owner, fixture.member, fixture.outsider, fixture.project
	exec, call, request := fixture.exec, fixture.call, fixture.request
	get, post := http.MethodGet, http.MethodPost
	bridge := dashboardBridgePrefix + inboxPath
	const details = "?details=1"
	assertLegacy := func(message Object, full bool) {
		t.Helper()
		expected := 11
		if full {
			expected++
		}
		if len(message) != expected {
			t.Fatalf("unexpected legacy field set: %v", message)
		}
		for _, key := range []string{"author", "metadata", "detailsSupported"} {
			if _, present := message[key]; present {
				t.Fatalf("legacy response exposed %s: %v", key, message)
			}
		}
	}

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
	assertLegacy(private, true)
	privateID := text(private["id"])
	if !validUUID(privateID) || privateID == input["id"] || private["projectId"] != nil || private["body"] != body {
		t.Fatalf("unexpected private message: %v", private)
	}
	if retry := call(post, bridge, owner, input, 200); retry["id"] != privateID || number(retry["revision"]) != 1 {
		t.Fatalf("retry made a second message: %v", retry)
	}
	call(post, inboxPath, owner, merge(input, Object{"body": "Different text"}), 409)
	legacyMessage := call(get, inboxPath+"/"+privateID+details, owner, nil, 200)
	if authorLabel, hasAuthor := legacyMessage["author"]; !hasAuthor || authorLabel != nil ||
		!reflect.DeepEqual(legacyMessage["metadata"], Object{}) || legacyMessage["authorName"] != "Ava" {
		t.Fatalf("older private message did not retain its sender and default metadata: %v", legacyMessage)
	}
	privateDetails := Object{"repositoryName": "workbench", "task": Object{"number": "9007199254740993", "safeNumber": json.Number("9007199254740991")}}
	other := call(post, inboxPath+details, outsider, merge(input, Object{"author": "Build service", "metadata": privateDetails}), 200)
	if other["id"] == privateID {
		t.Fatal("request UUID leaks across accounts")
	}
	if other["author"] != "Build service" || !reflect.DeepEqual(other["metadata"], privateDetails) {
		t.Fatalf("private metadata did not round trip: %v", other)
	}
	call(get, inboxPath+"/"+text(other["id"])+details, owner, nil, 404)
	call(get, inboxPath+"/"+privateID, member, nil, 404)
	call(post, inboxPath+"/"+privateID, outsider, Object{"action": "claim", "expectedRevision": 1}, 404)
	call(post, inboxPath, owner, Object{"id": newID(), "title": "  ", "body": "Message"}, 400)
	call(post, inboxPath, owner, Object{"id": newID(), "title": "Message", "body": "A\x00B"}, 400)

	for _, extra := range []Object{
		{"author": strings.Repeat("é", 121)},
		{"author": "One\nTwo"},
		{"metadata": nil},
		{"metadata": []any{}},
		{"metadata": "raw JSON"},
		{"metadata": Object{"context": strings.Repeat("é", 4096)}},
		{"metadata": Object{"projectId": project}},
		{"metadata": Object{"projectName": nil}},
		{"metadata": Object{"nested": []any{"A\x00B"}}},
		{"metadata": Object{"nested": Object{"invalid\x00key": true}}},
		{"metadata": Object{"nested": []any{json.Number("1e400")}}},
		{"metadata": Object{"size": json.Number("9007199254740993")}},
		{"metadata": json.RawMessage(`{"nested":` + strings.Repeat("[", 64) + `true` + strings.Repeat("]", 64) + `}`)},
	} {
		call(post, inboxPath+details, owner, merge(Object{"id": newID(), "title": "Invalid details", "body": "Message"}, extra), 400)
	}

	teamMetadata := Object{"repositoryName": "releases", "nested": Object{"runs": []any{json.Number("1.25e1"), nil, true}}}
	teamInput := Object{"id": newID(), "projectId": project, "title": "Team handoff", "body": "Verify the update.", "author": " Release helper ", "metadata": teamMetadata}
	call(post, inboxPath+details, outsider, teamInput, 404)
	team := call(post, bridge+details, owner, teamInput, 200)
	teamID := text(team["id"])
	teamPath := inboxPath + "/" + teamID
	if team["projectName"] != "Release Team" || team["authorName"] != "Ava" || team["status"] != "open" {
		t.Fatalf("unexpected team message: %v", team)
	}
	if team["author"] != "Release helper" || !reflect.DeepEqual(team["metadata"], merge(teamMetadata, Object{"projectId": project, "projectName": "Release Team"})) {
		t.Fatalf("team detail did not include caller metadata and server destination: %v", team)
	}
	replay := merge(teamInput, Object{"author": "Release helper", "metadata": json.RawMessage(`{ "nested": {"runs":[12.50,null,true]}, "repositoryName":"releases" }`)})
	if retry := call(post, inboxPath+details, owner, replay, 200); retry["id"] != teamID || number(retry["revision"]) != 1 {
		t.Fatalf("structurally equivalent details created another handoff: %v", retry)
	}
	call(post, inboxPath+details, owner, merge(teamInput, Object{"author": "Different label"}), 409)
	call(post, inboxPath+details, owner, merge(teamInput, Object{"metadata": Object{"repositoryName": "another repo"}}), 409)
	call(get, teamPath+details, outsider, nil, 404)
	assertLegacy(call(get, teamPath, member, nil, 200), true)
	exec("update orka.projects set name=$2 where id=$1", project, "Renamed Team")
	if current := call(get, teamPath+details, member, nil, 200); current["authorName"] != "Ava" ||
		field(current["metadata"], "projectName") != "Renamed Team" || field(current["metadata"], "projectId") != project {
		t.Fatalf("metadata did not follow the current project or changed the signed-in sender: %v", current)
	}

	ownerInbox := call(get, bridge, owner, nil, 200)
	items := array(ownerInbox["items"])
	if len(items) != 2 || field(items[0], "id") != teamID || field(items[1], "id") != privateID ||
		field(items[1], "body") != nil || len(text(field(items[1], "preview"))) != 160 ||
		len(array(ownerInbox["projects"])) != 1 || !flag(ownerInbox["privateAvailable"]) {
		t.Fatalf("list does not combine destinations safely: %v", ownerInbox)
	}
	if len(ownerInbox) != 4 {
		t.Fatalf("legacy inbox exposes new fields: %v", ownerInbox)
	}
	assertLegacy(object(items[0]), false)
	enrichedInbox := call(get, bridge+details, owner, nil, 200)
	enrichedRow := object(array(enrichedInbox["items"])[0])
	if _, present := enrichedRow["metadata"]; present || !flag(enrichedInbox["detailsSupported"]) || enrichedRow["author"] != "Release helper" {
		t.Fatalf("enriched list did not return the author without metadata: %v", enrichedInbox)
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
	assertLegacy(call(post, teamPath, first.user, release, 200), true)
	call(post, teamPath, second.user, Object{"action": "claim", "expectedRevision": 3}, 200)
	if complete := call(post, teamPath+details, second.user, Object{"action": "complete", "expectedRevision": 4}, 200); complete["author"] != "Release helper" ||
		field(complete["metadata"], "repositoryName") != "releases" {
		t.Fatalf("updating handoff status changed its details: %v", complete)
	}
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

func TestInboxHTTPThreads(t *testing.T) {
	fixture := newInboxHTTPFixture(t)
	owner, member, outsider, project := fixture.owner, fixture.member, fixture.outsider, fixture.project
	call := fixture.call
	get, post := http.MethodGet, http.MethodPost
	const threads = "?details=1&threads=1"

	private := call(post, inboxPath+threads, owner, Object{"id": newID(), "title": "Private thread", "body": "Check the notes."}, 200)
	team := call(post, inboxPath+threads, owner, Object{"id": newID(), "projectId": project, "title": "Team thread", "body": "Check the shared task."}, 200)
	privatePath := inboxPath + "/" + text(private["id"])
	teamPath := inboxPath + "/" + text(team["id"])
	privateReplies, teamReplies := privatePath+"/replies", teamPath+"/replies"
	teamDetails := call(get, teamPath+threads, member, nil, 200)
	if number(private["replyCount"]) != 0 || private["lastActivityAt"] != private["createdAt"] ||
		number(teamDetails["replyCount"]) != 0 || teamDetails["lastActivityAt"] != teamDetails["createdAt"] {
		t.Fatalf("new threads must start at their original message: %v %v", private, teamDetails)
	}
	empty := call(get, teamReplies, member, nil, 200)
	if replies, ok := empty["items"].([]any); !ok || len(replies) != 0 || empty["nextCursor"] != nil {
		t.Fatalf("empty visible threads must return an empty array: %v", empty)
	}
	call(get, privateReplies, member, nil, 404)
	call(get, teamReplies, outsider, nil, 404)
	call(get, teamReplies+"?cursor=broken", member, nil, 400)
	call(post, teamReplies, "", Object{"id": newID(), "body": "Sign in first."}, 401)
	call(post, teamReplies, outsider, Object{"id": newID(), "body": "No membership."}, 404)
	for _, input := range []Object{
		{"id": "invalid", "body": "Valid body."},
		{"id": newID(), "body": " \n "},
		{"id": newID(), "body": "A\x00B"},
		{"id": newID(), "body": strings.Repeat("é", 8001)},
		{"id": newID(), "body": "Unknown field.", "messageId": team["id"]},
	} {
		call(post, teamReplies, owner, input, 400)
	}
	call(post, teamPath, member, Object{"action": "claim", "expectedRevision": 1}, 200)
	call(post, teamPath, member, Object{"action": "complete", "expectedRevision": 2}, 200)
	teamInput := Object{"id": newID(), "body": "  Verified.\nThe deployment is ready.\n"}
	firstTeamReply := call(post, dashboardBridgePrefix+teamReplies, member, teamInput, 200)
	if len(firstTeamReply) != 5 || firstTeamReply["id"] == teamInput["id"] || !validUUID(text(firstTeamReply["id"])) ||
		firstTeamReply["authorName"] != "Jo" || firstTeamReply["messageId"] != team["id"] || firstTeamReply["body"] != teamInput["body"] {
		t.Fatalf("reply lost its identity, author, or text: %v", firstTeamReply)
	}
	teamDetails = call(get, teamPath+threads, owner, nil, 200)
	if teamDetails["status"] != "done" || number(teamDetails["revision"]) != 3 || number(teamDetails["replyCount"]) != 1 ||
		teamDetails["lastActivityAt"] != firstTeamReply["createdAt"] {
		t.Fatalf("reply changed handoff state or was missing from activity: %v", teamDetails)
	}

	privateInput := Object{"id": newID(), "body": "Here are the results."}
	call(post, privateReplies, member, privateInput, 404)
	start := make(chan struct{})
	results := make(chan *httptest.ResponseRecorder, 2)
	for range 2 {
		go func() {
			<-start
			results <- fixture.request(post, privateReplies, owner, privateInput)
		}()
	}
	close(start)
	first, second := <-results, <-results
	if first.Code != 200 || second.Code != 200 || first.Body.String() != second.Body.String() {
		t.Fatalf("concurrent retries returned different replies: %d %s / %d %s", first.Code, first.Body, second.Code, second.Body)
	}
	call(post, privateReplies, owner, merge(privateInput, Object{"body": "Different content."}), 409)
	call(post, teamReplies, owner, privateInput, 409)
	privatePage := call(get, privateReplies, owner, nil, 200)
	if len(array(privatePage["items"])) != 1 || privatePage["nextCursor"] != nil || field(array(privatePage["items"])[0], "authorName") != "Ava" {
		t.Fatalf("private reply list duplicated a retry: %v", privatePage)
	}

	page := call(get, inboxPath+threads, owner, nil, 200)
	rows := array(page["items"])
	if !flag(page["threadsSupported"]) || len(rows) != 2 || field(rows[0], "id") != private["id"] ||
		number(field(rows[0], "replyCount")) != 1 || field(rows[1], "id") != team["id"] {
		t.Fatalf("thread list did not sort by latest activity: %v", page)
	}
	oldPage := call(get, inboxPath+"?details=1", owner, nil, 200)
	oldFirst := object(array(oldPage["items"])[0])
	if len(oldPage) != 5 || len(oldFirst) != 12 || oldFirst["id"] != team["id"] {
		t.Fatalf("thread support changed the old list shape or sort: %v", oldPage)
	}
	if oldDetail := call(get, privatePath+"?details=1", owner, nil, 200); len(oldDetail) != 14 {
		t.Fatalf("thread support changed the old detail shape: %v", oldDetail)
	}

	var latest Object
	for range inboxPageSize {
		latest = call(post, teamReplies, owner, Object{"id": newID(), "body": "A follow-up."}, 200)
	}
	page = call(get, dashboardBridgePrefix+teamReplies, member, nil, 200)
	replies := array(page["items"])
	if len(replies) != inboxPageSize || field(replies[0], "id") != latest["id"] || text(page["nextCursor"]) == "" {
		t.Fatalf("expected a bounded first page of newest replies: %v", page)
	}
	tail := call(get, teamReplies+"?cursor="+text(page["nextCursor"]), member, nil, 200)
	if len(array(tail["items"])) != 1 || field(array(tail["items"])[0], "id") != firstTeamReply["id"] || tail["nextCursor"] != nil {
		t.Fatalf("loading older replies lost or duplicated a reply: %v", tail)
	}
	teamDetails = call(get, teamPath+threads, owner, nil, 200)
	if number(teamDetails["replyCount"]) != inboxPageSize+1 || number(teamDetails["revision"]) != 3 {
		t.Fatalf("thread summary diverged from its replies: %v", teamDetails)
	}
	fixture.exec("delete from orka.members where project_id=$1 and user_id=$2", project, member)
	call(get, teamReplies, member, nil, 404)
	call(post, teamReplies, member, teamInput, 404)
	fixture.exec("update orka.projects set archived_at=now() where id=$1", project)
	call(get, teamReplies, owner, nil, 404)
	call(post, teamReplies, owner, Object{"id": newID(), "body": "Archived destination."}, 404)
}
