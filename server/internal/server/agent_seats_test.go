package server

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func (f *cliFixture) enableAgentSeats() {
	f.t.Helper()
	f.exec("update orka.projects set knowledge_roles=true,role_policies=$2 where id=$1", f.project, defaultRolePolicies())
}

func (f *cliFixture) agentSeatAction(user, action string, fields Object, status int) Object {
	f.t.Helper()
	return f.call(http.MethodPost, agentSeatsPath, user, merge(fields, Object{"projectId": f.project, "action": action}), status)
}

func (f *cliFixture) agentSeatGovernance(action, user string, fields Object, status int) {
	f.t.Helper()
	revision := f.count("select policy_revision from orka.projects where id=$1", f.project)
	f.call(http.MethodPost, "/v2/governance/action", f.alice, Object{
		"action": action, "input": merge(fields, Object{
			"projectId": f.project, "expectedPolicyRevision": revision, "userId": user,
		}),
	}, status)
}

func (f *cliFixture) agentSeatTools(credential string) map[string]bool {
	f.t.Helper()
	response := f.call(http.MethodPost, hostedMCPPath, credential, Object{
		"jsonrpc": "2.0", "id": 1, "method": "tools/list",
	}, 200)
	tools := map[string]bool{}
	for _, tool := range array(field(response["result"], "tools")) {
		tools[text(field(tool, "name"))] = true
	}
	return tools
}

func (f *cliFixture) agentSeatRefusal(credential, tool string, args Object) Object {
	f.t.Helper()
	response := f.call(http.MethodPost, hostedMCPPath, credential, Object{
		"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": Object{"name": tool, "arguments": args},
	}, 200)
	if response["error"] == nil && !flag(field(response["result"], "isError")) {
		f.t.Fatalf("Agent key used %s outside its grant: %v", tool, response)
	}
	return response
}

func TestAgentSeatKeyLifecycle(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.enableAgentSeats()
	f.exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,'member','contributor')", f.project, f.bob)

	create := Object{"name": "  Release assistant  ", "knowledgeRole": "consumer", "requestId": newID()}
	f.agentSeatAction(f.bob, "create", create, 403)
	f.call(http.MethodGet, agentSeatsPath+"?projectId="+f.project, f.bob, nil, 403)
	created := object(f.agentSeatAction(f.alice, "create", create, 200)["seat"])
	seat := text(created["id"])
	if !validUUID(seat) || seat == f.alice || created["sponsorId"] != f.alice || created["name"] != "Release assistant" || created["knowledgeRole"] != "consumer" {
		t.Fatalf("Agent seat did not have its own sponsored identity: %v", created)
	}
	if prior := f.agentSeatAction(f.alice, "create", create, 200); field(prior["seat"], "id") != seat {
		t.Fatalf("Retry created another seat: %v", prior)
	}
	f.agentSeatAction(f.alice, "create", merge(create, Object{"name": "Different assistant"}), 409)
	write := Object{"seatId": seat, "requestId": newID(), "write": true}
	f.agentSeatAction(f.alice, "issue-key", write, 403)
	issue := Object{"seatId": seat, "requestId": newID(), "write": false}
	issued := f.agentSeatAction(f.alice, "issue-key", issue, 200)
	credential, key := text(issued["credential"]), field(issued["key"], "id")
	if !agentSeatKeyPattern.MatchString(credential) || !validUUID(text(key)) || field(issued["key"], "resource") != f.origin+hostedMCPPath {
		t.Fatal("Key issuance did not include a valid credential and endpoint")
	}
	if f.count("select count(*) from orka.agent_seat_keys where id=$1 and key_hash=$2", key, agentSeatKeyHash(credential)) != 1 {
		t.Fatal("Issued key hash missing")
	}
	if replay := f.agentSeatAction(f.alice, "issue-key", issue, 200); replay["credential"] != nil || field(replay["key"], "id") != key {
		t.Fatal("Issuance retry returned the credential or a different key")
	}
	f.agentSeatAction(f.alice, "issue-key", merge(issue, Object{"write": true}), 409)
	list := f.call(http.MethodGet, agentSeatsPath+"?projectId="+f.project, f.alice, nil, 200)
	if len(array(list["seats"])) != 1 || strings.Contains(Canonical(list), credential) || strings.Contains(Canonical(list), agentSeatKeyHash(credential)) {
		t.Fatal("Seat list missing metadata or revealing key material")
	}
	f.call(http.MethodGet, "/v2/projects", credential, nil, 401)
	f.call(http.MethodGet, agentSeatsPath+"?projectId="+f.project, credential, nil, 401)
	f.call(http.MethodPost, hostedMCPPath, agentSeatKeyPrefix+strings.Repeat("z", 43), Object{}, 401)

	profile, _, failed := f.tool(credential, "get_profile", Object{})
	if failed || profile["id"] != seat || profile["kind"] != "agent" || profile["name"] != created["name"] {
		t.Fatalf("Agent key resolved the wrong identity: %v", profile)
	}
	projects, _, failed := f.tool(credential, "list_projects", Object{})
	items := array(projects["items"])
	if failed || len(items) != 1 || field(items[0], "id") != f.project || field(items[0], "knowledgeRole") != "consumer" {
		t.Fatalf("Agent key resolved the wrong projects: %v", projects)
	}
	members, _, failed := f.tool(credential, "list_team_members", Object{"projectId": f.project})
	identified := false
	for _, member := range array(members["members"]) {
		identified = identified || field(member, "id") == seat && field(member, "kind") == "agent" && field(member, "name") == created["name"]
	}
	if failed || !identified {
		t.Fatalf("Teammates could not identify the agent seat: %v", members)
	}
	f.agentSeatRefusal(credential, "get_project_context", Object{"projectId": f.otherProject})
	tools := f.agentSeatTools(credential)
	for _, blocked := range []string{"create_memory", "update_plan", "list_private_items", "get_session_tools", hostedMCPCLILoginTool, hostedMCPSyncTool, hostedMCPInboxSend, handoffMCPCreate} {
		if tools[blocked] {
			t.Fatalf("Advertised %s to a consumer agent", blocked)
		}
		f.agentSeatRefusal(credential, blocked, Object{"projectId": f.project})
	}

	f.agentSeatGovernance("knowledge-role", seat, Object{"knowledgeRole": "contributor"}, 200)
	if f.agentSeatTools(credential)["create_memory"] {
		t.Fatal("A read key silently gained write access")
	}
	writtenKey := f.agentSeatAction(f.alice, "issue-key", write, 200)
	writeCredential := text(writtenKey["credential"])
	if !f.agentSeatTools(writeCredential)["create_memory"] {
		t.Fatal("An explicit contributor write key could not write")
	}
	change := Object{"requestId": newID(), "projectId": f.project, "title": "Useful release context", "text": "Test the App before release."}
	answer, message, failed := f.tool(writeCredential, "create_memory", change)
	if failed || answer["status"] != "published" {
		t.Fatalf("Contributor write failed: %v %s", answer, message)
	}
	if got := field(field(field(answer["receipt"], "event"), "resource"), "owner"); got != seat {
		t.Fatalf("Contributor write attributed to %v, want agent seat %s", got, seat)
	}
	f.agentSeatRefusal(writeCredential, "create_memory", merge(change, Object{"requestId": newID(), "audience": audiencePersonal}))
	rejected := f.agentSeatRefusal(writeCredential, "create_memory", merge(change, Object{"requestId": newID(), "text": credential}))
	if strings.Contains(Canonical(rejected), credential) || credentialKind(credential) != "thencee_credential" {
		t.Fatal("A transcript containing the raw agent key was not safely refused")
	}
	f.agentSeatGovernance("knowledge-role", seat, Object{"knowledgeRole": "consumer"}, 200)
	f.agentSeatRefusal(writeCredential, "create_memory", merge(change, Object{"requestId": newID()}))
	f.agentSeatGovernance("transfer-ownership", seat, nil, 422)
	f.agentSeatGovernance("member-role", seat, Object{"role": "admin"}, 422)

	revokedKey := f.agentSeatAction(f.alice, "revoke-key", Object{"seatId": seat, "keyId": key}, 200)
	if field(revokedKey["key"], "revokedAt") == nil {
		t.Fatal("Key revocation has no timestamp")
	}
	f.call(http.MethodPost, hostedMCPPath, credential, Object{}, 401)
	f.tool(writeCredential, "get_profile", Object{})
	revokedSeat := f.agentSeatAction(f.alice, "revoke-seat", Object{"seatId": seat}, 200)
	if field(revokedSeat["seat"], "revokedAt") == nil || f.member(f.project, seat) {
		t.Fatal("Revoking a seat did not remove its membership")
	}
	f.call(http.MethodPost, hostedMCPPath, writeCredential, Object{}, 401)
	f.agentSeatAction(f.alice, "issue-key", merge(issue, Object{"requestId": newID()}), 409)
}

func TestAgentSeatLiveSponsorAndHostedAccess(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	f.enableAgentSeats()
	f.exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,'admin','contributor')", f.project, f.bob)
	create := Object{"name": "Project assistant", "knowledgeRole": "contributor", "requestId": newID()}
	seat := field(f.agentSeatAction(f.bob, "create", create, 200)["seat"], "id")
	issue := Object{"seatId": seat, "requestId": newID(), "write": true}
	f.agentSeatAction(f.alice, "issue-key", issue, 403)
	credential := text(f.agentSeatAction(f.bob, "issue-key", issue, 200)["credential"])
	if !f.agentSeatTools(credential)["create_memory"] {
		t.Fatal("Explicit write key cannot publish on a self-hosted project")
	}
	f.agentSeatGovernance("knowledge-role", f.bob, Object{"knowledgeRole": "consumer"}, 200)
	if f.agentSeatTools(credential)["create_memory"] {
		t.Fatal("Sponsor demotion did not remove access to write tools")
	}
	f.agentSeatAction(f.bob, "create", merge(create, Object{"requestId": newID()}), 403)
	f.agentSeatAction(f.bob, "issue-key", merge(issue, Object{"requestId": newID()}), 403)
	f.agentSeatGovernance("knowledge-role", f.bob, Object{"knowledgeRole": "contributor"}, 200)

	f.exec("update orka.hosted_mcp_project_access set enabled=false,changed_at=clock_timestamp() where project_id=$1", f.project)
	f.call(http.MethodPost, hostedMCPPath, credential, Object{}, 401)
	f.agentSeatAction(f.bob, "issue-key", merge(issue, Object{"requestId": newID()}), 409)
	f.exec("update orka.hosted_mcp_project_access set enabled=true,changed_at=clock_timestamp() where project_id=$1", f.project)
	f.call(http.MethodPost, hostedMCPPath, credential, Object{}, 401)
	issued := f.agentSeatAction(f.bob, "issue-key", merge(issue, Object{"requestId": newID()}), 200)
	credential = text(issued["credential"])
	f.tool(credential, "get_profile", Object{})

	f.agentSeatGovernance("member-role", f.bob, Object{"role": "member"}, 200)
	f.call(http.MethodPost, hostedMCPPath, credential, Object{}, 401)
	f.agentSeatGovernance("member-role", f.bob, Object{"role": "admin"}, 200)
	f.call(http.MethodPost, hostedMCPPath, credential, Object{}, 401)
	if f.member(f.project, text(seat)) ||
		f.count("select count(*) from orka.agent_seat_keys where seat_id=$1 and revoked_at is null", seat) != 0 {
		t.Fatal("Revocation did not permanently retire the sponsor's seats and keys")
	}
}

func TestAgentSeatKeyBindsStandaloneResource(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.enableAgentSeats()
	gatewayKey := strings.Repeat("a", 64)
	const standalone = "https://mcp.example.test"
	if err := configureHostedMCPGateway(&f.api.Settings, map[string]string{
		"ORKA_HOSTED_MCP_PUBLIC_URL":  standalone + hostedMCPStandalonePath,
		"ORKA_HOSTED_MCP_GATEWAY_KEY": gatewayKey, "ORKA_HOSTED_MCP_PREFER_STANDALONE": "true",
	}); err != nil {
		t.Fatal(err)
	}
	seat := field(f.agentSeatAction(f.alice, "create", Object{
		"name": "Release assistant", "knowledgeRole": "consumer", "requestId": newID(),
	}, 200)["seat"], "id")
	issued := f.agentSeatAction(f.alice, "issue-key", Object{
		"seatId": seat, "write": false, "requestId": newID(),
	}, 200)
	credential := text(issued["credential"])
	if field(issued["key"], "resource") != standalone+hostedMCPStandalonePath {
		t.Fatalf("Key is not bound to the configured standalone endpoint")
	}
	f.call(http.MethodPost, hostedMCPPath, credential, Object{}, 401)
	req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, standalone+hostedMCPInternalPath, strings.NewReader(
		`{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_profile"}}`))
	req.Header.Set("Authorization", "Bearer "+credential)
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set(hostedMCPGatewayHeader, gatewayKey)
	rec := httptest.NewRecorder()
	f.api.ServeHTTP(rec, req)
	if rec.Code != 200 || !strings.Contains(rec.Body.String(), text(seat)) {
		t.Fatalf("Standalone endpoint did not authenticate the seat: %d %s", rec.Code, rec.Body)
	}
}
