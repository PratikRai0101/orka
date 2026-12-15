package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"strings"
	"testing"
)

// oneSpaceFixture serves the managed API against a real database. Each bearer
// token is the account ID, as in the other HTTP tests of this package.
type oneSpaceFixture struct {
	t     *testing.T
	store *Store
	api   *API
}

func newOneSpaceFixture(t *testing.T) oneSpaceFixture {
	t.Helper()
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for PostgreSQL-backed one space tests")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://example.test", dashboardKey: "one-space-test-bridge"}, "")
	api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	return oneSpaceFixture{t, store, api}
}

func (f oneSpaceFixture) run(fn func(*Queries)) {
	f.t.Helper()
	if _, err := f.store.transaction(f.t.Context(), func(q *Queries) any {
		fn(q)
		return nil
	}); err != nil {
		f.t.Fatal(err)
	}
}

func (f oneSpaceFixture) request(method, path, user string, body any, status int) Object {
	f.t.Helper()
	return object(f.requestAny(method, path, user, body, status))
}

func (f oneSpaceFixture) requestAny(method, path, user string, body any, status int) any {
	f.t.Helper()
	r := httptest.NewRequestWithContext(f.t.Context(), method, path, bytes.NewReader(jsonBytes(body)))
	if user != "" {
		r.Header.Set("Authorization", "Bearer "+user)
		r.Header.Set("X-Orka-Governance", "1")
	}
	if strings.HasPrefix(path, dashboardBridgePrefix) {
		r.Header.Set("X-Orka-Dashboard-Key", f.api.Settings.dashboardKey)
	}
	res := httptest.NewRecorder()
	f.api.ServeHTTP(res, r)
	if res.Code != status {
		f.t.Fatalf("%s %s status %d, want %d: %s", method, path, res.Code, status, res.Body.String())
	}
	parsed, err := decode(res.Body.Bytes())
	if err != nil {
		f.t.Fatal(err)
	}
	return parsed
}

func (f oneSpaceFixture) save(user string, write Object, status int) Object {
	f.t.Helper()
	return f.request(http.MethodPost, privateCloudItemsPath, user, write, status)
}

// listed returns the IDs of the caller's items for a list query.
func (f oneSpaceFixture) listed(user, query string) []string {
	f.t.Helper()
	ids := []string{}
	for _, item := range array(f.request(http.MethodGet, privateCloudItemsPath+query, user, nil, 200)["items"]) {
		ids = append(ids, text(field(item, "id")))
	}
	return ids
}

func (f oneSpaceFixture) governance(user, action string, input Object, status int) Object {
	f.t.Helper()
	return f.request(http.MethodPost, "/v2/governance/action", user, Object{"action": action, "input": input}, status)
}

func privateNote(id, title string, extra Object) Object {
	return merge(Object{"id": id, "kind": "plan", "title": title, "content": Object{"text": "# " + title + "\n"}}, extra)
}

func TestOneSpacePrivateItemsBelongToProjects(t *testing.T) {
	f := newOneSpaceFixture(t)
	owner, author, outsider := newID(), newID(), newID()
	var project, elsewhere string
	f.run(func(q *Queries) {
		project, _ = f.store.createProject(q, owner, "One space", true, nil, nil, false)
		elsewhere, _ = f.store.createProject(q, owner, "Owner only", false, nil, nil, false)
		q.Exec("insert into orka.members values($1,$2,'member')", project, author)
	})
	t.Cleanup(func() {
		_, _ = f.store.Pool.Exec(context.WithoutCancel(t.Context()), "delete from orka.projects where id=any($1::uuid[])", []string{project, elsewhere})
	})
	if number(f.request(http.MethodGet, "/v2/instance", "", nil, 200)[oneSpaceCapability]) != 1 ||
		number(f.request(http.MethodGet, "/v2/projects/capabilities", author, nil, 200)[oneSpaceCapability]) != 1 {
		t.Fatal("the managed service did not advertise one space")
	}

	filed, unfiled := newID(), newID()
	if saved := f.save(author, privateNote(filed, "Filed plan", Object{"projectId": project}), 200); !strings.EqualFold(text(saved["projectId"]), project) {
		t.Fatalf("saved item lost its project: %v", saved)
	}
	// An app that predates projects on private items names none.
	if saved := f.save(author, privateNote(unfiled, "Earlier plan", nil), 200); saved["projectId"] != nil {
		t.Fatalf("an unnamed save gained a project: %v", saved)
	}
	f.save(author, privateNote(newID(), "Bad project", Object{"projectId": "not-a-project"}), 400)
	if refused := f.save(author, privateNote(newID(), "Not mine", Object{"projectId": elsewhere}), 403); refused["code"] != string(deniedNotMember) {
		t.Fatalf("saving into another team's project: %v", refused)
	}
	if refused := f.save(author, privateNote(newID(), "Missing", Object{"projectId": newID()}), 403); refused["code"] != string(deniedNotMember) {
		t.Fatalf("a missing project is distinguishable: %v", refused)
	}

	t.Run("lists filter by project and by no project", func(t *testing.T) {
		if got := f.listed(author, ""); len(got) != 2 {
			t.Fatalf("all items: %v", got)
		}
		if got := f.listed(author, "?projectId="+project); len(got) != 1 || got[0] != filed {
			t.Fatalf("project items: %v", got)
		}
		if got := f.listed(author, "?projectId="+privateCloudNoProject); len(got) != 1 || got[0] != unfiled {
			t.Fatalf("items in no project: %v", got)
		}
		f.request(http.MethodGet, privateCloudItemsPath+"?projectId=everything", author, nil, 400)
		read := f.request(http.MethodGet, privateCloudItemsPath+"/"+filed, author, nil, 200)
		if !strings.EqualFold(text(read["projectId"]), project) || read["projectName"] != "One space" {
			t.Fatalf("a read item does not name its project: %v", read)
		}
	})

	t.Run("items of an archived project count as in no project", func(t *testing.T) {
		var archived string
		f.run(func(q *Queries) {
			archived, _ = f.store.createProject(q, owner, "Archived later", false, nil, nil, false)
			q.Exec("insert into orka.members values($1,$2,'member')", archived, author)
		})
		t.Cleanup(func() {
			_, _ = f.store.Pool.Exec(context.WithoutCancel(t.Context()), "delete from orka.projects where id=$1", archived)
		})
		id := newID()
		f.save(author, privateNote(id, "Archived plan", Object{"projectId": archived}), 200)
		f.run(func(q *Queries) { q.Exec("update orka.projects set archived_at=now() where id=$1", archived) })
		if got := f.listed(author, "?projectId="+archived); len(got) != 0 {
			t.Fatalf("an archived project lists items: %v", got)
		}
		if got := f.listed(author, "?projectId="+privateCloudNoProject); !includes(got, id) {
			t.Fatalf("an archived project's item is not in the personal space: %v", got)
		}
		if read := f.request(http.MethodGet, privateCloudItemsPath+"/"+id, author, nil, 200); read["projectName"] != nil {
			t.Fatalf("an archived project is named: %v", read)
		}
		f.request(http.MethodDelete, privateCloudItemsPath+"/"+id+"?expectedRevision=1", author, nil, 200)
	})

	t.Run("nobody else reads an Only me item, the Owner included", func(t *testing.T) {
		for _, other := range []string{owner, outsider} {
			f.request(http.MethodGet, privateCloudItemsPath+"/"+filed, other, nil, 404)
			f.request(http.MethodGet, privateCloudItemsPath+"/"+filed+"?metadata=1", other, nil, 404)
			f.request(http.MethodDelete, privateCloudItemsPath+"/"+filed+"?expectedRevision=1", other, nil, 404)
			if got := f.listed(other, "?projectId="+project); len(got) != 0 {
				t.Fatalf("%s listed another account's items: %v", other, got)
			}
		}
		pulled := f.request(http.MethodGet, "/v2/sync/pull?projectId="+project+"&cursor=0&governance=1", owner, nil, 200)
		if strings.Contains(string(jsonBytes(pulled)), filed) {
			t.Fatal("a team pull carried an Only me item")
		}
	})

	t.Run("filing an earlier item changes neither its revision nor its place", func(t *testing.T) {
		before := f.request(http.MethodGet, privateCloudItemsPath+"/"+unfiled+"?metadata=1", author, nil, 200)
		assign := func(user, target string, ids []string, status int) Object {
			t.Helper()
			return f.request(http.MethodPost, privateCloudProjectsPath, user, Object{"projectId": target, "ids": ids}, status)
		}
		assign(author, elsewhere, []string{unfiled}, 403)
		assign(author, project, []string{}, 400)
		assign(author, project, []string{"not-an-id"}, 400)
		if result := assign(owner, project, []string{unfiled}, 200); number(result["updated"]) != 0 {
			t.Fatalf("another account filed the item: %v", result)
		}
		if result := assign(author, project, []string{unfiled, filed, newID()}, 200); number(result["updated"]) != 1 {
			t.Fatalf("filed %v items, want 1", result["updated"])
		}
		if result := assign(author, project, []string{unfiled}, 200); number(result["updated"]) != 0 {
			t.Fatalf("a repeat filed the item again: %v", result)
		}
		after := f.request(http.MethodGet, privateCloudItemsPath+"/"+unfiled+"?metadata=1", author, nil, 200)
		if !strings.EqualFold(text(after["projectId"]), project) || number(after["revision"]) != number(before["revision"]) ||
			after["updatedAt"] != before["updatedAt"] {
			t.Fatalf("filing changed the item: before %v, after %v", before, after)
		}
		// The route is the app's, not the Dashboard's.
		f.request(http.MethodPost, dashboardBridgePrefix+privateCloudProjectsPath, author, Object{"projectId": project, "ids": []string{unfiled}}, 404)
	})

	t.Run("an identical save files an earlier item without a new revision", func(t *testing.T) {
		id := newID()
		f.save(author, privateNote(id, "Tagged on re-save", nil), 200)
		saved := f.save(author, privateNote(id, "Tagged on re-save", Object{"projectId": project, "expectedRevision": 1}), 200)
		if !strings.EqualFold(text(saved["projectId"]), project) || number(saved["revision"]) != 1 {
			t.Fatalf("re-save: %v", saved)
		}
		// A later save from an older app names no project and keeps the stored one.
		saved = f.save(author, privateNote(id, "Edited by an older app", Object{"expectedRevision": 1}), 200)
		if !strings.EqualFold(text(saved["projectId"]), project) || number(saved["revision"]) != 2 {
			t.Fatalf("an unnamed update lost the project: %v", saved)
		}
	})

	t.Run("only the Owner turns Only me saving off, and it stops saves", func(t *testing.T) {
		setting := func(user string) any {
			t.Helper()
			for _, row := range array(f.requestAny(http.MethodGet, "/v2/projects", user, nil, 200)) {
				if strings.EqualFold(text(field(row, "id")), project) {
					return field(row, "privateSaving")
				}
			}
			t.Fatal("the project is missing from the catalog")
			return nil
		}
		if setting(author) != true {
			t.Fatalf("Only me saving is not on by default: %v", setting(author))
		}
		f.governance(author, "private-saving", Object{"projectId": project, "enabled": false}, 403)
		f.governance(owner, "private-saving", Object{"projectId": project}, 400)
		for range 2 {
			if result := f.governance(owner, "private-saving", Object{"projectId": project, "enabled": false}, 200); result["privateSaving"] != false {
				t.Fatalf("switch result: %v", result)
			}
		}
		var logged int
		if err := f.store.Pool.QueryRow(t.Context(), `select count(*) from orka.management_logs
			where project_id=$1 and payload->>'action'='project.private_saving_set'`, project).Scan(&logged); err != nil || logged != 1 {
			t.Fatalf("logged %d switch changes, want 1 (%v)", logged, err)
		}
		if setting(author) != false {
			t.Fatal("members cannot see that saving is off")
		}
		if refused := f.save(author, privateNote(newID(), "Refused", Object{"projectId": project}), 403); refused["code"] != "private_saving_disabled" {
			t.Fatalf("a new save was not refused: %v", refused)
		}
		// An older app does not name the project. The stored project still decides.
		if refused := f.save(author, privateNote(filed, "Refused edit", Object{"expectedRevision": 1}), 403); refused["code"] != "private_saving_disabled" {
			t.Fatalf("an unnamed update was not refused: %v", refused)
		}
		// Items already saved stay readable and removable. An item saved in no
		// project can't be filed into this one instead.
		f.request(http.MethodGet, privateCloudItemsPath+"/"+filed, author, nil, 200)
		late := newID()
		f.save(author, privateNote(late, "Saved elsewhere", nil), 200)
		if refused := f.request(http.MethodPost, privateCloudProjectsPath, author, Object{"projectId": project, "ids": []string{late}}, 403); refused["code"] != "private_saving_disabled" {
			t.Fatalf("filing while saving is off: %v", refused)
		}
		if got := f.listed(author, "?projectId="+privateCloudNoProject); !includes(got, late) {
			t.Fatalf("a refused filing moved the item: %v", got)
		}
		f.request(http.MethodDelete, privateCloudItemsPath+"/"+late+"?expectedRevision=1", author, nil, 200)
		// The switch is a project setting. It does not need resource permissions.
		if result := f.governance(owner, "private-saving", Object{"projectId": elsewhere, "enabled": false}, 200); result["privateSaving"] != false {
			t.Fatalf("switch in a project without permissions: %v", result)
		}
		f.save(owner, privateNote(newID(), "Refused for the Owner too", Object{"projectId": elsewhere}), 403)
		f.governance(owner, "private-saving", Object{"projectId": elsewhere, "enabled": true}, 200)
		f.save(owner, privateNote(newID(), "Saved again", Object{"projectId": elsewhere}), 200)
	})

	t.Run("an author keeps their items after leaving the project", func(t *testing.T) {
		var policyRevision int64
		if err := f.store.Pool.QueryRow(t.Context(), "select policy_revision from orka.projects where id=$1", project).Scan(&policyRevision); err != nil {
			t.Fatal(err)
		}
		f.governance(owner, "remove-member", Object{"projectId": project, "userId": author, "expectedPolicyRevision": policyRevision}, 200)
		read := f.request(http.MethodGet, privateCloudItemsPath+"/"+filed, author, nil, 200)
		if read["projectName"] != nil || field(read["content"], "text") != "# Filed plan\n" {
			t.Fatalf("after leaving: %v", read)
		}
		if got := f.listed(author, "?projectId="+privateCloudNoProject); !includes(got, filed) || !includes(got, unfiled) {
			t.Fatalf("items of a left project are not in the personal space: %v", got)
		}
		if got := f.listed(author, "?projectId="+project); len(got) != 0 {
			t.Fatalf("a left project still lists items: %v", got)
		}
		// Saving is still off in that project, but it no longer governs this account.
		if saved := f.save(author, privateNote(filed, "Edited after leaving", Object{"expectedRevision": 1}), 200); number(saved["revision"]) != 2 {
			t.Fatalf("the author could not edit a kept item: %v", saved)
		}
		if refused := f.save(author, privateNote(filed, "Back into the project", Object{"expectedRevision": 2, "projectId": project}), 403); refused["code"] != string(deniedNotMember) {
			t.Fatalf("a former member filed into the project: %v", refused)
		}
		f.request(http.MethodGet, privateCloudItemsPath+"/"+filed, owner, nil, 404)
	})

	t.Run("a purged project leaves the items with their author", func(t *testing.T) {
		f.run(func(q *Queries) { q.Exec("delete from orka.projects where id=$1", project) })
		kept := f.request(http.MethodGet, privateCloudItemsPath+"/"+filed+"?metadata=1", author, nil, 200)
		if kept["projectId"] != nil || kept["title"] != "Edited after leaving" {
			t.Fatalf("after the purge: %v", kept)
		}
	})
}

func TestOneSpacePublishingLeavesOneItem(t *testing.T) {
	f := newOneSpaceFixture(t)
	owner, author, teammate := newID(), newID(), newID()
	device := map[string]string{owner: newID(), author: newID(), teammate: newID()}
	var open, reviewed string
	f.run(func(q *Queries) {
		open, _ = f.store.createProject(q, owner, "Open project", false, nil, nil, false)
		reviewed, _ = f.store.createProject(q, owner, "Reviewed project", true, nil, nil, false)
		q.Exec("insert into orka.members values($1,$2,'member'),($1,$3,'member'),($4,$2,'member')", open, author, teammate, reviewed)
		for _, class := range []string{"plan", "session"} {
			q.Exec("insert into orka.member_policy values($1,$2,$3,$4)", reviewed, author, class, Object{"mode": "suggest", "create": "suggest", "canShare": false})
		}
		for user, id := range device {
			f.store.device(q, user, id, "Fixture", nil)
		}
	})
	t.Cleanup(func() {
		_, _ = f.store.Pool.Exec(context.WithoutCancel(t.Context()), "delete from orka.projects where id=any($1::uuid[])", []string{open, reviewed})
	})
	team := func(project, id string) Object {
		t.Helper()
		var resource Object
		f.run(func(q *Queries) { resource = f.store.resource(q, project, id) })
		return resource
	}
	publish := func(kind, project, user, id, body string, deleted bool) Object {
		t.Helper()
		files := []any{}
		if !deleted {
			f.run(func(q *Queries) {
				hash := f.store.putBlob(q, project, []byte(body))
				q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, hash, len(body))
				q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, hash, user)
				path := "content.md"
				if kind == "session" {
					path = "session.jsonl"
				}
				files = append(files, Object{"path": path, "hash": hash, "size": len(body), "executable": false})
			})
		}
		return Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device[user], "baseRevision": number(team(project, id)["revision"]), "resource": Object{
			"resourceId": id, "kind": kind, "source": "codex", "logicalPath": "codex/" + id + ".md", "title": "Shared " + kind, "deleted": deleted, "files": files,
		}}
	}
	change := func(project, user, id, body string, deleted bool) Object {
		t.Helper()
		return publish("plan", project, user, id, body, deleted)
	}
	metadata := func(user, id string, status int) Object {
		t.Helper()
		return f.request(http.MethodGet, privateCloudItemsPath+"/"+id+"?metadata=1", user, nil, status)
	}
	suggest := func(proposed Object) {
		t.Helper()
		submitted := f.request(http.MethodPost, "/v2/sharing/selected", author, proposed, 200)
		if submitted["status"] != "approval_required" || team(reviewed, text(field(proposed["resource"], "resourceId"))) != nil {
			t.Fatalf("the suggestion was not held for review: %v", submitted)
		}
	}
	approve := func(proposed Object) {
		t.Helper()
		request := Object{"projectId": reviewed, "id": proposed["id"]}
		status := object(f.governance(owner, "request", request, 200)["request"])
		f.governance(owner, "decide", merge(request, Object{
			"decision": "approve", "previewHash": status["previewHash"], "expectedPolicyRevision": status["policyRevision"],
		}), 200)
		if shared := team(reviewed, text(field(proposed["resource"], "resourceId"))); shared == nil || shared["owner"] != author {
			t.Fatalf("approval did not publish the author's item: %v", shared)
		}
	}
	session := func(id, text string, extra Object) Object {
		return merge(Object{"id": id, "kind": "session", "title": "Release review", "content": Object{
			"format": "orka-transcript-v1", "provider": "codex", "includeToolCalls": false,
			"turns": []any{Object{"role": "user", "text": text}},
		}}, extra)
	}

	t.Run("a direct publish retires the author's private item", func(t *testing.T) {
		id := newID()
		f.save(author, privateNote(id, "Mine first", Object{"projectId": open}), 200)
		// The item ID excludes the author, so a teammate can hold their own version.
		f.save(teammate, privateNote(id, "Teammate's version", Object{"projectId": open}), 200)
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, id, "# Mine first\n", false), 200)
		if shared := team(open, id); shared == nil || flag(shared["deleted"]) || shared["owner"] != author {
			t.Fatalf("the team does not hold the item: %v", shared)
		}
		if retired := metadata(author, id, 200); !flag(retired["deleted"]) || number(retired["revision"]) != 2 {
			t.Fatalf("the author still has a private item: %v", retired)
		}
		f.request(http.MethodGet, privateCloudItemsPath+"/"+id, author, nil, 404)
		if got := f.listed(author, "?projectId="+open); includes(got, id) {
			t.Fatal("the published item is still listed as Only me")
		}
		if kept := metadata(teammate, id, 200); flag(kept["deleted"]) || kept["title"] != "Teammate's version" {
			t.Fatalf("a teammate's own item was retired: %v", kept)
		}

		// The author may save a private copy of a team item. Later team
		// revisions, the author's included, leave that copy alone.
		f.save(author, privateNote(id, "Stale", Object{"projectId": open}), 409)
		if copied := f.save(author, privateNote(id, "My copy", Object{"projectId": open, "expectedRevision": 2}), 200); number(copied["revision"]) != 3 {
			t.Fatalf("private copy: %v", copied)
		}
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, id, "# My copy\n", false), 200)
		f.request(http.MethodPost, "/v2/sync/push", teammate, change(open, teammate, id, "# Shared, edited again\n", false), 200)
		if copied := metadata(author, id, 200); flag(copied["deleted"]) || copied["title"] != "My copy" || number(copied["revision"]) != 3 {
			t.Fatalf("a later team revision removed the private copy: %v", copied)
		}
		if number(team(open, id)["revision"]) < 3 {
			t.Fatal("the team revisions were not accepted")
		}

		// Removing the item from the team and sharing it again is a new publish.
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, id, "", true), 200)
		if copied := metadata(author, id, 200); flag(copied["deleted"]) {
			t.Fatalf("removing the team item removed the private copy: %v", copied)
		}
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, id, "# My copy\n", false), 200)
		if retired := metadata(author, id, 200); !flag(retired["deleted"]) {
			t.Fatalf("sharing again kept two items: %v", retired)
		}
	})

	t.Run("a publish keeps a private item it doesn't hold", func(t *testing.T) {
		edited, elsewhere, personal := newID(), newID(), newID()
		f.save(author, privateNote(edited, "Edited since", Object{"projectId": open}), 200)
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, edited, "# An older text\n", false), 200)
		if kept := metadata(author, edited, 200); flag(kept["deleted"]) || kept["title"] != "Edited since" {
			t.Fatalf("a publish removed text it does not hold: %v", kept)
		}
		f.save(author, privateNote(elsewhere, "Filed elsewhere", Object{"projectId": reviewed}), 200)
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, elsewhere, "# Filed elsewhere\n", false), 200)
		if kept := metadata(author, elsewhere, 200); flag(kept["deleted"]) {
			t.Fatalf("a publish in one project removed an item filed under another: %v", kept)
		}
		f.save(author, privateNote(personal, "In no project", nil), 200)
		f.request(http.MethodPost, "/v2/sync/push", author, change(open, author, personal, "# In no project\n", false), 200)
		if retired := metadata(author, personal, 200); !flag(retired["deleted"]) {
			t.Fatalf("a publish kept an identical item from no project: %v", retired)
		}
	})

	t.Run("a suggestion retires the private item only once it is approved", func(t *testing.T) {
		id := newID()
		f.save(author, privateNote(id, "Awaiting review", Object{"projectId": reviewed}), 200)
		// The approver holds an item with the same ID. Approval must not touch it.
		f.save(owner, privateNote(id, "Approver's own", Object{"projectId": reviewed}), 200)
		proposed := change(reviewed, author, id, "# Awaiting review\n", false)
		suggest(proposed)
		if pending := metadata(author, id, 200); flag(pending["deleted"]) {
			t.Fatal("a pending suggestion removed the private item")
		}
		approve(proposed)
		if retired := metadata(author, id, 200); !flag(retired["deleted"]) {
			t.Fatalf("approval left the author two items: %v", retired)
		}
		if kept := metadata(owner, id, 200); flag(kept["deleted"]) || kept["title"] != "Approver's own" {
			t.Fatalf("approval retired the approver's item: %v", kept)
		}
	})

	t.Run("an approved suggestion keeps edits made while it waited", func(t *testing.T) {
		id := newID()
		f.save(author, privateNote(id, "First draft", Object{"projectId": reviewed}), 200)
		proposed := change(reviewed, author, id, "# First draft\n", false)
		suggest(proposed)
		f.save(author, privateNote(id, "Second draft", Object{"projectId": reviewed, "expectedRevision": 1}), 200)
		approve(proposed)
		if kept := metadata(author, id, 200); flag(kept["deleted"]) || kept["title"] != "Second draft" {
			t.Fatalf("approval removed edits the team does not hold: %v", kept)
		}
	})

	t.Run("a shared session retires its transcript only when the team holds all of it", func(t *testing.T) {
		unreadable, suggested := newID(), newID()
		f.save(author, session(unreadable, "Check the release", Object{"projectId": open}), 200)
		f.request(http.MethodPost, "/v2/sync/push", author, publish("session", open, author, unreadable, "{}\n", false), 200)
		if kept := metadata(author, unreadable, 200); flag(kept["deleted"]) {
			t.Fatalf("sharing a session the API can't compare removed its transcript: %v", kept)
		}
		f.save(author, session(suggested, "Check the release", Object{"projectId": reviewed}), 200)
		proposed := publish("session", reviewed, author, suggested, "{}\n", false)
		suggest(proposed)
		approve(proposed)
		if kept := metadata(author, suggested, 200); flag(kept["deleted"]) {
			t.Fatalf("an approved session suggestion removed a transcript that may be newer: %v", kept)
		}

		f.api.Settings.teamCompactSessions = true
		t.Cleanup(func() { f.api.Settings.teamCompactSessions = false })
		transcript := func(content Object) Object {
			return merge(Object{"format": cloudTranscriptFormat, "provider": "codex", "includeToolCalls": false}, content)
		}
		consent := func(content, request Object) Object {
			if content["includeToolCalls"] == true {
				request["toolDetailsConsent"] = "selected"
			}
			return request
		}
		save := func(project, id string, content Object) {
			t.Helper()
			f.save(author, merge(session(id, "", consent(content, Object{"projectId": project})), Object{"content": transcript(content)}), 200)
		}
		readable := func(project, id string, content Object) Object {
			t.Helper()
			requestID := newID()
			staged := f.request(http.MethodPost, teamSessionBlobsPath, author, consent(content, Object{"projectId": project, "resourceId": id,
				"requestId": requestID, "deviceId": device[author], "title": "Shared session", "contentEncoding": "gzip-v1",
				"content": base64.StdEncoding.EncodeToString(teamSessionTestBytes(t, string(jsonBytes(transcript(content)))))}), 200)
			return Object{"version": 2, "id": requestID, "projectId": project, "deviceId": device[author], "baseRevision": 0, "resource": Object{
				"resourceId": id, "kind": "session", "source": "codex", "logicalPath": "codex/" + id, "title": "Shared session",
				"sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}
		}
		share := func(id string, saved, team Object) {
			t.Helper()
			save(open, id, saved)
			f.request(http.MethodPost, "/v2/sync/push", author, readable(open, id, team), 200)
		}
		asked, answered := Object{"role": "user", "text": "Check the release"}, Object{"role": "assistant", "text": "The release is ready"}
		ls := Object{"name": "ls", "input": "", "output": "README.md", "isError": false}
		listed := Object{"role": "assistant", "text": "The release is ready", "tools": []any{ls}}
		withTools := Object{"includeToolCalls": true, "turns": []any{asked, listed}}

		continued, extended := newID(), newID()
		share(continued, Object{"turns": []any{asked}}, Object{"turns": []any{asked, answered}})
		if retired := metadata(author, continued, 200); !flag(retired["deleted"]) {
			t.Fatalf("a team session holding every saved turn kept the transcript: %v", retired)
		}
		share(extended, Object{"turns": []any{asked, answered}, "files": []any{"src/main.go"}},
			merge(withTools, Object{"files": []any{"docs/notes.md", "src/main.go"}}))
		if retired := metadata(author, extended, 200); !flag(retired["deleted"]) {
			t.Fatalf("a team session that adds tool calls and files kept the transcript: %v", retired)
		}

		newer, toolsLeftOut, fileLeftOut := newID(), newID(), newID()
		share(newer, Object{"turns": []any{asked, answered, Object{"role": "user", "text": "Ship it"}}}, Object{"turns": []any{asked, answered}})
		if kept := metadata(author, newer, 200); flag(kept["deleted"]) {
			t.Fatalf("an older team session removed a transcript with more turns: %v", kept)
		}
		share(toolsLeftOut, withTools, Object{"turns": []any{asked, answered}})
		if kept := metadata(author, toolsLeftOut, 200); flag(kept["deleted"]) {
			t.Fatalf("a team session without tool calls removed the transcript that had them: %v", kept)
		}
		share(fileLeftOut, Object{"turns": []any{asked}, "files": []any{"src/main.go"}}, Object{"turns": []any{asked}})
		if kept := metadata(author, fileLeftOut, 200); flag(kept["deleted"]) {
			t.Fatalf("a team session without the saved files removed the transcript: %v", kept)
		}

		// With tool calls, a call right after a user turn gets an assistant
		// turn of its own, which a copy without them doesn't have.
		toolTurn := newID()
		share(toolTurn, Object{"turns": []any{asked, answered}}, Object{"includeToolCalls": true,
			"turns": []any{asked, Object{"role": "assistant", "text": "", "tools": []any{ls}}, answered}})
		if retired := metadata(author, toolTurn, 200); !flag(retired["deleted"]) {
			t.Fatalf("a team session with a turn of tool calls kept the transcript: %v", retired)
		}

		cat := Object{"name": "cat", "input": "README.md", "output": "Release notes", "isError": false}
		for name, sessions := range map[string][2]Object{
			"another reply":  {{"turns": []any{asked, answered}}, {"turns": []any{asked, Object{"role": "assistant", "text": "The release slipped"}}}},
			"another role":   {{"turns": []any{asked}}, {"turns": []any{Object{"role": "assistant", "text": "Check the release"}}}},
			"another source": {{"provider": "claude", "turns": []any{asked}}, {"turns": []any{asked}}},
			"other tool calls": {withTools, {"includeToolCalls": true,
				"turns": []any{asked, Object{"role": "assistant", "text": "The release is ready", "tools": []any{ls, cat}}}}},
		} {
			id := newID()
			share(id, sessions[0], sessions[1])
			if kept := metadata(author, id, 200); flag(kept["deleted"]) {
				t.Fatalf("a team session with %s removed the transcript: %v", name, kept)
			}
		}

		approved := newID()
		save(reviewed, approved, Object{"turns": []any{asked}})
		proposal := readable(reviewed, approved, Object{"turns": []any{asked, answered}})
		suggest(proposal)
		approve(proposal)
		if kept := metadata(author, approved, 200); flag(kept["deleted"]) {
			t.Fatalf("an approved session suggestion removed a transcript that may be newer: %v", kept)
		}
	})
}

func TestOneSpaceLibraryListsBothAudiences(t *testing.T) {
	f := newOneSpaceFixture(t)
	owner, author, outsider := newID(), newID(), newID()
	var project string
	f.run(func(q *Queries) {
		project, _ = f.store.createProject(q, owner, "Library space", false, nil, nil, false)
		q.Exec("insert into orka.members values($1,$2,'member')", project, author)
	})
	t.Cleanup(func() {
		_, _ = f.store.Pool.Exec(context.WithoutCancel(t.Context()), "delete from orka.projects where id=$1", project)
	})
	revision := 0
	share := func(user, kind, title string) string {
		t.Helper()
		revision++
		id := newID()
		f.run(func(q *Queries) {
			q.Exec("insert into orka.resources values($1,$2,$3,$4)", project, id, revision, Object{
				"projectId": project, "resourceId": id, "owner": user, "title": title, "kind": kind,
				"source": "shared", "updatedAt": stamp(), "revision": revision, "deleted": false, "files": []Object{},
			})
		})
		return id
	}
	teamPlan := share(owner, "plan", "Beta team plan")
	share(owner, "memory", "Team memory")
	minePlan, loosePlan, copyOfTeam := newID(), newID(), teamPlan
	f.save(author, privateNote(minePlan, "Alpha private plan", Object{"projectId": project}), 200)
	f.save(author, privateNote(loosePlan, "Gamma loose plan", nil), 200)
	f.save(author, privateNote(copyOfTeam, "Beta team plan", Object{"projectId": project}), 200)
	f.save(author, Object{"id": newID(), "kind": "memory", "title": "Private memory", "content": Object{"text": "Remember this."}, "projectId": project}, 200)
	f.save(outsider, privateNote(newID(), "Someone else's plan", nil), 200)

	type row struct{ title, audience, project string }
	list := func(user string, query url.Values, status int) ([]row, Object) {
		t.Helper()
		page := f.request(http.MethodGet, dashboardBridgePrefix+artifactsPath+"?"+query.Encode(), user, nil, status)
		rows := []row{}
		for _, item := range array(page["items"]) {
			rows = append(rows, row{text(field(item, "title")), text(field(item, "audience")), text(field(item, "projectName"))})
		}
		return rows, page
	}
	equal := func(got []row, want ...row) bool {
		if len(got) != len(want) {
			return false
		}
		for i := range got {
			if got[i] != want[i] {
				return false
			}
		}
		return true
	}
	plans := func(audience string) url.Values {
		query := url.Values{"kind": {"plan"}}
		if audience != "" {
			query.Set("audience", audience)
		}
		return query
	}

	t.Run("without an audience the list is the team's, as before", func(t *testing.T) {
		if got, _ := list(author, plans(""), 200); !equal(got, row{"Beta team plan", audienceTeam, "Library space"}) {
			t.Fatalf("default list: %v", got)
		}
		if got, _ := list(author, plans(audienceTeam), 200); !equal(got, row{"Beta team plan", audienceTeam, "Library space"}) {
			t.Fatalf("team list: %v", got)
		}
	})

	t.Run("all audiences page as one list in one order", func(t *testing.T) {
		want := []row{
			{"Alpha private plan", audiencePersonal, "Library space"},
			{"Beta team plan", audiencePersonal, "Library space"},
			{"Beta team plan", audienceTeam, "Library space"},
			{"Gamma loose plan", audiencePersonal, ""},
		}
		got, _ := list(author, plans(audienceAll), 200)
		if !equal(got, want...) {
			t.Fatalf("merged list: %v", got)
		}
		// Walk the same list one row at a time, resuming after each row.
		seen := []row{}
		cursor := artifactCursor{}
		for range want {
			query := plans(audienceAll)
			if cursor.ResourceID != "" {
				query.Set("cursor", cursor.encode())
			}
			rows, page := list(author, query, 200)
			if len(rows) == 0 {
				t.Fatalf("the cursor lost rows after %v: %v", seen, page)
			}
			seen = append(seen, rows[0])
			item := object(array(page["items"])[0])
			cursor = artifactCursor{
				SortKey: strings.ToLower(text(item["title"])), Title: strings.ToLower(text(item["title"])),
				ProjectID: text(item["projectId"]), ResourceID: text(item["id"]), Audience: text(item["audience"]),
			}
			if cursor.ProjectID == "" {
				cursor.ProjectID = "00000000-0000-0000-0000-000000000000"
			}
		}
		if !equal(seen, want...) {
			t.Fatalf("paging by cursor: %v", seen)
		}
		// A cursor issued before Only me items were listed points at a team row.
		legacy := artifactCursor{SortKey: "beta team plan", Title: "beta team plan", ProjectID: project, ResourceID: teamPlan}
		query := plans(audienceAll)
		query.Set("cursor", legacy.encode())
		if got, _ := list(author, query, 200); !equal(got, row{"Gamma loose plan", audiencePersonal, ""}) {
			t.Fatalf("after an earlier cursor: %v", got)
		}
		recent := plans(audienceAll)
		recent.Set("sort", "recent")
		if got, _ := list(author, recent, 200); len(got) != 4 {
			t.Fatalf("recent order dropped rows: %v", got)
		}
	})

	t.Run("filters keep each audience and space apart", func(t *testing.T) {
		if got, _ := list(author, plans(audiencePersonal), 200); !equal(got,
			row{"Alpha private plan", audiencePersonal, "Library space"},
			row{"Beta team plan", audiencePersonal, "Library space"},
			row{"Gamma loose plan", audiencePersonal, ""}) {
			t.Fatalf("Only me list: %v", got)
		}
		unfiled := plans(audienceAll)
		unfiled.Set("projectId", privateCloudNoProject)
		if got, _ := list(author, unfiled, 200); !equal(got, row{"Gamma loose plan", audiencePersonal, ""}) {
			t.Fatalf("personal space: %v", got)
		}
		inProject := plans(audienceAll)
		inProject.Set("projectId", project)
		if got, _ := list(author, inProject, 200); len(got) != 3 {
			t.Fatalf("project filter: %v", got)
		}
		named := plans(audienceAll)
		named.Set("query", "gamma")
		if got, _ := list(author, named, 200); !equal(got, row{"Gamma loose plan", audiencePersonal, ""}) {
			t.Fatalf("name filter: %v", got)
		}
		// Team memories are not artifacts. Only me memories are listed.
		memories := url.Values{"kind": {"memory"}, "audience": {audienceAll}}
		if got, _ := list(author, memories, 200); !equal(got, row{"Private memory", audiencePersonal, "Library space"}) {
			t.Fatalf("memories: %v", got)
		}
		list(author, url.Values{"kind": {"memory"}}, 400)
		list(author, url.Values{"kind": {"plan"}, "audience": {"everyone"}}, 400)
		list(author, url.Values{"kind": {"plan"}, "projectId": {privateCloudNoProject}}, 400)
	})

	t.Run("the Owner and other accounts never see the author's rows", func(t *testing.T) {
		for _, other := range []string{owner, outsider} {
			got, _ := list(other, plans(audienceAll), 200)
			for _, item := range got {
				if item.audience == audiencePersonal && item.title != "Someone else's plan" {
					t.Fatalf("%s saw the author's Only me item: %v", other, item)
				}
			}
		}
		if got, _ := list(owner, plans(audienceAll), 200); !equal(got, row{"Beta team plan", audienceTeam, "Library space"}) {
			t.Fatalf("the Owner's merged list: %v", got)
		}
	})
}

// A self-hosted server keeps Only me items in its own database, so it
// advertises and serves them as Orka Cloud does. Orka's feedback stays managed.
func TestSelfHostedServesOnlyMeItems(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	instance := f.call(http.MethodGet, "/v2/instance", "", nil, 200)
	for _, capability := range []string{"privateCloud", "privateCloudBulk", oneSpaceCapability, "cloudSessionPreferences"} {
		if number(instance[capability]) != 1 {
			t.Errorf("the instance did not advertise %s: %v", capability, instance)
		}
	}
	if instance["feedback"] != nil || instance["productFeedback"] != nil {
		t.Errorf("the instance advertised Orka feedback: %v", instance)
	}
	if capabilities := f.call(http.MethodGet, "/v2/projects/capabilities", f.alice, nil, 200); number(capabilities[oneSpaceCapability]) != 1 {
		t.Errorf("projects did not advertise one space: %v", capabilities)
	}

	if settings := f.call(http.MethodGet, privateCloudSettingsPath, f.alice, nil, 200); settings["allowMcpRead"] != true {
		t.Fatalf("connected assistants read Only me items by default: %v", settings)
	}
	f.call(http.MethodPut, privateCloudSettingsPath, f.alice, Object{"allowMcpRead": false}, 200)
	if settings := f.call(http.MethodGet, privateCloudSettingsPath, f.alice, nil, 200); settings["allowMcpRead"] != false {
		t.Fatalf("the setting was not saved: %v", settings)
	}

	id := f.saveOnlyMe(f.alice, "memory", "Self-hosted note", Object{"text": "Kept on this server"}, f.project)
	item := f.call(http.MethodGet, privateCloudItemsPath+"/"+id, f.alice, nil, 200)
	if field(item["content"], "text") != "Kept on this server" || !strings.EqualFold(text(item["projectId"]), f.project) {
		t.Fatalf("the Only me item: %v", item)
	}
	f.call(http.MethodGet, privateCloudItemsPath+"/"+id, f.bob, nil, 404)

	// Consent says which Only me items the agent reads, and where they appear,
	// when a team project is offered too.
	const note = "your Only me items from all your projects, not only the selected ones. The agent lists them beside the team's items"
	projects := []any{Object{"id": f.project, "name": "CLI fixture"}}
	if _, advanced := selfHostedMCPConsentOptions(projects, []string{"context"}, true, false, nil); !strings.Contains(advanced, note) {
		t.Errorf("consent does not say where Only me items appear: %s", advanced)
	}
	for _, offered := range []struct {
		projects []any
		personal bool
	}{{projects, false}, {nil, true}} {
		if _, advanced := selfHostedMCPConsentOptions(offered.projects, []string{"context"}, offered.personal, false, nil); strings.Contains(advanced, note) {
			t.Errorf("consent with projects %v and Only me items %v has the note", offered.projects, offered.personal)
		}
	}
}
