package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	schema "github.com/whysosaket/orka-api/packages/server-core/migrations"
)

func revertRows(result Object) map[string]Object {
	items := map[string]Object{}
	for _, raw := range array(result["items"]) {
		item := object(raw)
		items[text(item["resourceId"])] = item
	}
	return items
}

func TestConnectionRevertRespectsAuthorshipAndLaterEdits(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.exec("insert into orka.members values($1,$2,'member')", f.project, f.bob)
	desktop := f.desktop(f.alice, "Studio")
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project, f.otherProject}, false, true)
	cli := f.signIn(access)
	laptop := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": laptop, "name": "build box", "platform": "linux"}, 200)
	publish := func(token, device, project, id, content string, base int64, deleted bool) int64 {
		t.Helper()
		resource := cliResource("plan", id, nil)
		resource["files"], resource["deleted"] = []any{}, deleted
		if !deleted {
			resource["files"] = []any{f.upload(token, project, "content.md", content, 200)}
		}
		change := cliChange(project, device, resource)
		change["baseRevision"] = base
		return eventRevision(f.call(http.MethodPost, "/v2/sync/push?intake=1", token, change, 200))
	}
	preview := Object{"action": "preview", "projectId": f.project, "connectionId": connection}
	edited, stale, created, deleted, other, onlyMe := newID(), newID(), newID(), newID(), newID(), newID()
	initial := publish(f.alice, desktop, f.project, edited, "Original", 0, false)
	first := publish(cli, laptop, f.project, edited, "Agent draft", initial, false)
	human := publish(f.alice, desktop, f.project, edited, "Human edit to preserve", first, false)
	second := publish(cli, laptop, f.project, edited, "New agent draft", human, false)
	last := publish(cli, laptop, f.project, edited, "Latest agent draft", second, false)
	staleRevision := publish(cli, laptop, f.project, stale, "Agent page", 0, false)
	creation := publish(cli, laptop, f.project, created, "Agent creation", 0, false)
	preserved := publish(f.alice, desktop, f.project, deleted, "Before agent deletion", 0, false)
	discarded := publish(cli, laptop, f.project, deleted, "Agent edit before deletion", preserved, false)
	deletion := publish(cli, laptop, f.project, deleted, "", discarded, true)
	otherRevision := publish(cli, laptop, f.otherProject, other, "Independent project", 0, false)
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": onlyMe, "kind": "memory", "title": "Private",
		"content": Object{"text": "Only my account may edit this."}}, 200)

	f.call(http.MethodPost, connectionRevertPath, "", preview, http.StatusUnauthorized)
	if refused := f.call(http.MethodPost, connectionRevertPath, cli, preview, http.StatusForbidden); refused["code"] != "cli_route_unavailable" {
		t.Fatalf("agent account action got: %v", refused)
	}
	if got := revertRows(f.call(http.MethodPost, connectionRevertPath, f.bob, preview, 200)); len(got) != 0 {
		t.Fatalf("ordinary member read another account's connection history: %v", got)
	}
	f.exec("update orka.members set role='admin' where project_id=$1 and user_id=$2", f.project, f.bob)
	f.exec("update orka.hosted_mcp_connections set revoked_at=now() where id=$1", connection)
	list := Object{"action": "list", "projectId": f.project}
	rows := array(f.call(http.MethodPost, dashboardBridgePrefix+connectionRevertPath, f.bob, list, 200)["connections"])
	if len(rows) != 1 || field(rows[0], "connectionId") != connection || field(rows[0], "authorId") != f.alice || !flag(field(rows[0], "revoked")) {
		t.Fatalf("admin could not find the originating revoked connection: %v", rows)
	}
	account := revertRows(f.call(http.MethodPost, connectionRevertPath, f.alice, merge(preview, Object{"projectId": f.otherProject}), 200))
	if len(account) != 1 || account[other]["status"] != "eligible" {
		t.Fatalf("originating account could not inspect its own project-scoped write: %v", account)
	}
	f.exec("update orka.projects set governed=true,knowledge_roles=true where id=$1", f.otherProject)
	consumer := revertRows(f.call(http.MethodPost, connectionRevertPath, f.alice, merge(preview, Object{"projectId": f.otherProject}), 200))
	if len(consumer) != 1 || consumer[other]["reason"] != "policy_changed" {
		t.Fatalf("originating account bypassed the project's new kind permission: %v", consumer)
	}
	if scoped := revertRows(f.call(http.MethodPost, connectionRevertPath, f.bob, merge(preview, Object{"kind": "memory"}), 200)); len(scoped) != 0 {
		t.Fatalf("kind filter leaked another kind: %v", scoped)
	}
	rowsByID := revertRows(f.call(http.MethodPost, dashboardBridgePrefix+connectionRevertPath, f.bob, preview, 200))
	if len(rowsByID) != 4 || number(rowsByID[edited]["targetRevision"]) != human ||
		rowsByID[created]["operation"] != "remove_creation" || rowsByID[deleted]["operation"] != "restore_deletion" {
		t.Fatalf("unexpected connection revert preview: %v", rowsByID)
	}
	later := publish(f.alice, desktop, f.project, stale, "Keep this later edit", staleRevision, false)
	selection := func(id string, revision int64) Object { return Object{"resourceId": id, "expectedRevision": revision} }
	apply := merge(preview, Object{"action": "apply", "requestId": newID(), "items": []any{
		selection(edited, last), selection(stale, staleRevision), selection(created, creation),
		selection(deleted, deletion), selection(other, otherRevision), selection(onlyMe, 1),
	}})
	applied := f.call(http.MethodPost, dashboardBridgePrefix+connectionRevertPath, f.bob, apply, 200)
	items := revertRows(applied)
	for _, id := range []string{edited, created, deleted} {
		if items[id]["status"] != "reverted" || items[id]["title"] != nil {
			t.Fatalf("expected eligible Team revert, got %v", items[id])
		}
	}
	if items[stale]["reason"] != "edited_since" || number(items[stale]["expectedRevision"]) != later ||
		items[other]["reason"] != "unavailable" || items[onlyMe]["reason"] != "unavailable" {
		t.Fatalf("stale, unrelated or personal items were not safely skipped: %v", items)
	}
	assertCurrent := func(id, content string, deleted bool) {
		t.Helper()
		resource := object(f.row("select payload from orka.resources where project_id=$1 and id=$2", f.project, id)["payload"])
		files := array(resource["files"])
		if flag(resource["deleted"]) != deleted || (!deleted && (len(files) != 1 || field(files[0], "hash") != bytesHash([]byte(content)))) {
			t.Fatalf("resource %s got %v", id, resource)
		}
	}
	assertCurrent(edited, "Human edit to preserve", false)
	assertCurrent(stale, "Keep this later edit", false)
	assertCurrent(created, "", true)
	assertCurrent(deleted, "Before agent deletion", false)
	if replay := f.call(http.MethodPost, connectionRevertPath, f.bob, apply, 200); Canonical(replay) != Canonical(applied) {
		t.Fatalf("apply retry changed its answer: %v", replay)
	}
	f.call(http.MethodPost, connectionRevertPath, f.bob, merge(apply, Object{"items": []any{selection(edited, last)}}), 409)
	f.call(http.MethodPost, connectionRevertPath, f.bob, merge(apply, Object{"items": []any{selection(edited, last), selection(edited, last)}}), 400)
	if n := f.count(`select count(*) from orka.management_logs where project_id=$1
		and payload->>'action'='resource.connection_reverted'`, f.project); n != 3 {
		t.Fatalf("expected one audit record per reverted item, got %d", n)
	}
	f.exec("delete from orka.members where project_id=$1 and user_id=$2", f.project, f.bob)
	f.call(http.MethodPost, connectionRevertPath, f.bob, apply, 403)
}

func TestHostedMCPConnectionRevert(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, connection := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, false, true)
	request := Object{"projectId": f.project, "requestId": newID(), "title": "Draft note", "text": "A note from an agent."}
	result, message, failed := f.tool(access, "create_memory", request)
	if failed || result["status"] != "published" {
		t.Fatalf("Hosted MCP publication failed: %v %s", result, message)
	}
	receipt := result["receipt"]
	revision := eventRevision(receipt)
	id := field(field(field(receipt, "event"), "resource"), "resourceId")
	input := Object{"action": "preview", "projectId": f.project, "connectionId": connection}
	rows := revertRows(f.call(http.MethodPost, connectionRevertPath, f.alice, input, 200))
	if rows[text(id)]["status"] != "eligible" || number(rows[text(id)]["expectedRevision"]) != revision {
		t.Fatalf("Hosted MCP provenance did not produce an eligible item: %v", rows)
	}
	response := f.call(http.MethodPost, connectionRevertPath, f.alice, merge(input, Object{"action": "apply", "requestId": newID(),
		"items": []any{Object{"resourceId": id, "expectedRevision": revision}}}), 200)
	if item := revertRows(response)[text(id)]; item["status"] != "reverted" || number(item["revision"]) != revision+1 {
		t.Fatalf("Hosted MCP creation was not reverted: %v", response)
	}
}

func TestConnectionRevertRechecksAfterProjectLock(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, connection := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, false, true)
	result, message, failed := f.tool(access, "create_memory", Object{"projectId": f.project, "requestId": newID(), "title": "Draft note", "text": "A note from an agent."})
	if failed || result["status"] != "published" {
		t.Fatalf("Hosted MCP publication failed: %v %s", result, message)
	}
	receipt := result["receipt"]
	id := field(field(field(receipt, "event"), "resource"), "resourceId")
	content := Object{"action": "apply", "projectId": f.project, "connectionId": connection, "requestId": newID(),
		"items": []any{Object{"resourceId": id, "expectedRevision": eventRevision(receipt)}}}
	tx, err := f.store.Pool.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback(context.WithoutCancel(t.Context())) }()
	var holder int
	if err := tx.QueryRow(t.Context(), "select pg_backend_pid() from orka.projects where id=$1 for update", f.project).Scan(&holder); err != nil {
		t.Fatal(err)
	}
	if _, err := tx.Exec(t.Context(), "update orka.projects set archived_at=now() where id=$1", f.project); err != nil {
		t.Fatal(err)
	}
	response := make(chan *httptest.ResponseRecorder, 1)
	go func() {
		response <- f.request(http.MethodPost, connectionRevertPath, map[string]string{"Authorization": "Bearer " + f.alice}, string(jsonBytes(content)))
	}()
	for deadline := time.Now().Add(10 * time.Second); f.count("select count(*) from pg_stat_activity where $1=any(pg_blocking_pids(pid))", holder) == 0; {
		if time.Now().After(deadline) {
			t.Fatal("revert never waited for project changes")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if err := tx.Commit(t.Context()); err != nil {
		t.Fatal(err)
	}
	if got := <-response; got.Code != http.StatusForbidden ||
		f.count("select count(*) from orka.connection_revert_receipts where project_id=$1", f.project) != 0 {
		t.Fatalf("revert applied after project archive: %d %s", got.Code, got.Body)
	}
}

func TestConnectionRevertBackfillsMatchingAcceptedReceipts(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, false, true)
	cli := f.signIn(access)
	device := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": "build box", "platform": "linux"}, 200)
	desktop := f.desktop(f.alice, "Studio")
	id := newID()
	first := cliChange(f.project, desktop, cliResource("plan", id, f.upload(f.alice, f.project, "content.md", "Initial content", 200)))
	initial := eventRevision(f.call(http.MethodPost, "/v2/sync/push", f.alice, first, 200))
	update := cliChange(f.project, device, cliResource("plan", id, f.upload(cli, f.project, "content.md", "Agent addition", 200)))
	update["baseRevision"] = initial
	revision := eventRevision(f.call(http.MethodPost, "/v2/sync/push", cli, update, 200))
	f.exec("delete from orka.connection_writes where project_id=$1", f.project)
	sql, err := schema.Files.ReadFile("049_connection_revert.sql")
	if err != nil {
		t.Fatal(err)
	}
	f.exec(string(sql))
	write := f.row("select revision,previous_revision,via_parent from orka.connection_writes where project_id=$1 and resource_id=$2", f.project, id)
	if number(write["revision"]) != revision || number(write["previous_revision"]) != initial || write["via_parent"] != connection {
		t.Fatalf("immutable accepted receipt did not backfill: %v", write)
	}
	f.exec("delete from orka.connection_writes where project_id=$1", f.project)
	f.exec("update orka.intake set request_hash='different' where project_id=$1 and request_id=$2", f.project, update["id"])
	f.exec(string(sql))
	if got := f.count("select count(*) from orka.connection_writes where project_id=$1", f.project); got != 0 {
		t.Fatal("an intake row without a matching publication was backfilled")
	}
}
