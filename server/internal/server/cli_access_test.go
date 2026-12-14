package server

import (
	"context"
	"encoding/json"
	"errors"
	"maps"
	"net/http"
	"os"
	"slices"
	"strings"
	"testing"
)

func TestHostedMCPCLIRouteTable(t *testing.T) {
	item := privateCloudItemsPath + "/" + newID()
	blob := "/v2/blobs/" + newID() + "/" + strings.Repeat("a", 64)
	for _, tc := range []struct {
		method, path             string
		allowed, write, personal bool
	}{
		{http.MethodGet, "/v2/projects", true, false, false},
		{http.MethodGet, "/v2/projects/capabilities", true, false, false},
		{http.MethodGet, "/v2/profile", true, false, false},
		{http.MethodGet, "/v2/sync/pull", true, false, false},
		{http.MethodGet, syncReceiptsPath, true, false, false},
		{http.MethodGet, cliCredentialPath, true, false, false},
		{http.MethodDelete, cliCredentialPath, true, false, false},
		{http.MethodGet, blob, true, false, false},
		{http.MethodPut, blob, true, true, false},
		{http.MethodPost, blobLinksPath, true, false, false},
		{http.MethodPost, "/v2/devices", true, false, false},
		{http.MethodPost, "/v2/presence", true, false, false},
		{http.MethodPost, "/v2/governance/action", true, false, false},
		{http.MethodPost, cliHandoffPath, true, false, false},
		// The desktop heartbeats for sync requests; thencee never collects them.
		{http.MethodPost, "/v2/sync/heartbeat", false, false, false},
		{http.MethodPost, "/v2/sync/report", true, false, false},
		{http.MethodPost, "/v2/sync/push", true, true, false},
		{http.MethodPost, "/v2/sharing/selected", true, true, false},
		{http.MethodPost, "/v2/sharing/selected/reconcile", true, true, false},
		{http.MethodPost, "/v2/sessions/copy", true, true, false},
		{http.MethodPost, "/v2/sessions/resolve", true, true, false},
		{http.MethodPost, "/v2/sessions/reconcile", true, true, false},
		{http.MethodPost, teamSessionBlobsPath, true, true, false},
		{http.MethodGet, privateCloudItemsPath, true, false, true},
		{http.MethodGet, item, true, false, true},
		{http.MethodPost, privateCloudItemsPath, true, true, true},
		{http.MethodPost, privateCloudProjectsPath, true, true, true},
		{http.MethodDelete, item, true, true, true},
		{http.MethodGet, "/v2/connector/tools", false, false, false},
		{http.MethodPost, "/v2/connector/tools", false, false, false},
		{http.MethodPost, "/v2/invites", false, false, false},
		{http.MethodPost, "/v2/join", false, false, false},
		{http.MethodPost, "/v2/projects", false, false, false},
		{http.MethodPost, "/v2/projects/action", false, false, false},
		{http.MethodPost, "/v2/projects/sources", false, false, false},
		{http.MethodPut, "/v2/profile", false, false, false},
		{http.MethodGet, "/v2/devices", false, false, false},
		// thencee reads the Only me settings; changing capture needs a writing sign-in.
		{http.MethodGet, privateCloudSettingsPath, true, false, false},
		{http.MethodPost, privateCloudSettingsPath, true, true, false},
		{http.MethodPut, privateCloudSettingsPath, false, false, false},
		{http.MethodGet, cloudSessionPreferencesPath, false, false, false},
		{http.MethodGet, privateCloudProjectsPath, false, false, false},
		{http.MethodGet, hostedMCPConnectionsPath, false, false, false},
		{http.MethodGet, "/v2/inbox/messages", false, false, false},
		{http.MethodGet, handoffsPath, false, false, false},
		{http.MethodGet, artifactsPath, false, false, false},
		{http.MethodPost, "/v2/github/action", false, false, false},
		{http.MethodPost, cliCredentialPath, false, false, false},
		{http.MethodGet, cliHandoffPath, false, false, false},
	} {
		allowed, write, personal := cliRoute(tc.method, tc.path)
		if allowed != tc.allowed || write != tc.write || personal != tc.personal {
			t.Errorf("%s %s = %v %v %v, want %v %v %v", tc.method, tc.path, allowed, write, personal, tc.allowed, tc.write, tc.personal)
		}
	}
	allowed := map[string]bool{"catalog": false, "requests": false, "request": false, "installation": false, "read-notification": false, "submit": true}
	if len(cliGovernanceActions) != len(allowed) {
		t.Errorf("thencee may call %d governance actions, want %d: %v", len(cliGovernanceActions), len(allowed), cliGovernanceActions)
	}
	for action, write := range allowed {
		if got, ok := cliGovernanceActions[action]; !ok || got != write {
			t.Errorf("governance action %s = %v %v", action, got, ok)
		}
	}
	for _, action := range []string{"decide", "policy", "activate", "access", "inherit", "resource", "request-access", "logs", "private-saving", "remove-member",
		"knowledge-roles-preview", "knowledge-roles-confirm", "knowledge-role"} {
		if _, ok := cliGovernanceActions[action]; ok {
			t.Errorf("CLI may call governance action %s", action)
		}
	}
}

func TestHostedMCPCLIGrantMapping(t *testing.T) {
	grant := &cliGrant{}
	grant.types = []string{"context", "sessions"}
	for kind, reads := range map[string]bool{"memory": true, "instructions": true, "plan": true, "skill": false, "session": false} {
		if grant.reads(kind) != reads || grant.writes(kind) {
			t.Fatalf("read-only %s: reads=%v writes=%v", kind, grant.reads(kind), grant.writes(kind))
		}
	}
	grant.write = true
	if grant.writes("session") || grant.reads("session") || !grant.writes("plan") || grant.writes("skill") {
		t.Fatal("a writing grant saves exactly the kinds it reads")
	}
	if kinds := stringsOf(grant.view()["kinds"]); !slices.Equal(kinds, []string{"memory", "instructions", "plan"}) ||
		!slices.Equal(grant.privateKinds(true), kinds) || !slices.Equal(grant.privateKinds(false), kinds) {
		t.Fatalf("kinds and write must describe the grant: %v", kinds)
	}
	grant.types = append(grant.types, "session_tools")
	if !grant.reads("session") || !grant.writes("session") {
		t.Fatal("sessions with session tools are readable and writable")
	}
	var account *cliGrant
	if kinds := account.privateKinds(true); !slices.Equal(kinds, hostedMCPPrivateKinds) {
		t.Fatalf("an account may use every Only me kind: %v", kinds)
	}
	if kinds := (&cliGrant{}).privateKinds(false); kinds == nil || len(kinds) != 0 {
		t.Fatalf("an empty grant must filter out every kind, got %#v", kinds)
	}
	owner := Object{"mode": "publish", "create": "publish", "canShare": true}
	if capped := grant.capAccess(Object{"kind": "plan"}, owner); capped["mode"] != "publish" || capped["create"] != "publish" || flag(capped["canShare"]) {
		t.Fatalf("writable plan: %v", capped)
	}
	if capped := grant.capAccess(Object{"kind": "skill"}, owner); capped["mode"] != "hidden" || capped["create"] != "hidden" {
		t.Fatalf("skills are not granted: %v", capped)
	}
	grant.write = false
	if capped := grant.capAccess(Object{"kind": "memory", "source": "shared", "logicalPath": "instructions/AGENTS.md"}, owner); capped["mode"] != "read" || capped["create"] != "hidden" {
		t.Fatalf("read-only instructions: %v", capped)
	}
	if owner["canShare"] != true {
		t.Fatal("capping changed the member's own decision")
	}
	for _, token := range []string{"thencee_cli_" + strings.Repeat("A", 43), "thencee_cli_" + strings.Repeat("-", 42) + "_"} {
		if !cliCredentialPattern.MatchString(token) || !handoffHasSecret("token "+token) {
			t.Fatalf("credential pattern or secret detection missed %s", token)
		}
	}
	for _, token := range []string{"thencee_cli_" + strings.Repeat("A", 42), "thencee_cli_" + strings.Repeat("A", 44), "thencee_ticket_" + strings.Repeat("A", 43)} {
		if cliCredentialPattern.MatchString(token) {
			t.Fatalf("credential pattern accepted %s", token)
		}
	}
	// A ticket is a bearer credential for its 10 minutes, so a handoff that
	// carries one is refused like one that carries a credential.
	for _, secret := range []string{"thencee_cli_" + strings.Repeat("A", 43), cliTicketPrefix + strings.Repeat("A", 43), cliTicketPrefix + strings.Repeat("-", 42) + "_"} {
		input := handoffTestInput()
		input["turns"].([]Object)[0]["text"] = "Run npx thencee login --ticket " + secret
		_, _, _, err := parseHandoffCreate(jsonBytes(input))
		var failure *HTTPError
		if !errors.As(err, &failure) || failure.Status != 422 || failure.Code != "HANDOFF_SECRET" {
			t.Fatalf("a handoff carrying %s was not refused: %v", secret, err)
		}
	}
}

// cliFixtureData reads the protocol fixture the CLI also tests against.
func cliFixtureData(t *testing.T) Object {
	t.Helper()
	raw, err := os.ReadFile("../../packages/protocol/fixtures/cli-login.json")
	if err != nil {
		t.Fatal(err)
	}
	fixture, err := decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	return object(fixture)
}

func TestHostedMCPCLIProtocolFixture(t *testing.T) {
	fixture := cliFixtureData(t)
	for name, value := range map[string]any{"cliLoginRequest": fixture["loginRequest"], "cliLoginResponse": fixture["loginResponse"],
		"cliCredentialStatus": fixture["credentialStatus"], "cliConnectionList": fixture["connectionList"], "hostedMCPServer": fixture["hostedMcpServer"]} {
		if _, err := ValidateContract(name, value); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
	}
	for _, request := range array(fixture["invalidLoginRequests"]) {
		if _, err := ValidateContract("cliLoginRequest", request); err == nil {
			t.Fatalf("accepted %v", request)
		}
	}
}

// expectCLIError checks a response body against an error in the CLI fixture.
func expectCLIError(t *testing.T, body Object, name string) {
	t.Helper()
	want := object(field(field(cliFixtureData(t)["errors"], name), "body"))
	if body["error"] != want["error"] || body["code"] != want["code"] {
		t.Fatalf("%s: got %v, want %v", name, body, want)
	}
}

// login exchanges a ticket and returns the response.
func (f *cliFixture) login(ticket string, status int) Object {
	f.t.Helper()
	return f.call(http.MethodPost, cliLoginPath, "", Object{"ticket": ticket, "platform": "linux", "clientVersion": "0.1.0"}, status)
}

// signIn creates a ticket on a connection and returns the CLI credential.
func (f *cliFixture) signIn(access string) string {
	f.t.Helper()
	return text(f.login(f.ticket(access, nil), http.StatusCreated)["credential"])
}

// upload stores a blob in a project and returns its file entry.
func (f *cliFixture) upload(token, project, name, body string, status int) Object {
	f.t.Helper()
	hash := bytesHash([]byte(body))
	rec := f.request(http.MethodPut, "/v2/blobs/"+project+"/"+hash, map[string]string{"Authorization": "Bearer " + token}, body)
	if rec.Code != status {
		f.t.Fatalf("blob upload -> %d, want %d: %s", rec.Code, status, rec.Body)
	}
	return Object{"path": name, "hash": hash, "size": len(body), "executable": false}
}

// expectKeys fails unless an answer carries exactly these fields. The
// protocol accepts fields a later server adds, so this is what catches one
// that shouldn't reach thencee.
func expectKeys(t *testing.T, what string, value any, keys ...string) {
	t.Helper()
	slices.Sort(keys)
	if got := slices.Sorted(maps.Keys(object(value))); !slices.Equal(got, keys) {
		t.Fatalf("%s carries %v, want %v", what, got, keys)
	}
}

func cliResource(kind, id string, file Object) Object {
	resource := Object{"resourceId": id, "kind": kind, "source": "codex", "logicalPath": "codex/" + id + ".md", "title": "CLI " + kind,
		"deleted": false, "files": []any{file}}
	if kind == "skill" {
		resource["source"], resource["logicalPath"] = "shared", "cli-skill-"+id[:8]
	}
	return resource
}

func cliChange(project, device string, resource Object) Object {
	return Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": 0, "resource": resource}
}

// pulled lists the resource IDs and access modes a token's pull returns.
func (f *cliFixture) pulled(token, project string) map[string]Object {
	f.t.Helper()
	result := f.call(http.MethodGet, "/v2/sync/pull?projectId="+project+"&governance=1", token, nil, 200)
	resources := map[string]Object{}
	for _, event := range array(result["events"]) {
		resource := object(field(event, "resource"))
		resources[text(resource["resourceId"])] = object(resource["access"])
	}
	return resources
}

func TestHostedMCPCLISignInAndEnforcement(t *testing.T) {
	testCLISignInAndEnforcement(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLISignInAndEnforcement(t *testing.T) {
	testCLISignInAndEnforcement(t, newCLIFixture(t, "self-hosted"))
}

func testCLISignInAndEnforcement(t *testing.T, f *cliFixture) {
	expectError := func(body Object, name string) {
		t.Helper()
		expectCLIError(t, body, name)
	}

	// Alice's desktop shares one item of each kind in her project.
	desktop := newID()
	f.call(http.MethodPost, "/v2/devices", f.alice, Object{"id": desktop, "name": "Mac", "privateName": "Alice's Mac"}, 200)
	seeded := map[string]string{}
	for _, kind := range []string{"plan", "memory", "skill", "session"} {
		id, name := newID(), "content.md"
		if kind == "skill" {
			name = "SKILL.md"
		} else if kind == "session" {
			name = "session.jsonl"
		}
		file := f.upload(f.alice, f.project, name, "Alice's "+kind+"\n", 200)
		receipt := f.call(http.MethodPost, "/v2/sync/push", f.alice, cliChange(f.project, desktop, cliResource(kind, id, file)), 200)
		if flag(receipt["conflict"]) {
			t.Fatalf("seeding %s: %v", kind, receipt)
		}
		seeded[kind] = id
	}
	sessionBlob := bytesHash([]byte("Alice's session\n"))
	planBlob := bytesHash([]byte("Alice's plan\n"))
	privateSession, privateNote := newID(), newID()
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": privateNote, "kind": "memory", "title": "Only me note",
		"content": Object{"text": "private note"}}, 200)
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": privateSession, "kind": "session", "title": "Only me session",
		"content": Object{"format": "orka-transcript-v1", "provider": "codex", "includeToolCalls": false, "turns": []any{Object{"role": "user", "text": "hi"}}}}, 200)

	// Read-only: context and skills in Alice's own project, and her Only me items.
	readAccess, readConnection := f.connect(f.alice, []string{"context", "skills", hostedMCPCLILogin}, []string{f.project}, true, false)
	ticket := f.ticket(readAccess, Object{"label": "ci box"})
	login := f.call(http.MethodPost, cliLoginPath, "", Object{"ticket": ticket, "label": "build box", "platform": "linux", "clientVersion": "0.1.0"}, http.StatusCreated)
	if _, err := ValidateContract("cliLoginResponse", login); err != nil {
		t.Fatalf("login response breaks the contract: %v %v", login, err)
	}
	expectKeys(t, "the login response", login, "credential", "credentialId", "expiresAt", "accountId", "server", "grant")
	expectKeys(t, "the grant", login["grant"], "connectionId", "clientName", "projectIds", "personal", "kinds", "write")
	grant := object(login["grant"])
	if login["accountId"] != f.alice || login["server"] != f.origin || grant["connectionId"] != readConnection || flag(grant["write"]) ||
		!slices.Equal(stringsOf(grant["projectIds"]), []string{f.project}) || !slices.Equal(stringsOf(grant["kinds"]), []string{"memory", "instructions", "plan", "skill"}) {
		t.Fatalf("unexpected login: %v", login)
	}
	if f.count("select count(*) from orka.cli_credentials where id=$1 and token_hash=$2 and label='build box' and platform='linux' and not write and expires_at>now()+interval '29 days'",
		login["credentialId"], cliCredentialHash(text(login["credential"]))) != 1 {
		t.Fatal("the credential was not stored as a hash with its label")
	}
	// A replayed ticket signs out what it produced and says so. Once nothing
	// is left to sign out, it fails the same way as an unknown ticket.
	expectError(f.login(ticket, 400), "replayedTicket")
	expectError(f.call(http.MethodGet, cliCredentialPath, text(login["credential"]), nil, 401), "credentialInvalid")
	expectError(f.login(ticket, 400), "invalidTicket")
	expectError(f.login(cliTicketPrefix+strings.Repeat("A", 43), 400), "invalidTicket")
	for _, body := range []string{`{}`, `{"ticket":"` + f.ticket(readAccess, nil) + `","server":"x"}`, `not json`} {
		rec := f.request(http.MethodPost, cliLoginPath, nil, body)
		var failure Object
		if rec.Code != 400 || json.Unmarshal(rec.Body.Bytes(), &failure) != nil {
			t.Fatalf("malformed login -> %d: %s", rec.Code, rec.Body)
		}
		expectError(failure, "invalidRequest")
	}
	unused := f.ticket(readAccess, nil)
	if rec := f.request(http.MethodPost, cliLoginPath, map[string]string{"Authorization": "Bearer " + f.alice}, `{"ticket":"`+unused+`"}`); rec.Code != 400 {
		t.Fatalf("login with an Authorization header -> %d", rec.Code)
	}
	if rec := f.request(http.MethodPost, cliLoginPath, nil, `{"ticket":"`+unused+`","label":"`+strings.Repeat(" ", 4096)+`"}`); rec.Code != 413 {
		t.Fatalf("oversized login -> %d", rec.Code)
	}
	f.login(unused, http.StatusCreated)
	if rec := f.request(http.MethodGet, cliLoginPath, nil, ""); rec.Code != 404 {
		t.Fatalf("GET login -> %d", rec.Code)
	}
	reader := f.signIn(readAccess)
	status := f.call(http.MethodGet, cliCredentialPath, reader, nil, 200)
	if _, err := ValidateContract("cliCredentialStatus", status); err != nil || status["accountId"] != f.alice {
		t.Fatalf("credential status: %v %v", status, err)
	}
	expectKeys(t, "the credential status", status, "credentialId", "expiresAt", "accountId", "grant")
	expectKeys(t, "its grant", status["grant"], "connectionId", "clientName", "projectIds", "personal", "kinds", "write")
	f.call(http.MethodGet, cliCredentialPath, f.alice, nil, 404)

	// Routes outside the list are refused before they run.
	for _, route := range [][2]string{{http.MethodGet, "/v2/connector/tools"}, {http.MethodPut, "/v2/profile"}, {http.MethodPost, "/v2/projects"},
		{http.MethodPut, privateCloudSettingsPath}, {http.MethodGet, "/v2/devices"}, {http.MethodPost, "/v2/invites"}} {
		expectError(f.call(route[0], route[1], reader, Object{"projectId": f.project}, 403), "routeUnavailable")
	}
	expectError(f.call(http.MethodPost, "/v2/governance/action", reader, Object{"action": "decide", "input": Object{"projectId": f.project}}, 403), "routeUnavailable")
	expectError(f.call(http.MethodPost, "/v2/sync/push", reader, Object{}, 403), "readOnly")
	expectError(f.call(http.MethodPost, "/v2/governance/action", reader, Object{"action": "submit", "input": Object{"projectId": f.project}}, 403), "readOnly")
	f.call(http.MethodPost, hostedMCPPath, reader, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 401)

	// Reads stay inside the grant.
	listed := f.request(http.MethodGet, "/v2/projects", map[string]string{"Authorization": "Bearer " + reader}, "")
	var catalog []Object
	if err := json.Unmarshal(listed.Body.Bytes(), &catalog); err != nil || len(catalog) != 1 || catalog[0]["id"] != f.project {
		t.Fatalf("project list: %s", listed.Body)
	}
	// The fixture accounts have no profile yet, which the route reports itself.
	if profile := f.call(http.MethodGet, "/v2/profile", reader, nil, 404); profile["error"] != "Profile not set up yet" {
		t.Fatalf("profile: %v", profile)
	}
	pulled := f.pulled(reader, f.project)
	for kind, id := range seeded {
		access := pulled[id]
		if visible := access != nil; visible != (kind != "session") {
			t.Fatalf("%s visible=%v", kind, visible)
		}
		if access != nil && (access["mode"] != "read" || access["create"] != "hidden" || flag(access["canShare"])) {
			t.Fatalf("the Owner's read-only CLI got %v for %s", access, kind)
		}
	}
	expectError(f.call(http.MethodGet, "/v2/sync/pull?projectId="+f.otherProject, reader, nil, 403), "projectNotGranted")
	if rec := f.request(http.MethodGet, "/v2/blobs/"+f.project+"/"+planBlob, map[string]string{"Authorization": "Bearer " + reader}, ""); rec.Code != 200 {
		t.Fatalf("readable blob -> %d", rec.Code)
	}
	if rec := f.request(http.MethodGet, "/v2/blobs/"+f.project+"/"+sessionBlob, map[string]string{"Authorization": "Bearer " + reader}, ""); rec.Code != 404 {
		t.Fatalf("session blob in an ungoverned project -> %d", rec.Code)
	}
	device := newID()
	f.call(http.MethodPost, "/v2/devices", reader, Object{"id": device, "name": "thencee on Linux", "platform": "linux"}, 200)
	for _, invalid := range []Object{{"id": newID(), "name": "thencee", "platform": "linux", "hardwareFamily": "laptop"},
		{"id": newID(), "name": "thencee"}, {"id": newID(), "name": "thencee", "platform": "linux-x64"}} {
		f.call(http.MethodPost, "/v2/devices", reader, invalid, 400)
	}
	if f.count("select count(*) from orka.devices where id=$1 and owner=$2 and name='Linux' and private_name='thencee on Linux' and hardware_family='generic'", device, f.alice) != 1 {
		t.Fatal("the CLI device was not registered under its platform and its own name")
	}
	if refused := f.call(http.MethodPost, "/v2/presence", reader, Object{"projectId": f.project, "deviceId": device, "sessions": []string{}}, 403); refused["code"] != "not_granted" {
		t.Fatalf("presence without sessions: %v", refused)
	}
	catalogResult := f.call(http.MethodPost, "/v2/governance/action", reader, Object{"action": "catalog", "input": Object{"projectId": f.project}}, 200)
	if len(array(catalogResult["pendingInvites"])) != 0 ||
		field(field(catalogResult["access"], "plan"), "mode") != "read" {
		t.Fatalf("catalog: %v", catalogResult)
	}
	revision := f.count("select (payload->>'revision')::int from orka.resources where project_id=$1 and id=$2", f.project, seeded["skill"])
	f.call(http.MethodPost, "/v2/governance/action", reader, Object{"action": "installation", "input": Object{"projectId": f.project, "resourceId": seeded["skill"], "expectedRevision": revision}}, 200)
	items := f.call(http.MethodGet, privateCloudItemsPath, reader, nil, 200)
	ids := []string{}
	for _, item := range array(items["items"]) {
		ids = append(ids, text(field(item, "id")))
	}
	if !includes(ids, privateNote) || includes(ids, privateSession) {
		t.Fatalf("Only me list: %v", ids)
	}
	f.call(http.MethodGet, privateCloudItemsPath+"/"+privateSession, reader, nil, 404)
	f.call(http.MethodGet, privateCloudItemsPath+"/"+privateNote, reader, nil, 200)
	expectError(f.call(http.MethodPost, privateCloudItemsPath, reader, Object{"id": newID(), "kind": "memory", "title": "x", "content": Object{"text": "x"}}, 403), "readOnly")

	// The Only me pause stops CLI access to Only me items.
	f.exec("insert into orka.cloud_session_preferences(owner_id,private_mcp_read) values($1,false) on conflict(owner_id) do update set private_mcp_read=false", f.alice)
	f.call(http.MethodGet, privateCloudItemsPath, reader, nil, 403)
	f.exec("update orka.cloud_session_preferences set private_mcp_read=true where owner_id=$1", f.alice)
	f.call(http.MethodGet, privateCloudItemsPath, reader, nil, 200)

	// Writing: context and sessions in both projects, without session tools.
	// The sign-in reads no session, so it lists no session kind and saves none.
	writeAccess, _ := f.connect(f.alice, []string{"context", "sessions", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project, f.otherProject}, true, true)
	writer := f.signIn(writeAccess)
	if grant := object(f.alive(writer, 200)["grant"]); !flag(grant["write"]) || !slices.Equal(stringsOf(grant["kinds"]), []string{"memory", "instructions", "plan"}) {
		t.Fatalf("writer grant: %v", grant)
	}
	cliDevice := newID()
	f.call(http.MethodPost, "/v2/devices", writer, Object{"id": cliDevice, "name": "thencee on macOS", "platform": "macos"}, 200)
	plan, session, skill := newID(), newID(), newID()
	planFile := f.upload(writer, f.project, "content.md", "CLI plan\n", 200)
	receipt := f.call(http.MethodPost, "/v2/sharing/selected", writer, cliChange(f.project, cliDevice, cliResource("plan", plan, planFile)), 200)
	if receipt["status"] != "published" {
		t.Fatalf("CLI plan: %v", receipt)
	}
	sessionFile := f.upload(writer, f.project, "session.jsonl", "{}\n", 200)
	for _, path := range []string{"/v2/sync/push", "/v2/sharing/selected"} {
		expectError(f.call(http.MethodPost, path, writer, cliChange(f.project, cliDevice, cliResource("session", session, sessionFile)), 403), "kindNotGranted")
	}
	// Reconciling an unknown request would record its cancellation.
	unknown := Object{"projectId": f.project, "deviceId": cliDevice, "id": newID()}
	for path, body := range map[string]Object{"/v2/sessions/reconcile": unknown, "/v2/sharing/selected/reconcile": merge(unknown,
		Object{"resourceId": session, "changeHash": bytesHash([]byte("change")), "reviewHash": bytesHash([]byte("review"))})} {
		if refused := f.call(http.MethodPost, path, writer, body, 403); refused["code"] != "not_granted" {
			t.Fatalf("%s without session writes: %v", path, refused)
		}
	}
	if f.count("select count(*) from orka.receipts where project_id=$1 and author=$2 and payload ? 'sessionUploadCancelled'", f.project, f.alice) != 0 {
		t.Fatal("a sign-in that can't save sessions recorded a session cancellation")
	}
	expectError(f.call(http.MethodPost, privateCloudItemsPath, writer, Object{"id": newID(), "kind": "session", "title": "CLI session",
		"content": Object{"format": "orka-transcript-v1", "provider": "codex", "includeToolCalls": false, "turns": []any{Object{"role": "user", "text": "hi"}}}}, 403), "kindNotGranted")
	// Skills are outside the grant. A new skill and a change to Alice's team
	// skill both learn that from the grant, before any project rule.
	skillFile := f.upload(writer, f.project, "SKILL.md", "# CLI skill\n", 200)
	expectError(f.call(http.MethodPost, "/v2/sync/push", writer, cliChange(f.project, cliDevice, cliResource("skill", skill, skillFile)), 403), "kindNotGranted")
	teamSkill := cliChange(f.project, cliDevice, cliResource("skill", seeded["skill"], skillFile))
	teamSkill["baseRevision"] = revision
	for _, path := range []string{"/v2/sync/push", "/v2/sharing/selected"} {
		expectError(f.call(http.MethodPost, path, writer, teamSkill, 403), "kindNotGranted")
	}
	pulled = f.pulled(writer, f.project)
	if pulled[plan]["mode"] != "publish" || pulled[seeded["session"]] != nil || pulled[seeded["skill"]] != nil {
		t.Fatalf("writer pull: %v", pulled)
	}
	if owner := f.pulled(f.alice, f.project); owner[seeded["session"]] == nil || owner[seeded["skill"]] == nil || owner[session] != nil || owner[skill] != nil {
		t.Fatalf("the CLI grant narrowed the desktop, or the CLI saved a kind outside it: %v", owner)
	}
	for _, sessions := range [][]string{{seeded["session"]}, {}} {
		if refused := f.call(http.MethodPost, "/v2/presence", writer, Object{"projectId": f.project, "deviceId": cliDevice, "sessions": sessions}, 403); refused["code"] != "not_granted" {
			t.Fatalf("presence without readable sessions: %v", refused)
		}
	}
	saved := newID()
	f.call(http.MethodPost, privateCloudItemsPath, writer, Object{"id": saved, "kind": "plan", "title": "CLI note", "content": Object{"text": "saved by thencee"}}, 200)
	privateSkill := newID()
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": privateSkill, "kind": "skill", "title": "Only me skill",
		"content": Object{"files": []any{Object{"path": "SKILL.md", "content": "# Only me skill\n"}}}}, 200)
	if filed := f.call(http.MethodPost, privateCloudProjectsPath, writer, Object{"projectId": f.project, "ids": []string{saved, privateSkill}}, 200); number(filed["updated"]) != 1 {
		t.Fatalf("the CLI filed a kind it can't save: %v", filed)
	}
	f.call(http.MethodDelete, privateCloudItemsPath+"/"+saved+"?expectedRevision=1", writer, nil, 200)
	f.call(http.MethodDelete, privateCloudItemsPath+"/"+newID()+"?expectedRevision=1", writer, nil, 404)
	for _, id := range []string{privateSession, privateSkill} {
		f.call(http.MethodDelete, privateCloudItemsPath+"/"+id+"?expectedRevision=1", writer, nil, 404)
	}

	// In Bob's governed project Alice may only suggest plans, and so may her CLI.
	policy := defaultProjectRules()
	policy["plan"] = Object{"mode": "suggest", "create": "suggest", "canShare": false}
	f.exec("update orka.projects set governed=true,policy=$2,policy_revision=policy_revision+1 where id=$1", f.otherProject, policy)
	governed := map[string]string{"Authorization": "Bearer " + writer}
	suggestion := newID()
	file := f.upload(writer, f.otherProject, "content.md", "Suggested plan\n", 200)
	rec := f.request(http.MethodPost, "/v2/sharing/selected", governed, string(jsonBytes(cliChange(f.otherProject, cliDevice, cliResource("plan", suggestion, file)))))
	var shared Object
	if rec.Code != 200 || json.Unmarshal(rec.Body.Bytes(), &shared) != nil || shared["status"] != "approval_required" {
		t.Fatalf("governed share -> %d: %s", rec.Code, rec.Body)
	}
	rec = f.request(http.MethodPost, "/v2/governance/action", governed, string(jsonBytes(Object{"action": "requests", "input": Object{"projectId": f.otherProject}})))
	var requests []Object
	if rec.Code != 200 || json.Unmarshal(rec.Body.Bytes(), &requests) != nil || len(requests) != 1 || requests[0]["resourceId"] != suggestion {
		t.Fatalf("requests -> %d: %s", rec.Code, rec.Body)
	}
	rec = f.request(http.MethodPost, "/v2/governance/action", governed, string(jsonBytes(Object{"action": "request", "input": Object{"projectId": f.otherProject, "id": requests[0]["id"]}})))
	if rec.Code != 200 {
		t.Fatalf("request detail -> %d: %s", rec.Code, rec.Body)
	}

	// Narrowing the connection narrows the CLI on its next request.
	f.exec("update orka.hosted_mcp_project_access set enabled=false,changed_at=now() where project_id=$1", f.otherProject)
	expectError(f.call(http.MethodGet, "/v2/sync/pull?projectId="+f.otherProject+"&governance=1", writer, nil, 403), "projectNotGranted")
	f.exec("update orka.projects set archived_at=now() where id=$1", f.project)
	if refused := f.call(http.MethodGet, "/v2/sync/pull?projectId="+f.project, writer, nil, 403); refused["code"] != string(deniedProjectArchived) {
		t.Fatalf("archived project: %v", refused)
	}
}

// A sign-in with sessions and their tool records reads sessions, so it saves
// them too: it pushes, retries, updates and reconciles them, and reports
// presence on its own session under its platform's name.
func TestHostedMCPCLISessionWrites(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.exec("insert into orka.members values($1,$2,'member')", f.project, f.bob)
	access, _ := f.connect(f.alice, []string{"sessions", "session_tools", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	cli := f.signIn(access)
	if grant := object(f.alive(cli, 200)["grant"]); !flag(grant["write"]) || !slices.Equal(stringsOf(grant["kinds"]), []string{"session"}) {
		t.Fatalf("session grant: %v", grant)
	}
	device := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": "thencee on Linux", "platform": "linux"}, 200)
	revisionOf := func(receipt Object) int64 {
		t.Helper()
		if flag(receipt["conflict"]) {
			t.Fatalf("conflict: %v", receipt)
		}
		return number(field(field(receipt["event"], "resource"), "revision"))
	}

	session := newID()
	first := cliChange(f.project, device, cliResource("session", session, f.upload(cli, f.project, "session.jsonl", "{\"turn\":1}\n", 200)))
	revision := revisionOf(f.call(http.MethodPost, "/v2/sync/push", cli, first, 200))
	if retried := revisionOf(f.call(http.MethodPost, "/v2/sync/push", cli, first, 200)); retried != revision {
		t.Fatalf("the retry returned revision %d, want %d", retried, revision)
	}
	update := cliChange(f.project, device, cliResource("session", session, f.upload(cli, f.project, "session.jsonl", "{\"turn\":2}\n", 200)))
	update["baseRevision"] = revision
	if updated := revisionOf(f.call(http.MethodPost, "/v2/sync/push", cli, update, 200)); updated <= revision {
		t.Fatalf("the update has revision %d after %d", updated, revision)
	}
	if access := f.pulled(cli, f.project)[session]; access["mode"] != "publish" {
		t.Fatalf("the CLI can't read back its session: %v", access)
	}
	reconcile := func(id string) Object {
		t.Helper()
		return f.call(http.MethodPost, "/v2/sessions/reconcile", cli, Object{"projectId": f.project, "deviceId": device, "id": id}, 200)
	}
	if accepted := reconcile(text(first["id"])); accepted["status"] != "accepted" || field(field(field(accepted["receipt"], "event"), "resource"), "resourceId") != session {
		t.Fatalf("reconciling the push: %v", accepted)
	}
	if cancelled := reconcile(newID()); cancelled["status"] != "cancelled" {
		t.Fatalf("reconciling an unknown upload: %v", cancelled)
	}

	selected := cliChange(f.project, device, cliResource("session", newID(), f.upload(cli, f.project, "session.jsonl", "{\"turn\":3}\n", 200)))
	if shared := f.call(http.MethodPost, "/v2/sharing/selected", cli, selected, 200); shared["status"] != "published" {
		t.Fatalf("sharing a selected session: %v", shared)
	}
	var changeHash string
	if err := f.store.Pool.QueryRow(t.Context(), "select request_hash from orka.receipts where project_id=$1 and author=$2 and id=$3",
		f.project, f.alice, selected["id"]).Scan(&changeHash); err != nil {
		t.Fatal(err)
	}
	reconciled := f.call(http.MethodPost, "/v2/sharing/selected/reconcile", cli, Object{"projectId": f.project, "deviceId": device, "id": selected["id"],
		"resourceId": field(selected["resource"], "resourceId"), "changeHash": changeHash, "reviewHash": bytesHash([]byte("review"))}, 200)
	if reconciled["status"] != "published" {
		t.Fatalf("reconciling the selected session: %v", reconciled)
	}
	f.call(http.MethodPost, privateCloudItemsPath, cli, Object{"id": newID(), "kind": "session", "title": "CLI session",
		"content": Object{"format": "orka-transcript-v1", "provider": "codex", "includeToolCalls": false, "turns": []any{Object{"role": "user", "text": "hi"}}}}, 200)

	// Presence names the device by its platform for teammates, and by its own
	// name for its owner.
	f.call(http.MethodPost, "/v2/presence", cli, Object{"projectId": f.project, "deviceId": device, "sessions": []string{session}}, 200)
	presence := func(token string) string {
		t.Helper()
		for _, row := range array(f.call(http.MethodGet, "/v2/sync/pull?projectId="+f.project, token, nil, 200)["presence"]) {
			if field(row, "device_id") == device && field(row, "resource_id") == session {
				return text(field(row, "name"))
			}
		}
		return ""
	}
	if teammate, owner, own := presence(f.bob), presence(f.alice), presence(cli); teammate != "Linux" || owner != "thencee on Linux" || own != "thencee on Linux" {
		t.Fatalf("presence names: teammate %q, owner %q, CLI %q", teammate, owner, own)
	}
}

// A writing sign-in for one project is refused in another project its account
// can open, and its trash view lists only the sign-in's active projects.
func TestHostedMCPCLIOutsideTheGrant(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	writer := f.signIn(access)
	body := "outside the grant\n"
	rec := f.request(http.MethodPut, "/v2/blobs/"+f.otherProject+"/"+bytesHash([]byte(body)), map[string]string{"Authorization": "Bearer " + writer}, body)
	if rec.Code != 403 || !strings.Contains(rec.Body.String(), `"code":"not_granted"`) {
		t.Fatalf("blob outside the grant -> %d: %s", rec.Code, rec.Body)
	}
	f.upload(writer, f.project, "content.md", body, 200)
	note := Object{"kind": "plan", "title": "CLI note", "content": Object{"text": "filed by thencee"}}
	if refused := f.call(http.MethodPost, privateCloudItemsPath, writer, merge(note, Object{"id": newID(), "projectId": f.otherProject}), 403); refused["code"] != "not_granted" {
		t.Fatalf("Only me save outside the grant: %v", refused)
	}
	f.call(http.MethodPost, privateCloudItemsPath, writer, merge(note, Object{"id": newID(), "projectId": f.project}), 200)

	both, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project, f.otherProject}, false, false)
	reader := f.signIn(both)
	purged := newID()
	f.exec("insert into orka.project_tombstones(user_id,project_id,deleted_at,expires_at) values($1,$2,now(),now()+interval '1 day')", f.alice, purged)
	t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.Background(), "delete from orka.project_tombstones where user_id=$1", f.alice); err != nil {
			t.Log(err)
		}
	})
	f.exec("update orka.projects set archived_at=now() where id=$1", f.otherProject)
	catalog := func(token string) []string {
		t.Helper()
		rec := f.request(http.MethodGet, "/v2/projects?includeArchived=true&projectLifecycle=1", map[string]string{"Authorization": "Bearer " + token}, "")
		var rows []Object
		if rec.Code != 200 || json.Unmarshal(rec.Body.Bytes(), &rows) != nil {
			t.Fatalf("trash view -> %d: %s", rec.Code, rec.Body)
		}
		ids := []string{}
		for _, row := range rows {
			ids = append(ids, text(row["id"]))
		}
		return ids
	}
	if ids := catalog(reader); !slices.Equal(ids, []string{f.project}) {
		t.Fatalf("the CLI trash view lists %v, want only %s", ids, f.project)
	}
	if ids := catalog(f.alice); len(ids) != 3 || !includes(ids, f.otherProject) || !includes(ids, purged) {
		t.Fatalf("the desktop trash view lost entries: %v", ids)
	}
}

// A consumer's thencee sign-in only reads, even with a write grant. Once the
// seat contributes, the same sign-in publishes.
func TestHostedMCPCLIKnowledgeRoleConsumer(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	project := text(f.call(http.MethodPost, "/v2/projects", f.alice, Object{"name": "Converted", "knowledgeRoles": 1}, 200)["id"])
	t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", project); err != nil {
			t.Log(err)
		}
	})
	f.exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,'member','consumer')", project, f.bob)
	// Alice shares a session the consumer could copy.
	desktop, session := newID(), newID()
	f.call(http.MethodPost, "/v2/devices", f.alice, Object{"id": desktop, "name": "Mac", "privateName": "Alice's Mac"}, 200)
	receipt := f.call(http.MethodPost, "/v2/sync/push", f.alice, cliChange(project, desktop, cliResource("session", session, f.upload(f.alice, project, "session.jsonl", "{\"turn\":1}\n", 200))), 200)

	access, _ := f.connect(f.bob, []string{"context", "sessions", "session_tools", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{project}, false, true)
	cli := f.signIn(access)
	device := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": "thencee on Linux", "platform": "linux"}, 200)
	file := f.upload(cli, project, "content.md", "consumer note\n", 200)
	memory := func() Object { return cliChange(project, device, cliResource("memory", newID(), file)) }
	for name, refused := range map[string]Object{
		"push":           f.call(http.MethodPost, "/v2/sync/push", cli, memory(), 403),
		"selected share": f.call(http.MethodPost, "/v2/sharing/selected", cli, memory(), 403),
		"submit": f.call(http.MethodPost, "/v2/governance/action", cli, Object{"action": "submit", "input": Object{"projectId": project,
			"change": cliChange(project, device, cliResource("plan", newID(), file))}}, 403),
		"session copy": f.call(http.MethodPost, "/v2/sessions/copy", cli, Object{"version": 2, "id": newID(), "projectId": project, "deviceId": device,
			"resourceId": session, "expectedRevision": field(field(receipt["event"], "resource"), "revision")}, 403),
	} {
		if refused["code"] != knowledgeRoleConsumer {
			t.Errorf("%s: %v", name, refused)
		}
	}

	f.exec("update orka.members set knowledge_role='contributor' where project_id=$1 and user_id=$2", project, f.bob)
	if published := f.call(http.MethodPost, "/v2/sync/push", cli, memory(), 200); flag(published["conflict"]) || field(published["event"], "resource") == nil {
		t.Fatalf("a contributor's push: %v", published)
	}
}

func TestHostedMCPCLIPresenceNames(t *testing.T) {
	testCLIPresenceNames(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIPresenceNames(t *testing.T) {
	testCLIPresenceNames(t, newCLIFixture(t, "self-hosted"))
}

// A thencee device's own name reaches only its owner, however hostile.
// Teammates see a public platform name, even when a stored public name
// skipped the trigger that keeps device names private.
func testCLIPresenceNames(t *testing.T, f *cliFixture) {
	f.exec("insert into orka.members values($1,$2,'member')", f.project, f.bob)
	access, _ := f.connect(f.alice, []string{"sessions", "session_tools", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	cli := f.signIn(access)
	const hostile = `<img src=x onerror=alert(1)> Alice's "private" laptop`
	device, session := newID(), newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": hostile, "platform": "linux"}, 200)
	f.call(http.MethodPost, "/v2/sync/push", cli, cliChange(f.project, device, cliResource("session", session, f.upload(cli, f.project, "session.jsonl", "{}\n", 200))), 200)
	f.call(http.MethodPost, "/v2/presence", cli, Object{"projectId": f.project, "deviceId": device, "sessions": []string{session}}, 200)
	presence := func(token string) string {
		t.Helper()
		for _, row := range array(f.call(http.MethodGet, "/v2/sync/pull?projectId="+f.project, token, nil, 200)["presence"]) {
			if field(row, "device_id") == device {
				return text(field(row, "name"))
			}
		}
		return ""
	}
	if teammate, owner := presence(f.bob), presence(f.alice); teammate != "Linux" || owner != hostile {
		t.Fatalf("presence names: teammate %q, owner %q", teammate, owner)
	}

	tx, err := f.store.Pool.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(context.Background())
	for _, statement := range []string{"alter table orka.devices disable trigger keep_device_name_private",
		"update orka.devices set name=$1 where id=$2", "alter table orka.devices enable trigger keep_device_name_private"} {
		args := []any{}
		if strings.HasPrefix(statement, "update") {
			args = []any{hostile, device}
		}
		if _, err := tx.Exec(t.Context(), statement, args...); err != nil {
			t.Fatal(err)
		}
	}
	if err := tx.Commit(t.Context()); err != nil {
		t.Fatal(err)
	}
	if teammate, owner := presence(f.bob), presence(f.alice); teammate != "Mac" || owner != hostile {
		t.Fatalf("a stored public name outside the list: teammate %q, owner %q", teammate, owner)
	}
}

func TestHostedMCPCLIPrivateItemOutsideTheGrant(t *testing.T) {
	testCLIPrivateItemOutsideTheGrant(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIPrivateItemOutsideTheGrant(t *testing.T) {
	testCLIPrivateItemOutsideTheGrant(t, newCLIFixture(t, "self-hosted"))
}

// An Only me item filed in a project outside the grant tells a sign-in neither
// the project's name nor whether its Owner turned Only me saving off, and the
// sign-in can't change, re-file or delete it while that project is live.
func testCLIPrivateItemOutsideTheGrant(t *testing.T, f *cliFixture) {
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	writer := f.signIn(access)
	file := func(project string) string {
		id := newID()
		f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": id, "kind": "plan", "title": "Only me note",
			"content": Object{"text": "filed"}, "projectId": project}, 200)
		return id
	}
	inside, outside := file(f.project), file(f.otherProject)
	read := func(token, id string) Object {
		t.Helper()
		return f.call(http.MethodGet, privateCloudItemsPath+"/"+id, token, nil, 200)
	}
	if item := read(writer, inside); item["projectName"] == nil {
		t.Fatalf("an item in the granted project: %v", item)
	}
	if item, own := read(writer, outside), read(f.alice, outside); item["projectId"] != f.otherProject || item["projectName"] != nil || own["projectName"] == nil {
		t.Fatalf("an item outside the grant: the sign-in reads %v and the account %v", item, own)
	}
	update := Object{"id": outside, "kind": "plan", "title": "Only me note", "content": Object{"text": "updated"}, "expectedRevision": 1}
	for _, saving := range []bool{true, false} {
		f.exec("update orka.projects set private_saving=$2 where id=$1", f.otherProject, saving)
		if refused := f.call(http.MethodPost, privateCloudItemsPath, writer, update, 403); refused["code"] != "not_granted" {
			t.Fatalf("an update naming no project, with Only me saving %v: %v", saving, refused)
		}
	}
	f.exec("update orka.projects set private_saving=true where id=$1", f.otherProject)
	if refused := f.call(http.MethodPost, privateCloudItemsPath, writer, merge(update, Object{"projectId": f.project}), 403); refused["code"] != "not_granted" {
		t.Fatalf("re-filing the item into the grant: %v", refused)
	}
	if refused := f.call(http.MethodDelete, privateCloudItemsPath+"/"+outside+"?expectedRevision=1", writer, nil, 403); refused["code"] != "not_granted" {
		t.Fatalf("deleting the item: %v", refused)
	}
	if item := read(f.alice, outside); item["projectId"] != f.otherProject || number(item["revision"]) != 1 || field(item["content"], "text") != "filed" {
		t.Fatalf("a refused change reached the item: %v", item)
	}
	f.call(http.MethodDelete, privateCloudItemsPath+"/"+inside+"?expectedRevision=1", writer, nil, 200)
	// Once its project is archived, the item belongs to the author's personal space.
	f.exec("update orka.projects set archived_at=now() where id=$1", f.otherProject)
	f.call(http.MethodPost, privateCloudItemsPath, writer, update, 200)
	f.call(http.MethodDelete, privateCloudItemsPath+"/"+outside+"?expectedRevision=2", writer, nil, 200)
}

func TestHostedMCPCLIPrivateItemItCantRead(t *testing.T) {
	testCLIPrivateItemItCantRead(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIPrivateItemItCantRead(t *testing.T) {
	testCLIPrivateItemItCantRead(t, newCLIFixture(t, "self-hosted"))
}

// An Only me item of a kind outside the grant answers an update or a delete as
// a missing item does, wherever it's filed, so a sign-in learns neither that
// it exists nor where it's filed.
func testCLIPrivateItemItCantRead(t *testing.T, f *cliFixture) {
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	writer := f.signIn(access)
	items := map[string]string{"missing": newID()}
	for name, project := range map[string]string{"in no project": "", "in the grant": f.project, "outside the grant": f.otherProject} {
		item := Object{"id": newID(), "kind": "skill", "title": "Only me skill", "content": Object{"files": []any{Object{"path": "SKILL.md", "content": "# Skill\n"}}}}
		if project != "" {
			item["projectId"] = project
		}
		items[name] = text(f.call(http.MethodPost, privateCloudItemsPath, f.alice, item, 200)["id"])
	}
	for name, id := range items {
		update := Object{"id": id, "kind": "plan", "title": "Only me note", "content": Object{"text": "changed"}, "expectedRevision": 1}
		for _, refused := range []Object{f.call(http.MethodPost, privateCloudItemsPath, writer, update, 404),
			f.call(http.MethodDelete, privateCloudItemsPath+"/"+id+"?expectedRevision=1", writer, nil, 404)} {
			if refused["error"] != "Private cloud item unavailable" || refused["code"] != nil {
				t.Fatalf("an item %s: %v", name, refused)
			}
		}
	}
}

func TestHostedMCPCLISecretsInSessionUploads(t *testing.T) {
	testCLISecretsInSessionUploads(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLISecretsInSessionUploads(t *testing.T) {
	testCLISecretsInSessionUploads(t, newCLIFixture(t, "self-hosted"))
}

// A session transcript that shows a thencee ticket or credential is refused as
// credential material, whether it's saved as Only me or staged for the team.
func testCLISecretsInSessionUploads(t *testing.T, f *cliFixture) {
	f.api.Settings.teamCompactSessions = true
	access, _ := f.connect(f.alice, []string{"sessions", "session_tools", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, true, true)
	cli := f.signIn(access)
	device := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": "build box", "platform": "linux"}, 200)
	for _, secret := range []string{cliTicketPrefix + strings.Repeat("A", 43), cliCredentialPrefix + strings.Repeat("B", 43)} {
		transcript := Object{"format": cloudTranscriptFormat, "provider": "codex", "includeToolCalls": false,
			"turns": []Object{{"role": "user", "text": "Run npx thencee login --ticket " + secret}}}
		for name, refused := range map[string]Object{
			"Only me": f.call(http.MethodPost, privateCloudItemsPath, cli, Object{"id": newID(), "kind": "session", "title": "Sign in", "content": transcript}, 400),
			"team": f.call(http.MethodPost, teamSessionBlobsPath, cli, Object{"projectId": f.project, "resourceId": newID(), "requestId": newID(),
				"deviceId": device, "title": "Sign in", "content": transcript}, 400),
		} {
			if refused["error"] != "Session contains unredacted credential material" || refused["code"] != credentialDetected ||
				refused["secretKind"] != "thencee_credential" || strings.Contains(string(jsonBytes(refused)), secret) {
				t.Fatalf("%s session showing %s: %v", name, secret[:15], refused)
			}
		}
	}
}

func TestHostedMCPCLIKindRefusals(t *testing.T) {
	testCLIKindRefusals(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIKindRefusals(t *testing.T) {
	testCLIKindRefusals(t, newCLIFixture(t, "self-hosted"))
}

// Copying a session, resolving a conflict, staging a team session and
// submitting a suggestion each refuse a kind the grant leaves out.
func testCLIKindRefusals(t *testing.T, f *cliFixture) {
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, false, true)
	cli := f.signIn(access)
	device := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": "build box", "platform": "linux"}, 200)
	// A stale change from Alice's second Mac leaves her session with a conflict.
	session, _ := f.push(f.alice, f.project, "session", "session.jsonl", "{\"turn\":1}\n")
	other := newID()
	f.call(http.MethodPost, "/v2/devices", f.alice, Object{"id": other, "name": "Mac", "privateName": "Alice's other Mac"}, 200)
	stale := f.call(http.MethodPost, "/v2/sync/push", f.alice, cliChange(f.project, other, cliResource("session", session, f.upload(f.alice, f.project, "session.jsonl", "{\"turn\":2}\n", 200))), 200)
	conflicts, revision := array(field(stale["event"], "conflicts")), field(field(stale["event"], "resource"), "revision")
	if !flag(stale["conflict"]) || len(conflicts) != 1 {
		t.Fatalf("the stale change left no conflict: %v", stale)
	}
	// Raw session pushes are refused once readable team sessions are on, and
	// suggestions need resource permissions. Alice owns the project, so only
	// the grant refuses what follows.
	f.api.Settings.teamCompactSessions = true
	f.exec("update orka.projects set governed=true,policy=$2,policy_revision=policy_revision+1 where id=$1", f.project, defaultProjectRules())
	cannotRead := "This thencee sign-in can't read this kind of item."
	for name, tc := range map[string]struct {
		path    string
		body    Object
		message string
	}{
		"session copy": {"/v2/sessions/copy", Object{"version": 2, "id": newID(), "projectId": f.project, "deviceId": device,
			"resourceId": session, "expectedRevision": revision}, cannotRead},
		"conflict resolution": {"/v2/sessions/resolve", Object{"version": 2, "id": newID(), "projectId": f.project, "deviceId": device,
			"resourceId": session, "expectedRevision": revision, "conflictId": field(conflicts[0], "id"), "action": "keep", "selected": "current"}, cannotRead},
		"team session": {teamSessionBlobsPath, Object{"projectId": f.project, "resourceId": newID(), "requestId": newID(), "deviceId": device,
			"title": "CLI session", "content": Object{"format": cloudTranscriptFormat, "provider": "codex", "turns": []Object{{"role": "user", "text": "hi"}}}},
			"This thencee sign-in can't save this kind of item."},
		"suggestion": {"/v2/governance/action", Object{"action": "submit", "input": Object{"projectId": f.project,
			"change": cliChange(f.project, device, cliResource("skill", newID(), f.upload(cli, f.project, "SKILL.md", "# CLI skill\n", 200)))}},
			"This thencee sign-in can't save this kind of item."},
	} {
		if refused := f.call(http.MethodPost, tc.path, cli, tc.body, 403); refused["code"] != "not_granted" || refused["error"] != tc.message {
			t.Errorf("%s: %v", name, refused)
		}
	}
	if f.count("select count(*) from orka.review_requests where project_id=$1", f.project) != 0 {
		t.Fatal("a refused suggestion was recorded")
	}
}

func TestHostedMCPCLIShareSelectedOutsideTheGrant(t *testing.T) {
	testCLIShareSelectedOutsideTheGrant(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIShareSelectedOutsideTheGrant(t *testing.T) {
	testCLIShareSelectedOutsideTheGrant(t, newCLIFixture(t, "self-hosted"))
}

// Sharing a kind its grant leaves out gets not_granted, and nothing is filed
// as a suggestion, whether or not the project has resource permissions.
func testCLIShareSelectedOutsideTheGrant(t *testing.T, f *cliFixture) {
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project, f.otherProject}, false, true)
	cli := f.signIn(access)
	policy := defaultProjectRules()
	policy["skill"] = Object{"mode": "suggest", "create": "suggest", "canShare": false}
	f.exec("update orka.projects set governed=true,policy=$2,policy_revision=policy_revision+1 where id=$1", f.otherProject, policy)
	desktop, device := newID(), newID()
	f.call(http.MethodPost, "/v2/devices", f.alice, Object{"id": desktop, "name": "Mac", "privateName": "Alice's Mac"}, 200)
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": device, "name": "build box", "platform": "linux"}, 200)
	skill := func(token, project, device string) Object {
		return cliChange(project, device, cliResource("skill", newID(), f.upload(token, project, "SKILL.md", "# Suggested skill\n", 200)))
	}
	if own := f.call(http.MethodPost, "/v2/sharing/selected", f.alice, skill(f.alice, f.otherProject, desktop), 200); own["status"] != "approval_required" {
		t.Fatalf("the account's own share: %v", own)
	}
	for _, project := range []string{f.otherProject, f.project} {
		change := skill(cli, project, device)
		expectCLIError(t, f.call(http.MethodPost, "/v2/sharing/selected", cli, change, 403), "kindNotGranted")
		if f.count("select count(*) from orka.review_requests where project_id=$1 and id=$2", project, change["id"]) != 0 {
			t.Fatal("the sign-in's share became a suggestion")
		}
	}
}
