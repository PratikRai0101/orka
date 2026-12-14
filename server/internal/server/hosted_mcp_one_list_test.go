package server

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"slices"
	"strings"
	"testing"
	"time"
)

var oneListTypes = []string{"context", "sessions", "skills"}

// saveOnlyMe saves an Only me item of user's and returns its ID.
func (f *cliFixture) saveOnlyMe(user, kind, title string, content Object, project any) string {
	f.t.Helper()
	id := newID()
	body := Object{"id": id, "kind": kind, "title": title, "content": content}
	if project != nil {
		body["projectId"] = project
	}
	f.call(http.MethodPost, privateCloudItemsPath, user, body, 200)
	return id
}

// resaveOnlyMe saves a new revision of an Only me item, which moves it to the
// top of its list.
func (f *cliFixture) resaveOnlyMe(user, id, kind, title string, content Object) int64 {
	f.t.Helper()
	revision := int64(f.count("select revision from orka.private_cloud_items where id=$1", id))
	f.call(http.MethodPost, privateCloudItemsPath, user, Object{"id": id, "kind": kind, "title": title, "content": content, "expectedRevision": revision}, 200)
	return revision + 1
}

// listed calls a list tool and returns its items and next cursor.
func (f *cliFixture) listed(access, name string, args Object) ([]Object, any) {
	f.t.Helper()
	page, message, failed := f.tool(access, name, args)
	if failed {
		f.t.Fatalf("%s %v failed: %s", name, args, message)
	}
	key := "items"
	if name == "list_sessions" {
		key = "sessions"
	}
	items := []Object{}
	for _, item := range array(page[key]) {
		items = append(items, object(item))
	}
	return items, page["nextCursor"]
}

func listedIDs(items []Object) []string {
	ids := []string{}
	for _, item := range items {
		ids = append(ids, strings.ToLower(text(item["id"])))
	}
	return ids
}

// everyPage follows nextCursor to the end, calling between after each page,
// and fails when a page repeats an item.
func (f *cliFixture) everyPage(access, name string, args Object, between func(page int)) []Object {
	f.t.Helper()
	all, seen := []Object{}, map[string]bool{}
	var cursor any
	for page := 0; ; page++ {
		if page > 100 {
			f.t.Fatalf("%s never finished", name)
		}
		request := clone(args)
		if cursor != nil {
			request["cursor"] = cursor
		}
		items, next := f.listed(access, name, request)
		for _, item := range items {
			id := strings.ToLower(text(item["id"]))
			if seen[id] {
				f.t.Fatalf("%s listed %s twice", name, id)
			}
			seen[id] = true
			all = append(all, item)
		}
		if next == nil {
			return all
		}
		cursor = next
		if between != nil {
			between(page)
		}
	}
}

func sameIDs(t *testing.T, what string, items []Object, want ...string) {
	t.Helper()
	got := listedIDs(items)
	slices.Sort(got)
	expected := []string{}
	for _, id := range want {
		expected = append(expected, strings.ToLower(id))
	}
	slices.Sort(expected)
	if !slices.Equal(got, expected) {
		t.Fatalf("%s listed %v, want %v", what, got, expected)
	}
}

func TestHostedMCPOneListAudiences(t *testing.T) {
	testHostedMCPOneListAudiences(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPOneListAudiences(t *testing.T) {
	testHostedMCPOneListAudiences(t, newCLIFixture(t, "self-hosted"))
}

// The read tools list a project's Team items and the caller's Only me items
// in one list. A connection that includes Only me items gets both unless it
// asks for one audience, and nobody gets another member's Only me items.
func testHostedMCPOneListAudiences(t *testing.T, f *cliFixture) {
	f.exec("insert into orka.members values($1,$2,'member')", f.project, f.bob)
	full, _ := f.connect(f.alice, oneListTypes, []string{f.project}, true, false)
	teamOnly, _ := f.connect(f.alice, oneListTypes, []string{f.project}, false, false)
	personalOnly, _ := f.connect(f.alice, oneListTypes, []string{}, true, false)
	contextOnly, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, true, false)

	teamNote, _ := f.push(f.alice, f.project, "memory", "content.md", "Atlas team note")
	filed := f.saveOnlyMe(f.alice, "memory", "Atlas filed note", Object{"text": "Atlas: filed under the project"}, f.project)
	unfiled := f.saveOnlyMe(f.alice, "memory", "Atlas unfiled note", Object{"text": "Atlas: in no project"}, nil)
	elsewhere := f.saveOnlyMe(f.alice, "instructions", "Atlas elsewhere", Object{"text": "Atlas: filed under Bob's project"}, f.otherProject)
	session := f.saveOnlyMe(f.alice, "session", "Atlas session", Object{"format": cloudTranscriptFormat, "provider": "codex",
		"turns": []Object{{"role": "user", "text": "Atlas question"}, {"role": "assistant", "text": "Atlas answer"}}}, f.project)
	bobs := f.saveOnlyMe(f.bob, "memory", "Atlas Bob's note", Object{"text": "Atlas: Bob's own"}, f.project)
	f.saveOnlyMe(f.bob, "session", "Atlas Bob's session", Object{"format": cloudTranscriptFormat, "provider": "codex",
		"turns": []Object{{"role": "user", "text": "Bob's question"}}}, f.project)

	search := func(access string, args Object) []Object {
		t.Helper()
		items, _ := f.listed(access, "search_resources", merge(Object{"query": "atlas"}, args))
		return items
	}
	// A connection with Only me items reads both audiences by default, each item
	// labelled, and only the caller's items filed under the project.
	both := search(full, Object{"projectId": f.project})
	sameIDs(t, "default audience with Only me items", both, teamNote, filed, session)
	for _, item := range both {
		want := audiencePersonal
		if item["id"] == teamNote {
			want = audienceTeam
		}
		if item["audience"] != want || item["kind"] == nil || item["revision"] == nil {
			t.Fatalf("item without its audience: %v", item)
		}
		if item["id"] == session && item["provider"] != "codex" {
			t.Fatalf("an Only me session without its provider: %v", item)
		}
	}
	// A session that matches only by its conversation is read for it.
	if found := search(full, Object{"projectId": f.project, "query": "answer"}); len(found) != 1 || found[0]["id"] != session ||
		!strings.Contains(text(found[0]["excerpt"]), "Atlas answer") || found[0]["provider"] != "codex" {
		t.Fatalf("an Only me session found by its conversation: %v", found)
	}
	sameIDs(t, "default audience without Only me items", search(teamOnly, Object{"projectId": f.project}), teamNote)
	sameIDs(t, "all without Only me items", search(teamOnly, Object{"projectId": f.project, "audience": "all"}), teamNote)
	if message := f.toolError(teamOnly, "search_resources", Object{"projectId": f.project, "audience": "personal"}); message != "Only me items are unavailable for this connection" {
		t.Fatalf("personal audience without Only me items: %s", message)
	}
	sameIDs(t, "team audience", search(full, Object{"projectId": f.project, "audience": "team"}), teamNote)
	sameIDs(t, "personal audience in a project", search(full, Object{"projectId": f.project, "audience": "personal"}), filed, session)
	sameIDs(t, "items in no project", search(full, Object{"projectId": "none"}), unfiled)
	sameIDs(t, "Only me items across the account", search(full, Object{}), filed, unfiled, elsewhere, session)
	sameIDs(t, "a personal-only connection", search(personalOnly, Object{}), filed, unfiled, elsewhere, session)
	sameIDs(t, "a connection's granted kinds", search(contextOnly, Object{"projectId": f.project}), teamNote, filed)
	for _, refused := range []struct {
		access string
		args   Object
	}{
		{full, Object{"projectId": f.otherProject}},
		{full, Object{"projectId": f.otherProject, "audience": "personal"}},
		{personalOnly, Object{"projectId": f.project}},
		{teamOnly, Object{}},
		{full, Object{"projectId": "everything"}},
		{full, Object{"projectId": f.project, "audience": "mine"}},
	} {
		f.toolError(refused.access, "search_resources", refused.args)
	}
	// An Only me item has no repository.
	source := newID()
	f.exec("insert into orka.project_sources(project_id,id,name) values($1,$2,'Repository')", f.project, source)
	sameIDs(t, "a repository's items", search(full, Object{"projectId": f.project, "sourceId": source}))

	// Project context labels each Only me block.
	context, _ := f.listed(full, "get_project_context", Object{"projectId": f.project, "query": "atlas"})
	sameIDs(t, "project context", context, teamNote, filed)
	for _, item := range context {
		if item["id"] == filed && (item["audience"] != audiencePersonal || item["label"] != onlyMeLabel || !strings.Contains(text(item["excerpt"]), "filed under the project")) {
			t.Fatalf("an Only me block without its label: %v", item)
		}
		if item["id"] == teamNote && (item["audience"] != audienceTeam || item["label"] != nil) {
			t.Fatalf("a team block: %v", item)
		}
	}
	teamContext, _ := f.listed(teamOnly, "get_project_context", Object{"projectId": f.project, "query": "atlas"})
	sameIDs(t, "project context without Only me items", teamContext, teamNote)
	teamContext, _ = f.listed(full, "get_project_context", Object{"projectId": f.project, "query": "atlas", "audience": "team"})
	sameIDs(t, "team project context", teamContext, teamNote)
	f.toolError(full, "get_project_context", Object{"query": "atlas"})

	// Only me sessions join the project's sessions.
	sessions, _ := f.listed(full, "list_sessions", Object{"projectId": f.project})
	sameIDs(t, "sessions", sessions, session)
	if sessions[0]["audience"] != audiencePersonal || sessions[0]["provider"] != "codex" || sessions[0]["ownerId"] != f.alice {
		t.Fatalf("an Only me session: %v", sessions[0])
	}
	sessions, _ = f.listed(personalOnly, "list_sessions", Object{})
	sameIDs(t, "sessions across the account", sessions, session)
	for args, want := range map[string]Object{
		"another member": {"memberId": f.bob}, "another provider": {"provider": "pi"}, "a repository": {"sourceId": source},
		"a later date": {"since": "2999-01-01T00:00:00Z"}, "another title": {"query": "zebra"},
	} {
		if filtered, _ := f.listed(full, "list_sessions", merge(Object{"projectId": f.project}, want)); len(filtered) != 0 {
			t.Fatalf("%s filter kept %v", args, filtered)
		}
	}

	// A read takes an Only me item's ID, with or without the audience hint.
	read := func(access string, args Object) (Object, bool) {
		t.Helper()
		page, _, failed := f.tool(access, "read_project_resource", args)
		return page, failed
	}
	for _, args := range []Object{
		{"audience": "personal", "resourceId": filed},
		{"projectId": f.project, "resourceId": filed},
		{"resourceId": filed},
	} {
		page, failed := read(full, args)
		if failed || page["audience"] != audiencePersonal || !strings.Contains(text(page["text"]), "filed under the project") {
			t.Fatalf("read %v: %v", args, page)
		}
	}
	if page, failed := read(full, Object{"audience": "personal", "resourceId": session}); failed || page["representation"] != "readable conversation; tool records excluded" ||
		!strings.Contains(text(page["text"]), "Atlas answer") {
		t.Fatalf("an Only me session read: %v", page)
	}
	if page, failed := read(full, Object{"projectId": f.project, "resourceId": teamNote}); failed || page["audience"] != audienceTeam {
		t.Fatalf("a team read: %v", page)
	}
	for _, refused := range []struct {
		access string
		args   Object
	}{
		{full, Object{"projectId": f.project, "resourceId": filed, "audience": "team"}},
		{full, Object{"audience": "personal", "resourceId": bobs}},
		{full, Object{"projectId": f.project, "resourceId": bobs}},
		{full, Object{"audience": "personal", "resourceId": teamNote}},
		{teamOnly, Object{"audience": "personal", "resourceId": filed}},
		{teamOnly, Object{"projectId": f.project, "resourceId": filed}},
		{contextOnly, Object{"audience": "personal", "resourceId": session}},
		{full, Object{"audience": "personal", "resourceId": filed, "extra": true}},
	} {
		if page, failed := read(refused.access, refused.args); !failed {
			t.Fatalf("read %v: %v", refused.args, page)
		}
	}

	// The aliases return what the canonical tools return for personal items.
	aliasItems, _ := f.listed(full, "list_private_items", Object{})
	canonical, _ := f.listed(full, "search_resources", Object{"audience": "personal"})
	if !slices.Equal(listedIDs(aliasItems), listedIDs(canonical)) || len(aliasItems) != 4 {
		t.Fatalf("list_private_items %v, search_resources %v", listedIDs(aliasItems), listedIDs(canonical))
	}
	for _, item := range aliasItems {
		expectKeysPresent(t, item, "id", "kind", "title", "revision", "updatedAt", "projectId", "audience")
	}
	if page, _, failed := f.tool(full, "fetch_private_item", Object{"id": filed}); failed || page["audience"] != audiencePersonal || !strings.Contains(text(page["text"]), "filed under the project") {
		t.Fatalf("fetch_private_item: %v", page)
	}
	f.toolError(full, "fetch_private_item", Object{"id": bobs})
	// A paused account hides its Only me items from every connection.
	f.call(http.MethodPut, privateCloudSettingsPath, f.alice, Object{"allowMcpRead": false}, 200)
	sameIDs(t, "a paused account", search(full, Object{"projectId": f.project}), teamNote)
	f.toolError(full, "read_project_resource", Object{"audience": "personal", "resourceId": filed})
	for _, paused := range []struct {
		name    string
		args    Object
		message string
	}{
		{"search_resources", Object{"projectId": f.project, "audience": "personal"}, "Only me items are unavailable for this connection"},
		{"list_sessions", Object{"audience": "personal"}, "Only me items are unavailable for this connection"},
		{"list_skills", Object{"projectId": "none"}, "Project unavailable for this connection"},
	} {
		if message := f.toolError(full, paused.name, paused.args); message != paused.message {
			t.Fatalf("%s %v on a paused account: %s", paused.name, paused.args, message)
		}
	}
	// The alias is unavailable, as it was before.
	if refused := f.call(http.MethodPost, hostedMCPPath, full, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
		"params": Object{"name": "list_private_items", "arguments": Object{}}}, 200); refused["error"] == nil {
		t.Fatalf("list_private_items on a paused account: %v", refused)
	}
	f.call(http.MethodPut, privateCloudSettingsPath, f.alice, Object{"allowMcpRead": true}, 200)
	sameIDs(t, "a resumed account", search(full, Object{"projectId": f.project}), teamNote, filed, session)
}

func expectKeysPresent(t *testing.T, item Object, keys ...string) {
	t.Helper()
	for _, key := range keys {
		if _, ok := item[key]; !ok {
			t.Fatalf("item without %s: %v", key, item)
		}
	}
}

// A read or list that names a project needs one the connection can read,
// whatever the audience, before an Only me item is read in its place or
// listed. The author's own Only me items stay readable by ID and in
// account-wide lists, even filed under a project with Hosted MCP off.
func TestHostedMCPReadsNeedAReadableProject(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	full, _ := f.connect(f.alice, oneListTypes, []string{f.project, f.otherProject}, true, false)
	note := f.saveOnlyMe(f.alice, "memory", "Atlas filed note", Object{"text": "Atlas: filed under the other project"}, f.otherProject)
	skill := f.saveOnlyMe(f.alice, "skill", "Filed skill", Object{"files": []any{
		Object{"path": "SKILL.md", "content": "---\nname: filed\ndescription: Filed under the other project.\n---\n"}}}, f.otherProject)
	type toolCall struct {
		name string
		args Object
	}
	naming := func(project any) []toolCall {
		calls := []toolCall{}
		for _, audience := range []any{nil, audiencePersonal} {
			with := func(args Object) Object {
				args["projectId"] = project
				if audience != nil {
					args["audience"] = audience
				}
				return args
			}
			calls = append(calls, toolCall{"read_project_resource", with(Object{"resourceId": note})},
				toolCall{"fetch_resource", with(Object{"resourceId": note})},
				toolCall{"get_skill_file", with(Object{"resourceId": skill, "expectedRevision": 1, "path": "SKILL.md"})})
			if project, ok := project.(string); ok && validUUID(project) {
				for _, list := range []string{"search_resources", "list_skills", "list_sessions", "get_project_context"} {
					calls = append(calls, toolCall{list, with(Object{})})
				}
			}
		}
		if project, ok := project.(string); ok && validUUID(project) {
			calls = append(calls, toolCall{"list_private_items", Object{"projectId": project}})
		}
		return calls
	}
	for _, call := range naming(f.otherProject) {
		if _, message, failed := f.tool(full, call.name, call.args); failed {
			t.Fatalf("%s %v while the project is readable: %s", call.name, call.args, message)
		}
	}

	// The Owner turns Hosted MCP off for the project.
	f.exec("update orka.hosted_mcp_project_access set enabled=false,changed_at=now() where project_id=$1", f.otherProject)
	for _, project := range []any{f.otherProject, newID(), "none", 7} {
		for _, call := range naming(project) {
			if message := f.toolError(full, call.name, call.args); message != "Project unavailable for this connection" {
				t.Errorf("%s %v: %s", call.name, call.args, message)
			}
		}
	}
	for _, call := range []toolCall{
		{"read_project_resource", Object{"resourceId": note}},
		{"read_project_resource", Object{"audience": audiencePersonal, "resourceId": note}},
		{"fetch_private_item", Object{"id": note}},
		{"get_skill_file", Object{"audience": audiencePersonal, "resourceId": skill, "expectedRevision": 1, "path": "SKILL.md"}},
		{"get_private_skill_file", Object{"id": skill, "expectedRevision": 1, "path": "SKILL.md"}},
	} {
		if page, message, failed := f.tool(full, call.name, call.args); failed || !strings.Contains(text(page["text"]), "the other project") {
			t.Errorf("%s %v by ID alone: %v %s", call.name, call.args, page, message)
		}
	}
	items, _ := f.listed(full, "search_resources", Object{})
	sameIDs(t, "Only me items across the account", items, note, skill)
}

// A connection's data types limit an explicit kinds filter too: one granted
// sessions alone lists no memory of either audience.
func TestHostedMCPKindsFollowTheGrant(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	team, _ := f.push(f.alice, f.project, "memory", "content.md", "Atlas: a team memory")
	personal := f.saveOnlyMe(f.alice, "memory", "Atlas Only me note", Object{"text": "Atlas: an Only me memory"}, f.project)
	full, _ := f.connect(f.alice, oneListTypes, []string{f.project}, true, false)
	sessions, _ := f.connect(f.alice, []string{"sessions"}, []string{f.project}, true, false)
	memories := Object{"projectId": f.project, "kinds": []string{"memory"}}
	for _, args := range []Object{memories, {"kinds": []string{"memory"}}, merge(memories, Object{"audience": audiencePersonal}),
		merge(memories, Object{"audience": audienceTeam}), merge(memories, Object{"query": "Atlas"})} {
		// A list without a project holds Only me items alone.
		want := []string{team, personal}
		if _, named := args["projectId"]; !named || args["audience"] == audiencePersonal {
			want = []string{personal}
		} else if args["audience"] == audienceTeam {
			want = []string{team}
		}
		listed, _ := f.listed(full, "search_resources", args)
		sameIDs(t, fmt.Sprintf("memories with every type and %v", args), listed, want...)
		if listed, _ := f.listed(sessions, "search_resources", args); len(listed) != 0 {
			t.Fatalf("a connection to sessions alone listed memories with %v: %v", args, listedIDs(listed))
		}
	}
}

// Two accounts can hold Only me items with the same IDs, filed under a
// project both share. Each reads its own through every read tool and alias,
// and never the other's.
func TestHostedMCPOnlyMeItemsWithTheSameIDs(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	memory, session, skill := newID(), newID(), newID()
	names := map[string]string{f.alice: "Alice", f.bob: "Bob"}
	providers := map[string]string{f.alice: "codex", f.bob: "claude"}
	for _, user := range []string{f.alice, f.bob} {
		name := names[user]
		for id, item := range map[string]Object{
			memory: {"kind": "memory", "title": "Twin note of " + name, "content": Object{"text": "Twin: written by " + name}},
			session: {"kind": "session", "title": "Twin session of " + name, "content": Object{"format": cloudTranscriptFormat, "provider": providers[user],
				"turns": []Object{{"role": "user", "text": "Twin question from " + name}, {"role": "assistant", "text": "An answer for " + name}}}},
			skill: {"kind": "skill", "title": "Twin skill of " + name, "content": Object{"files": []any{
				Object{"path": "SKILL.md", "content": "---\nname: twin-" + strings.ToLower(name) + "\ndescription: Written by " + name + ".\n---\n"}}}},
		} {
			f.call(http.MethodPost, privateCloudItemsPath, user, merge(item, Object{"id": id, "projectId": f.otherProject}), 200)
		}
	}
	for _, user := range []string{f.alice, f.bob} {
		own, other := names[user], names[f.alice]
		if user == f.alice {
			other = names[f.bob]
		}
		access, _ := f.connect(user, oneListTypes, []string{f.otherProject}, true, false)
		// Each item is the caller's: it names them and never the other account.
		mine := func(what string, value any) {
			t.Helper()
			written := string(jsonBytes(value))
			if !strings.Contains(written, own) || strings.Contains(written, other) {
				t.Errorf("%s's %s: %s", own, what, written)
			}
		}
		for _, list := range []struct {
			name string
			args Object
			ids  []string
		}{
			{"search_resources", Object{"projectId": f.otherProject, "query": "twin"}, []string{memory, session, skill}},
			{"search_resources", Object{"query": "twin"}, []string{memory, session, skill}},
			{"search_resources", Object{"projectId": f.otherProject, "query": "answer"}, []string{session}},
			{"search_resources", Object{"projectId": f.otherProject, "kinds": []string{"session"}}, []string{session}},
			{"list_sessions", Object{"projectId": f.otherProject}, []string{session}},
			{"list_sessions", Object{}, []string{session}},
			{"get_project_context", Object{"projectId": f.otherProject}, []string{memory}},
			{"list_skills", Object{"projectId": f.otherProject}, []string{skill}},
			{"list_private_items", Object{}, []string{memory, session, skill}},
		} {
			items, _ := f.listed(access, list.name, list.args)
			sameIDs(t, fmt.Sprintf("%s's %s %v", own, list.name, list.args), items, list.ids...)
			for _, item := range items {
				if strings.EqualFold(text(item["id"]), session) && item["provider"] != nil && item["provider"] != providers[user] {
					t.Errorf("%s's session from %s: %v", own, list.name, item)
				}
				mine(list.name+" item", Object{"title": item["title"], "excerpt": item["excerpt"], "frontmatter": item["frontmatter"], "uri": item["uri"]})
			}
		}
		for _, read := range []struct {
			name string
			args Object
		}{
			{"read_project_resource", Object{"audience": audiencePersonal, "resourceId": memory}},
			{"read_project_resource", Object{"projectId": f.otherProject, "resourceId": memory}},
			{"read_project_resource", Object{"resourceId": session}},
			{"fetch_resource", Object{"audience": audiencePersonal, "resourceId": session}},
			{"fetch_resource", Object{"resourceId": skill}},
			{"get_skill_file", Object{"audience": audiencePersonal, "resourceId": skill, "path": "SKILL.md", "expectedRevision": 1}},
			{"get_skill_file", Object{"projectId": f.otherProject, "resourceId": skill, "path": "SKILL.md", "expectedRevision": 1}},
			{"fetch_private_item", Object{"id": memory}},
			{"fetch_private_item", Object{"id": session}},
			{"get_private_skill_file", Object{"id": skill, "path": "SKILL.md", "expectedRevision": 1}},
		} {
			page, message, failed := f.tool(access, read.name, read.args)
			if failed {
				t.Fatalf("%s's %s %v: %s", own, read.name, read.args, message)
			}
			mine(fmt.Sprintf("%s %v", read.name, read.args), Object{"title": page["title"], "text": page["text"]})
		}
	}
}

// A list in revision order reads each source a window of rows at a time.
// Pages that cross a window of either source list what one window would, in
// the same order, and a window of rows the caller can't read is passed over.
func TestHostedMCPOneListWindows(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.teamCompactSessions = true
	full, _ := f.connect(f.alice, oneListTypes, []string{f.project, f.otherProject}, true, false)
	teamOnly, _ := f.connect(f.alice, oneListTypes, []string{f.project, f.otherProject}, false, false)
	// Four Team items, then four Only me items, then four of each again, each
	// a minute after the last, so every run is longer than a lowered window.
	minute := 0
	place := func(team bool, id string) {
		at := time.Date(2026, 12, 1, 0, minute, 0, 0, time.UTC)
		minute++
		if team {
			f.exec("update orka.resources set payload=jsonb_set(payload,'{updatedAt}',to_jsonb($3::text)) where project_id=$1 and id=$2",
				f.project, id, at.Format("2006-01-02T15:04:05.000Z"))
			return
		}
		f.exec("update orka.private_cloud_items set updated_at=$3 where owner_id=$1 and id=$2", f.alice, id, at)
	}
	transcript := Object{"format": cloudTranscriptFormat, "provider": "codex", "turns": []Object{{"role": "user", "text": "Window question"}}}
	for run := range 4 {
		for range 4 {
			if run%2 == 0 {
				session, _ := f.shareSession(f.alice, f.project, "Window team session", "Team answer")
				place(true, session)
				memory, _ := f.push(f.alice, f.project, "memory", "content.md", "Window team note")
				place(true, memory)
			} else {
				place(false, f.saveOnlyMe(f.alice, "session", "Window Only me session", transcript, f.project))
				place(false, f.saveOnlyMe(f.alice, "memory", "Window Only me note", Object{"text": "Window note"}, f.project))
			}
		}
	}
	lists := []struct {
		name   string
		access string
		args   Object
	}{
		{"list_sessions", full, Object{"projectId": f.project}},
		{"get_project_context", full, Object{"projectId": f.project}},
		{"list_sessions", teamOnly, Object{"projectId": f.project}},
		{"get_project_context", teamOnly, Object{"projectId": f.project}},
	}
	runs := slices.Concat(slices.Repeat([]any{audiencePersonal}, 4), slices.Repeat([]any{audienceTeam}, 4),
		slices.Repeat([]any{audiencePersonal}, 4), slices.Repeat([]any{audienceTeam}, 4))
	whole := map[int][]string{}
	for i, list := range lists {
		items := f.everyPage(list.access, list.name, list.args, nil)
		audiences := []any{}
		for _, item := range items {
			audiences = append(audiences, item["audience"])
		}
		want := runs
		if list.access == teamOnly {
			want = slices.Repeat([]any{audienceTeam}, 8)
		}
		if !slices.Equal(audiences, want) {
			t.Fatalf("%s in one window: %v", list.name, audiences)
		}
		whole[i] = listedIDs(items)
	}

	defer func(window int) { listWindow = window }(listWindow)
	listWindow = 3
	for i, list := range lists {
		for _, limit := range []any{nil, 1, 2, 3, 4, 5} {
			args := list.args
			if limit != nil {
				if list.name == "get_project_context" {
					continue
				}
				args = merge(args, Object{"limit": limit})
			}
			if ids := listedIDs(f.everyPage(list.access, list.name, args, nil)); !slices.Equal(ids, whole[i]) {
				t.Fatalf("%s %v in windows of 3 listed %v, in one window %v", list.name, args, ids, whole[i])
			}
		}
	}

	// A window of sessions the caller can't read, between two the caller can.
	f.exec("update orka.projects set governed=true where id=$1", f.otherProject)
	older, _ := f.shareSession(f.bob, f.otherProject, "Readable older session", "Answer")
	for range 4 {
		hidden, _ := f.shareSession(f.bob, f.otherProject, "Hidden session", "Answer")
		f.exec("insert into orka.resource_access values($1,$2,$3,jsonb_build_object('mode','hidden'))", f.otherProject, hidden, f.alice)
	}
	newer, _ := f.shareSession(f.bob, f.otherProject, "Readable newer session", "Answer")
	for _, access := range []string{full, teamOnly} {
		for _, limit := range []int{1, 2, 20} {
			args := Object{"projectId": f.otherProject, "limit": limit}
			if ids := listedIDs(f.everyPage(access, "list_sessions", args, nil)); !slices.Equal(ids, []string{newer, older}) {
				t.Fatalf("list_sessions %v past a hidden window: %v", args, ids)
			}
		}
	}
}

// Both sources keep their own place in a page's cursor, so the union pages
// without repeating or skipping an item, even when items change between
// pages.
func TestHostedMCPOneListPaging(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.teamCompactSessions = true
	full, _ := f.connect(f.alice, oneListTypes, []string{f.project}, true, false)
	team, personal := []string{}, []string{}
	teamSessions, personalSessions := []string{}, []string{}
	note := func(i int) Object { return Object{"text": "Paging note " + string(rune('a'+i))} }
	transcript := func(answer string) Object {
		return Object{"format": cloudTranscriptFormat, "provider": "codex", "turns": []Object{{"role": "user", "text": "Paging"}, {"role": "assistant", "text": answer}}}
	}
	for i := range 5 {
		id, _ := f.push(f.alice, f.project, "memory", "content.md", "Paging team note")
		team = append(team, id)
		personal = append(personal, f.saveOnlyMe(f.alice, "memory", "Paging Only me note", note(i), f.project))
		session, _ := f.shareSession(f.alice, f.project, "Paging team session", "Team answer")
		teamSessions = append(teamSessions, session)
		personalSessions = append(personalSessions, f.saveOnlyMe(f.alice, "session", "Paging Only me session", transcript("Only me answer"), f.project))
		_ = i
	}
	for _, tool := range []struct {
		name  string
		args  Object
		items []string
	}{
		{"search_resources", Object{"projectId": f.project, "query": "paging", "kinds": []string{"memory"}}, append(append([]string{}, team...), personal...)},
		{"list_sessions", Object{"projectId": f.project}, append(append([]string{}, teamSessions...), personalSessions...)},
		{"list_private_items", Object{"kind": "memory"}, personal},
	} {
		// The same sequence at every page size.
		var sequence []string
		for _, limit := range []int{1, 2, 3, 50} {
			pages := f.everyPage(full, tool.name, merge(tool.args, Object{"limit": limit}), nil)
			ids := listedIDs(pages)
			if sequence == nil {
				sequence = ids
				sameIDs(t, tool.name, pages, tool.items...)
			} else if !slices.Equal(ids, sequence) {
				t.Fatalf("%s at limit %d listed %v, at limit 1 %v", tool.name, limit, ids, sequence)
			}
		}
	}
	// Team items keep their order, Only me items theirs, and each Only me item
	// comes before the first team item older than it. Listed times have
	// milliseconds, and an Only me item's place uses microseconds, so items
	// listed at the same time may come in either order.
	sessions := f.everyPage(full, "list_sessions", Object{"projectId": f.project}, nil)
	updated := func(item Object) time.Time {
		at, err := time.Parse(time.RFC3339Nano, text(item["updatedAt"]))
		if err != nil {
			t.Fatal(err)
		}
		return at
	}
	for i := 1; i < len(sessions); i++ {
		previous, current := sessions[i-1], sessions[i]
		switch {
		case previous["audience"] == audienceTeam && current["audience"] == audienceTeam && number(previous["revision"]) < number(current["revision"]),
			previous["audience"] == audiencePersonal && current["audience"] == audiencePersonal && updated(previous).Before(updated(current)),
			previous["audience"] == audienceTeam && current["audience"] == audiencePersonal && updated(current).After(updated(previous)),
			previous["audience"] == audiencePersonal && current["audience"] == audienceTeam && updated(previous).Before(updated(current)):
			t.Fatalf("sessions out of order: %v then %v", previous, current)
		}
	}

	// Between pages, an item already listed changes, one not yet listed
	// changes, and new items arrive. Every item that didn't change is listed
	// once, and no item twice.
	for _, tool := range []struct {
		name   string
		args   Object
		items  []string
		change func(id string)
		add    func()
	}{
		{"search_resources", Object{"projectId": f.project, "query": "paging", "kinds": []string{"memory"}, "limit": 2}, append(append([]string{}, team...), personal...),
			func(id string) {
				f.resaveOnlyMe(f.alice, id, "memory", "Paging Only me note", Object{"text": "Paging note changed " + id})
			},
			func() {
				f.saveOnlyMe(f.alice, "memory", "Paging late note", Object{"text": "Paging late"}, f.project)
				f.push(f.alice, f.project, "memory", "content.md", "Paging late team note")
			}},
		{"list_sessions", Object{"projectId": f.project, "limit": 2}, append(append([]string{}, teamSessions...), personalSessions...),
			func(id string) {
				f.resaveOnlyMe(f.alice, id, "session", "Paging Only me session", transcript("Changed "+id))
			},
			func() {
				f.saveOnlyMe(f.alice, "session", "Paging late session", transcript("Late"), f.project)
				f.shareSession(f.alice, f.project, "Paging late team session", "Late answer")
			}},
	} {
		changed := map[string]bool{}
		listedSoFar := map[string]bool{}
		var cursor any
		for page := 0; ; page++ {
			request := clone(tool.args)
			if cursor != nil {
				request["cursor"] = cursor
			}
			items, next := f.listed(full, tool.name, request)
			for _, id := range listedIDs(items) {
				if listedSoFar[id] {
					t.Fatalf("%s listed %s twice", tool.name, id)
				}
				listedSoFar[id] = true
			}
			if next == nil {
				break
			}
			cursor = next
			if page == 0 {
				// Change the first Only me item listed and the last one not yet listed.
				for _, item := range items {
					if item["audience"] == audiencePersonal {
						changed[strings.ToLower(text(item["id"]))] = true
						tool.change(text(item["id"]))
						break
					}
				}
				for i := len(tool.items) - 1; i >= 0; i-- {
					id := strings.ToLower(tool.items[i])
					if !listedSoFar[id] && slices.Contains(personal, tool.items[i]) || !listedSoFar[id] && slices.Contains(personalSessions, tool.items[i]) {
						changed[id] = true
						tool.change(tool.items[i])
						break
					}
				}
				tool.add()
			}
		}
		for _, id := range tool.items {
			id = strings.ToLower(id)
			if !changed[id] && !listedSoFar[id] {
				t.Fatalf("%s skipped %s", tool.name, id)
			}
		}
	}
	// A deleted item that issued the cursor doesn't break the next page.
	first, next := f.listed(full, "list_private_items", Object{"kind": "memory", "limit": 1})
	last := first[0]
	f.call(http.MethodDelete, privateCloudItemsPath+"/"+text(last["id"])+"?expectedRevision="+jsonNumber(last["revision"]), f.alice, nil, 200)
	rest, _ := f.listed(full, "list_private_items", Object{"kind": "memory", "cursor": next})
	if len(rest) == 0 || slices.Contains(listedIDs(rest), strings.ToLower(text(last["id"]))) {
		t.Fatalf("paging after a deleted item: %v", rest)
	}
	// A cursor from the alias before this change still resumes it.
	var stamp, id string
	if err := f.store.Pool.QueryRow(t.Context(), `select to_char(updated_at at time zone 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'), id::text
		from orka.private_cloud_items where owner_id=$1 and kind='memory' and content is not null order by updated_at desc, id desc limit 1`, f.alice).Scan(&stamp, &id); err != nil {
		t.Fatal(err)
	}
	legacy := base64.RawURLEncoding.EncodeToString([]byte(stamp + " " + id))
	after, _ := f.listed(full, "list_private_items", Object{"kind": "memory", "cursor": legacy})
	everything, _ := f.listed(full, "list_private_items", Object{"kind": "memory", "limit": 100})
	if !slices.Equal(listedIDs(after), listedIDs(everything)[1:]) {
		t.Fatalf("a legacy cursor resumed at %v, want %v", listedIDs(after), listedIDs(everything)[1:])
	}
	if _, cursor := f.listed(full, "list_private_items", Object{"kind": "memory", "limit": 1}); !strings.Contains(decodeLegacyCursor(t, cursor), " ") {
		t.Fatalf("the alias changed its cursor: %v", cursor)
	}
	legacyAt := func(stamp string) string { return base64.RawURLEncoding.EncodeToString([]byte(stamp + " " + id)) }
	for _, invalid := range []string{"not a cursor", legacyAt("yesterday"),
		// Times past year 9999, or before year 1, in UTC.
		legacyAt("9999-12-31T23:59:59-01:00"), legacyAt("0000-01-01T00:00:00+01:00"), legacyAt("0000-01-01T00:00:00Z")} {
		if message := f.toolError(full, "list_private_items", Object{"cursor": invalid}); message != "Invalid private cloud cursor" {
			t.Fatalf("cursor %q: %s", invalid, message)
		}
	}

	// A list in revision order refuses a crafted cursor before it reaches the
	// database. An Only me position is the time and ID the API wrote.
	union := func(cursor string) string { return base64.RawURLEncoding.EncodeToString([]byte(cursor)) }
	position := `"personal":{"at":"2026-01-01T00:00:00.000000Z","id":"` + newID() + `"}`
	for _, tool := range []string{"list_sessions", "get_project_context"} {
		f.listed(full, tool, Object{"projectId": f.project, "cursor": union(`{` + position + `}`)})
		for name, cursor := range map[string]string{
			"year 0":                union(`{"personal":{"at":"0000-01-01T00:00:00.000000Z","id":"` + newID() + `"}}`),
			"a +20:00 offset":       union(`{"personal":{"at":"2026-01-01T00:00:00.000000+20:00","id":"` + newID() + `"}}`),
			"an offset":             union(`{"personal":{"at":"2026-01-01T01:00:00.000000+01:00","id":"` + newID() + `"}}`),
			"milliseconds":          union(`{"personal":{"at":"2026-01-01T00:00:00.000Z","id":"` + newID() + `"}}`),
			"a bad UUID":            union(`{"personal":{"at":"2026-01-01T00:00:00.000000Z","id":"not-a-uuid"}}`),
			"an extra key":          union(`{` + position + `,"extra":1}`),
			"an extra position key": union(`{"personal":{"at":"2026-01-01T00:00:00.000000Z","id":"` + newID() + `","extra":1}}`),
			"over 1,024 bytes":      union(`{` + position + strings.Repeat(" ", 1024) + `}`),
		} {
			if message := f.toolError(full, tool, Object{"projectId": f.project, "cursor": cursor}); message != "Invalid page cursor" {
				t.Errorf("%s with %s: %s", tool, name, message)
			}
		}
	}

	// Captured context follows every Only me item, however new it is and
	// however old the item.
	f.exec(`update orka.private_cloud_items set updated_at='2000-01-01T00:00:00Z' where id=(select id from orka.private_cloud_items
		where owner_id=$1 and kind='memory' and content is not null order by updated_at limit 1)`, f.alice)
	captured, title := newID(), "2026-12-09T10-00-00-Test-captured_summary.md"
	body := []byte("thread_id: " + newID() + "\nrollout_path: /synthetic/rollout-2026-12-09.jsonl\n\nA captured summary")
	hash, err := f.store.Blobs.Put(f.project, body)
	if err != nil {
		t.Fatal(err)
	}
	f.exec("insert into orka.resources values($1,$2,$3,$4)", f.project, captured, 1000, Object{
		"kind": "memory", "source": "shared", "resourceId": captured, "projectId": f.project, "deleted": false, "owner": f.alice,
		"title": title, "logicalPath": "knowledge/" + captured + ".md", "revision": 1000,
		"updatedAt": time.Now().Add(time.Hour).UTC().Format("2006-01-02T15:04:05.000Z"),
		"files":     []Object{{"path": "content.md", "hash": hash, "size": len(body), "executable": false}},
		"memory":    Object{"topic": title, "provider": "codex", "scope": "", "supersedes": []string{}}})
	context := f.everyPage(full, "get_project_context", Object{"projectId": f.project}, nil)
	personalItem := func(item Object) bool { return item["audience"] == audiencePersonal }
	at := slices.IndexFunc(context, func(item Object) bool { return strings.EqualFold(text(item["id"]), captured) })
	if at < 0 || !slices.ContainsFunc(context[:at], personalItem) || slices.ContainsFunc(context[at:], personalItem) {
		t.Fatalf("captured context %s isn't after every Only me item: %v", captured, listedIDs(context))
	}
}

func decodeLegacyCursor(t *testing.T, cursor any) string {
	t.Helper()
	decoded, err := base64.RawURLEncoding.DecodeString(text(cursor))
	if err != nil {
		t.Fatalf("cursor %v: %v", cursor, err)
	}
	return string(decoded)
}

func jsonNumber(value any) string {
	return string(jsonBytes(value))
}

func TestHostedMCPSkillManifests(t *testing.T) {
	testHostedMCPSkillManifests(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPSkillManifests(t *testing.T) {
	testHostedMCPSkillManifests(t, newCLIFixture(t, "self-hosted"))
}

// list_skills describes every skill as the MCP skills extension will: a URI
// that never collides, the whole frontmatter, and per file a digest of the
// bytes get_skill_file serves and whether it is a script. It leaves out
// operating-system metadata, which get_skill_file doesn't serve, though
// snapshotHash still covers the stored manifest.
func testHostedMCPSkillManifests(t *testing.T, f *cliFixture) {
	full, _ := f.connect(f.alice, oneListTypes, []string{f.project}, true, false)
	skillMarkdown := "---\nname: release-check\ndescription: Checks a release before it ships.\nmetadata:\n  owner: platform\ntags: [release, ci]\n---\n# Release check\n"
	files := map[string]string{"SKILL.md": skillMarkdown, "scripts/check.sh": "#!/bin/sh\nmake check\n", "tools/report.py": "print('ok')\n",
		"references/guide.md": "Read the guide.\n", "assets/logo.png": "\x00\x01\x02binary",
		".DS_Store": "\x00\x00\x00\x01Bud1", "references/._guide.md": "AppleDouble"}
	metadata := []string{".DS_Store", "references/._guide.md"}
	manifests := map[string][]Object{}
	insert := func(source, logicalPath string, skill map[string]string) string {
		t.Helper()
		id := newID()
		manifest := []Object{}
		for _, path := range slices.Sorted(func(yield func(string) bool) {
			for path := range skill {
				if !yield(path) {
					return
				}
			}
		}) {
			hash, err := f.store.Blobs.Put(f.project, []byte(skill[path]))
			if err != nil {
				t.Fatal(err)
			}
			manifest = append(manifest, Object{"path": path, "hash": hash, "size": len(skill[path]), "executable": path == "tools/report.py"})
		}
		manifests[id] = manifest
		payload := Object{"kind": "skill", "resourceId": id, "projectId": f.project, "deleted": false, "owner": f.alice, "source": "shared",
			"logicalPath": logicalPath, "title": "Release check", "revision": 1, "updatedAt": stamp(), "files": manifest}
		if source != "" {
			payload["sourceId"] = source
		}
		f.exec("insert into orka.resources values($1,$2,1,$3)", f.project, id, payload)
		return id
	}
	first, second := newID(), newID()
	f.exec("insert into orka.project_sources(project_id,id,name) values($1,$2,'First'),($1,$3,'Second')", f.project, first, second)
	// Two repositories hold a skill at the same path, with the same name.
	firstSkill := insert(first, "skills/release-check", files)
	secondSkill := insert(second, "skills/release-check", files)
	unnamed := insert("", "skills/unnamed", map[string]string{"SKILL.md": "---\nname: Release Check\ndescription: Checks a release.\n---\n"})
	malformed := insert("", "skills/malformed", map[string]string{"SKILL.md": "---\nname: [release-check\n---\n"})
	oversized := insert("", "skills/oversized", map[string]string{"SKILL.md": "---\nname: oversized\ndescription: Too much.\npadding: " +
		strings.Repeat("x", skillFrontmatterLimit) + "\n---\n"})
	personalSkill := f.saveOnlyMe(f.alice, "skill", "Release check", Object{"files": []any{
		Object{"path": "SKILL.md", "content": skillMarkdown},
		Object{"path": "scripts/check.sh", "content": "#!/bin/sh\nmake check\n", "executable": true},
		Object{"path": "assets/logo.png", "content": base64.StdEncoding.EncodeToString([]byte("\x00\x01\x02binary")), "encoding": "base64"},
		Object{"path": ".DS_Store", "content": base64.StdEncoding.EncodeToString([]byte("\x00\x00\x00\x01Bud1")), "encoding": "base64"},
		Object{"path": "references/._guide.md", "content": "AppleDouble"},
	}}, f.project)

	skills, _ := f.listed(full, "list_skills", Object{"projectId": f.project})
	sameIDs(t, "skills", skills, firstSkill, secondSkill, unnamed, malformed, oversized, personalSkill)
	byID := map[string]Object{}
	for _, skill := range skills {
		byID[strings.ToLower(text(skill["id"]))] = skill
	}
	uris := map[string]bool{}
	for id, root := range map[string]string{firstSkill: "skill://" + f.project + "/" + firstSkill, secondSkill: "skill://" + f.project + "/" + secondSkill,
		personalSkill: "skill://personal/" + personalSkill} {
		skill := byID[id]
		uri := text(skill["uri"])
		if uri != root+"/release-check/SKILL.md" || uris[uri] {
			t.Fatalf("skill %s URI %q", id, uri)
		}
		uris[uri] = true
		var frontmatter any
		if err := json.Unmarshal(jsonBytes(skill["frontmatter"]), &frontmatter); err != nil ||
			!slices.Equal(stringsOf(field(frontmatter, "tags")), []string{"release", "ci"}) || field(field(frontmatter, "metadata"), "owner") != "platform" || field(frontmatter, "name") != "release-check" {
			t.Fatalf("skill %s frontmatter %v", id, skill["frontmatter"])
		}
		want := audienceTeam
		if id == personalSkill {
			want = audiencePersonal
		}
		if skill["audience"] != want || number(skill["revision"]) != 1 || text(skill["snapshotHash"]) == "" ||
			want == audienceTeam && skill["snapshotHash"] != skillSnapshotHash(manifests[id]) {
			t.Fatalf("skill %s: %v", id, skill)
		}
		listed := array(skill["files"])
		served := 3
		if want == audienceTeam {
			served = len(files) - len(metadata)
		}
		if len(listed) != served || slices.ContainsFunc(listed, func(file any) bool { return slices.Contains(metadata, text(field(file, "path"))) }) {
			t.Fatalf("skill %s files: %v", id, listed)
		}
		// Neither audience serves metadata.
		for _, path := range metadata {
			args := Object{"resourceId": id, "path": path, "expectedRevision": 1}
			refusal := "Skill file unavailable"
			if want == audienceTeam {
				args["projectId"] = f.project
			} else {
				args["audience"], refusal = audiencePersonal, "Private skill file unavailable"
			}
			if message := f.toolError(full, "get_skill_file", args); message != refusal {
				t.Fatalf("get_skill_file %v: %s", args, message)
			}
		}
		// Each digest matches the bytes get_skill_file serves.
		for _, file := range array(skill["files"]) {
			path := text(field(file, "path"))
			args := Object{"resourceId": id, "path": path, "expectedRevision": 1}
			if want == audienceTeam {
				args["projectId"] = f.project
			} else {
				args["audience"] = audiencePersonal
			}
			served, message, failed := f.tool(full, "get_skill_file", args)
			if failed || served["audience"] != want {
				t.Fatalf("get_skill_file %v: %v %s", args, served, message)
			}
			data := []byte(text(served["text"]))
			if served["encoding"] == "base64" {
				data, _ = base64.StdEncoding.DecodeString(text(served["data"]))
			}
			if bytesHash(data) != field(file, "sha256") || field(file, "sha256") != field(file, "hash") || len(data) != int(number(field(file, "size"))) {
				t.Fatalf("skill %s file %s: manifest %v, served %d bytes", id, path, file, len(data))
			}
			script := path == "scripts/check.sh" || path == "tools/report.py"
			if field(file, "script") != script {
				t.Fatalf("skill %s file %s script %v", id, path, field(file, "script"))
			}
		}
	}
	// Reading an Only me skill gives the manifest that list_skills does.
	read, message, failed := f.tool(full, "read_project_resource", Object{"audience": audiencePersonal, "resourceId": personalSkill})
	if failed || len(array(read["files"])) != 3 || read["snapshotHash"] != byID[personalSkill]["snapshotHash"] ||
		slices.ContainsFunc(array(read["files"]), func(file any) bool { return slices.Contains(metadata, text(field(file, "path"))) }) {
		t.Fatalf("read_project_resource of an Only me skill: %v %s", read, message)
	}
	if skill := byID[unnamed]; skill["uri"] != nil || field(skill["frontmatter"], "name") != "Release Check" {
		t.Fatalf("a skill with an invalid name: %v", skill)
	}
	for _, id := range []string{malformed, oversized} {
		if skill := byID[id]; skill["uri"] != nil || skill["frontmatter"] != nil || len(array(skill["files"])) != 1 {
			t.Fatalf("a skill with unusable frontmatter: %v", skill)
		}
	}
	// A SKILL.md that isn't text, here with a NUL in its body, has no
	// frontmatter in either audience, whichever is listed first.
	nul := "---\nname: nul-body\ndescription: A body with a NUL.\n---\n" + newID() + "\x00\n"
	teamNUL := insert("", "skills/nul-body", map[string]string{"SKILL.md": nul})
	personalNUL := f.saveOnlyMe(f.alice, "skill", "NUL body", Object{"files": []any{Object{"path": "SKILL.md", "content": nul}}}, f.project)
	for _, audience := range []string{audiencePersonal, audienceTeam} {
		listed := f.everyPage(full, "list_skills", Object{"projectId": f.project, "audience": audience}, nil)
		found := 0
		for _, skill := range listed {
			if id := strings.ToLower(text(skill["id"])); id == teamNUL || id == personalNUL {
				found++
				if skill["frontmatter"] != nil || skill["uri"] != nil {
					t.Fatalf("a SKILL.md with a NUL listed with frontmatter: %v", skill)
				}
			}
		}
		if found != 1 {
			t.Fatalf("%s skills with a NUL: %d", audience, found)
		}
	}
	// A team member reading the skill files pins the revision, and so does an
	// Only me reader.
	stale := Object{"audience": audiencePersonal, "resourceId": personalSkill, "path": "SKILL.md", "expectedRevision": 2}
	if message := f.toolError(full, "get_skill_file", stale); !strings.Contains(message, "changed") {
		t.Fatalf("a stale Only me skill read: %s", message)
	}
	f.resaveOnlyMe(f.alice, personalSkill, "skill", "Release check", Object{"files": []any{Object{"path": "SKILL.md", "content": skillMarkdown + "\nChanged.\n"}}})
	if message := f.toolError(full, "get_skill_file", merge(stale, Object{"expectedRevision": 1})); !strings.Contains(message, "changed") {
		t.Fatalf("an old revision of an Only me skill was served: %s", message)
	}
	if served, _, failed := f.tool(full, "get_skill_file", stale); failed || !strings.Contains(text(served["text"]), "Changed.") {
		t.Fatalf("the current revision of an Only me skill: %v", served)
	}
	// The alias reads the same file.
	if served, _, failed := f.tool(full, "get_private_skill_file", Object{"id": personalSkill, "path": "SKILL.md", "expectedRevision": 2}); failed ||
		!strings.Contains(text(served["text"]), "Changed.") || served["audience"] != audiencePersonal {
		t.Fatalf("get_private_skill_file: %v", served)
	}
	// Saves refuse a skill file over 1 MB. One stored before that isn't served,
	// as a team skill's isn't.
	large := f.saveOnlyMe(f.alice, "skill", "Large skill", Object{"files": []any{Object{"path": "SKILL.md", "content": "# Large\n"}}}, f.project)
	plain := jsonBytes(Object{"files": []any{Object{"path": "SKILL.md", "content": "# Large\n"}, Object{"path": "data.txt", "content": strings.Repeat("x", 1_000_001)}}})
	compressed, err := encodePrivateCloudContent(plain)
	if err != nil {
		t.Fatal(err)
	}
	f.exec("update orka.private_cloud_items set content=$3, content_bytes=$4, content_hash=$5 where owner_id=$1 and id=$2",
		f.alice, large, compressed, len(plain), bytesHash(plain))
	for name, args := range map[string]Object{
		"get_skill_file":         {"audience": audiencePersonal, "resourceId": large, "path": "data.txt", "expectedRevision": 1},
		"get_private_skill_file": {"id": large, "path": "data.txt", "expectedRevision": 1},
	} {
		if message := f.toolError(full, name, args); message != "Skill file unavailable" {
			t.Fatalf("%s served a file over 1 MB: %s", name, message)
		}
	}
}
