package server

import (
	"context"
	"net/http"
	"strings"
	"testing"
)

func TestHostedMCPMemoryUpdateConsent(t *testing.T) {
	base := hostedMCPGrant{projects: []string{newID()}, types: []string{"context", hostedMCPWriteType}, managed: true, write: true}
	if known, allowed := base.toolAccess(hostedMCPUpdateMemoryTool); !known || allowed {
		t.Fatalf("an existing write consent unexpectedly grants memory updates: known=%v allowed=%v", known, allowed)
	}
	base.types = append(base.types, hostedMCPMemoryUpdatesType)
	if _, allowed := base.toolAccess(hostedMCPUpdateMemoryTool); !allowed {
		t.Fatal("the explicit memory update permission was denied")
	}
	for _, restricted := range []hostedMCPGrant{
		{projects: base.projects, types: base.types, managed: true},
		{types: base.types, managed: true, personal: true, write: true},
		{projects: base.projects, types: base.types, write: true},
		{projects: base.projects, types: []string{"context", hostedMCPMemoryUpdatesType}, write: true, managed: true},
	} {
		if _, allowed := restricted.toolAccess(hostedMCPUpdateMemoryTool); allowed {
			t.Fatalf("an incomplete grant allows memory updates: %+v", restricted)
		}
	}
	if types := hostedMCPValidDataTypes([]any{"context", hostedMCPMemoryUpdatesType}); types != nil {
		t.Fatalf("consent accepted memory updates without project writes: %v", types)
	}
	if types := hostedMCPDataTypesForWrite(base.types, false, false, false, false, false, false); includes(types, hostedMCPMemoryUpdatesType) {
		t.Fatalf("read-only consent offers memory updates: %v", types)
	}
	if _, exists := contracts["mcp:"+hostedMCPUpdateMemoryTool]; exists {
		t.Fatal("the desktop connector can dispatch the hosted-only tool")
	}
}

func TestHostedMCPUpdateMemory(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	legacy, _ := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, false, true)
	writer, connection := f.connect(f.alice, []string{"context", hostedMCPWriteType, hostedMCPMemoryUpdatesType}, []string{f.project}, false, true)
	request := func(token, method string, params any) Object {
		t.Helper()
		return f.call(http.MethodPost, hostedMCPPath, token, Object{"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, 200)
	}
	for _, sample := range []struct {
		token string
		want  bool
	}{{legacy, false}, {writer, true}} {
		var found bool
		for _, tool := range array(field(request(sample.token, "tools/list", nil)["result"], "tools")) {
			if field(tool, "name") == hostedMCPUpdateMemoryTool {
				found = true
				if !flag(field(field(tool, "annotations"), "destructiveHint")) || flag(field(field(tool, "annotations"), "readOnlyHint")) {
					t.Fatalf("memory update has incorrect annotations: %v", tool)
				}
			}
		}
		if found != sample.want {
			t.Fatalf("catalog has update_memory=%v, want %v", found, sample.want)
		}
	}

	memory := newID()
	created, message, failed := f.tool(legacy, "create_memory", Object{"projectId": f.project, "requestId": memory,
		"title": "Release notes", "text": "Use the stable branch.\n", "scope": "services/api"})
	if failed || created["status"] != "published" {
		t.Fatalf("create_memory: %v %s", created, message)
	}
	base := eventRevision(created["receipt"])
	id := newID()
	args := Object{"projectId": f.project, "resourceId": memory, "requestId": id, "expectedRevision": base,
		"text": "Use the stable branch.\nVerify it before publishing.", "title": " Release checklist "}
	refused := request(legacy, "tools/call", Object{"name": hostedMCPUpdateMemoryTool, "arguments": args})
	if number(field(refused["error"], "code")) != -32602 {
		t.Fatalf("an old consent can call update_memory: %v", refused)
	}
	result, message, failed := f.tool(writer, hostedMCPUpdateMemoryTool, args)
	if failed || result["status"] != "published" || eventRevision(result["receipt"]) <= base {
		t.Fatalf("update_memory: %v %s", result, message)
	}
	expectSummary(t, "a Team memory update", result["receipt"], intakeKept, nil)
	resource := field(field(result["receipt"], "event"), "resource")
	if field(resource, "title") != "Release checklist" || field(field(resource, "memory"), "topic") != "Release notes" ||
		field(field(resource, "memory"), "scope") != "services/api" || field(resource, "resourceId") != memory ||
		field(resource, "logicalPath") != "knowledge/"+memory+".md" || field(array(field(resource, "files"))[0], "hash") != bytesHash([]byte(text(args["text"]))) {
		t.Fatalf("updated memory content or identity: %v", resource)
	}
	if row := f.intake(f.alice, id); row["via_kind"] != "mcp" || row["via_id"] != connection || row["resource_id"] != memory {
		t.Fatalf("memory update lost intake attribution: %v", row)
	}
	if retried, _, _ := f.tool(writer, hostedMCPUpdateMemoryTool, args); Canonical(retried) != Canonical(result) {
		t.Fatalf("retry changed its result: %v; original %v", retried, result)
	}
	if _, message, failed := f.tool(writer, hostedMCPUpdateMemoryTool, merge(args, Object{"text": "A different retry."})); !failed || !strings.Contains(message, "Retry ID reused") {
		t.Fatalf("reused request ID with different content: %v %s", failed, message)
	}
	stale := newID()
	if _, message, failed := f.tool(writer, hostedMCPUpdateMemoryTool, merge(args, Object{"requestId": stale})); !failed || !strings.Contains(message, "Memory changed") {
		t.Fatalf("a stale edit was accepted: %v %s", failed, message)
	}
	if row := f.intake(f.alice, stale); row["status"] != intakeRejected || row["reason"] != "memory_changed" {
		t.Fatalf("stale update was not recorded: %v", row)
	}
	if _, _, failed := f.tool(writer, hostedMCPUpdateMemoryTool, merge(args, Object{"projectId": f.otherProject, "requestId": newID()})); !failed {
		t.Fatal("a writer reached a project outside the connection grant")
	}
	if _, _, failed := f.tool(writer, hostedMCPUpdateMemoryTool, merge(args, Object{"audience": "personal", "requestId": newID()})); !failed {
		t.Fatal("a Team-only memory update accepted the personal audience")
	}

	f.store.Resolver = memoryResolverFunc(func(context.Context, Object) ([]Object, error) {
		return []Object{{"choice": "ask"}}, nil
	})
	held, message, failed := f.tool(writer, hostedMCPUpdateMemoryTool, merge(args, Object{"requestId": newID(),
		"expectedRevision": eventRevision(result["receipt"]), "text": "Switch to the development branch."}))
	if failed || held["status"] != "held" {
		t.Fatalf("expected a disputed edit to enter owner review: %v %s", held, message)
	}
	expectSummary(t, "a disputed Team memory update", held["receipt"], intakeHeld, reasonMemoryHold)
}

func TestHostedMCPUpdateMemoryFollowsProjectPolicy(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.store.Resolver = memoryResolverFunc(func(context.Context, Object) ([]Object, error) {
		return []Object{{"choice": "accept_incoming"}}, nil
	})
	project := f.otherProject
	policy := defaultProjectRules()
	policy["memory"] = Object{"mode": "suggest", "create": "suggest", "canShare": false}
	f.exec("update orka.projects set governed=true,policy=$2 where id=$1", project, policy)
	owner, _ := f.connect(f.bob, []string{"context", hostedMCPWriteType}, []string{project}, false, true)
	memory := newID()
	created, message, failed := f.tool(owner, "create_memory", Object{"projectId": project, "requestId": memory,
		"title": "Release notes", "text": "Tag the version."})
	if failed || created["status"] != "published" {
		t.Fatalf("create_memory: %v %s", created, message)
	}
	base := eventRevision(created["receipt"])
	suggester, _ := f.connect(f.alice, []string{"context", hostedMCPWriteType, hostedMCPMemoryUpdatesType}, []string{project}, false, true)
	id := newID()
	args := Object{"projectId": project, "resourceId": memory, "requestId": id, "expectedRevision": base,
		"text": "Tag and sign the version."}
	result, message, failed := f.tool(suggester, hostedMCPUpdateMemoryTool, args)
	if failed || result["status"] != "approval_required" || field(result["request"], "resourceId") != memory {
		t.Fatalf("expected a proposal under the project rule: %v %s", result, message)
	}
	expectSummary(t, "a Team memory proposal", result["receipt"], intakeHeld, reasonReview)
	if revision := f.count("select revision from orka.resources where project_id=$1 and id=$2", project, memory); int64(revision) != base {
		t.Fatalf("the proposal updated the Team memory before approval: %d", revision)
	}
	if retried, _, _ := f.tool(suggester, hostedMCPUpdateMemoryTool, args); Canonical(retried) != Canonical(result) {
		t.Fatalf("proposal retry changed its result: %v; original %v", retried, result)
	}
	request := object(result["request"])
	f.call(http.MethodPost, "/v2/governance/action", f.bob, Object{"action": "decide", "input": Object{
		"projectId": project, "id": request["id"], "decision": "approve", "previewHash": request["previewHash"],
		"expectedPolicyRevision": request["policyRevision"],
	}}, 200)
	if row := f.intake(f.alice, id); row["status"] != intakeKept || number(row["result_revision"]) <= base {
		t.Fatalf("the Team memory proposal's approval did not settle its receipt: %v", row)
	}
	accepted := f.row("select payload from orka.resources where project_id=$1 and id=$2", project, memory)["payload"]
	if hash := field(array(field(accepted, "files"))[0], "hash"); hash != bytesHash([]byte(text(args["text"]))) {
		t.Fatalf("approval did not publish the proposed content: %v", accepted)
	}
	f.exec("update orka.projects set knowledge_roles=true where id=$1", project)
	f.exec("update orka.members set knowledge_role='consumer' where project_id=$1 and user_id=$2", project, f.alice)
	if _, message, failed := f.tool(suggester, hostedMCPUpdateMemoryTool, merge(args, Object{"requestId": newID()})); !failed || !strings.Contains(message, "consumer") {
		t.Fatalf("a consumer can update a Team memory: %v %s", failed, message)
	}
}
