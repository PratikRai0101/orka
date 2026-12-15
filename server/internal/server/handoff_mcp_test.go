package server

import "testing"

func TestProjectHandoffConnectorAndBrowserPostgres(t *testing.T) {
	store := handoffTestStore(t)
	owner, member, outsider, project := newID(), newID(), newID(), newID()
	exec := func(query string, args ...any) {
		t.Helper()
		if _, err := store.Pool.Exec(t.Context(), query, args...); err != nil {
			t.Fatal(err)
		}
	}
	exec("insert into orka.projects(id,name,created_by) values($1,'Synthetic Project',$2)", project, owner)
	exec("insert into orka.members values($1,$2,'owner'),($1,$3,'member')", project, owner, member)
	api := handoffTestAPI(t, store, owner, member, outsider)
	app := func(method, path, actor string, args Object, status int) Object {
		t.Helper()
		return expectHandoffResponse(t, handoffTestRequest(api, method, path, actor, jsonBytes(args)), status)
	}
	connector := func(actor, name string, args Object, status int) Object {
		t.Helper()
		answer := app("POST", "/v2/connector/tools", actor, Object{"name": name, "arguments": args}, status)
		return object(answer["structuredContent"])
	}
	ownerPersonal := app("POST", handoffsPath, owner, handoffTestInput(), 201)
	memberPersonal := connector(member, handoffMCPCreate, handoffTestInput(), 200)
	input := handoffTestInput()
	input["projectId"], input["title"] = project, "Synthetic project handoff"
	input["source"] = "opencode"
	shared := app("POST", handoffsPath, owner, input, 201)
	sharedID := text(shared["id"])
	if !validUUID(sharedID) || shared["url"] != handoffTestDashboard+"/handoff/"+sharedID {
		t.Fatal("project handoff did not return an authenticated link")
	}
	retry := connector(owner, handoffMCPCreate, input, 200)
	if retry["url"] != shared["url"] || retry["id"] != shared["id"] {
		t.Fatal("project retry did not preserve the receipt")
	}
	delete(input, "projectId")
	connector(owner, handoffMCPCreate, input, 409)
	input["projectId"], input["requestId"] = project, newID()
	connector(outsider, handoffMCPCreate, input, 404)
	input["title"] = " "
	connector(member, handoffMCPCreate, input, 400)
	exec("update orka.handoffs set created_at=case when id=$1 then now() else now()-interval '1 minute' end where id in ($1,$2,$3)", sharedID, ownerPersonal["id"], memberPersonal["id"])

	first := connector(member, handoffMCPList, Object{"limit": 1}, 200)
	items := array(first["items"])
	if len(items) != 1 || field(items[0], "id") != sharedID || field(items[0], "creatorId") != owner ||
		field(items[0], "projectId") != project || field(items[0], "projectName") != "Synthetic Project" ||
		field(items[0], "url") != shared["url"] || text(first["nextCursor"]) == "" {
		t.Fatalf("project metadata or cursor missing: %v", first)
	}
	if len(object(items[0])) != 7 {
		t.Fatalf("unexpected handoff fields: %v", items[0])
	}
	next := connector(member, handoffMCPList, Object{"limit": 1, "cursor": first["nextCursor"]}, 200)
	items = array(next["items"])
	if len(items) != 1 || field(items[0], "id") != memberPersonal["id"] || field(items[0], "projectId") != nil ||
		field(items[0], "url") == memberPersonal["url"] || next["nextCursor"] != nil {
		t.Fatalf("wrong personal handoff or a legacy link token was returned: %v", next)
	}
	connector(member, handoffMCPList, Object{"cursor": "invalid"}, 400)
	if others := array(connector(outsider, handoffMCPList, Object{}, 200)["items"]); len(others) != 0 {
		t.Fatalf("outsider received handoffs: %v", others)
	}

	projectView := dashboardBridgePrefix + handoffViewPath + "?id=" + sharedID + "&view=prompt"
	projectDownload := dashboardBridgePrefix + handoffViewDownload + "?id=" + sharedID + "&format=md"
	personalView := dashboardBridgePrefix + handoffViewPath + "?id=" + text(ownerPersonal["id"])
	app("GET", projectView, member, nil, 200)
	app("GET", projectView, "", nil, 401)
	app("GET", projectView, outsider, nil, 404)
	app("GET", personalView, owner, nil, 200)
	app("GET", personalView, member, nil, 404)
	if download := handoffTestRequest(api, "GET", projectDownload, member, nil); download.Code != 200 || download.Header().Get("Content-Disposition") == "" {
		t.Fatal("project member could not download the handoff")
	}
	exec("delete from orka.members where project_id=$1 and user_id=$2", project, member)
	app("GET", projectView, member, nil, 404)
	app("GET", projectDownload, member, nil, 404)
	if visible := array(connector(member, handoffMCPList, Object{}, 200)["items"]); len(visible) != 1 || field(visible[0], "id") != memberPersonal["id"] {
		t.Fatalf("membership loss did not remove the project handoff: %v", visible)
	}
	exec("update orka.projects set archived_at=now() where id=$1", project)
	app("GET", projectView, owner, nil, 404)
	if visible := array(app("GET", handoffsPath, owner, nil, 200)["items"]); len(visible) != 1 || field(visible[0], "id") != ownerPersonal["id"] {
		t.Fatalf("creator management listed a handoff in an unavailable project: %v", visible)
	}
	if visible := array(connector(owner, handoffMCPList, Object{}, 200)["items"]); len(visible) != 1 || field(visible[0], "id") != ownerPersonal["id"] {
		t.Fatalf("archived project handoffs are still listed: %v", visible)
	}
}
