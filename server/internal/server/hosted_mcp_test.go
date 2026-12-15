package server

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"slices"
	"strings"
	"testing"
)

func TestHostedMCPInboxSenderUsesValidRegisteredIDs(t *testing.T) {
	for _, sample := range []struct{ name, want string }{
		{"Ship / Review Bot", "ship-review-bot"},
		{strings.Repeat("a", 47) + " / Review Bot", strings.Repeat("a", 47)},
		{hostedMCPDefaultClientName, ""},
		{"🚀", ""},
	} {
		sender := (hostedMCPGrant{clientName: sample.name}).inboxSender("")
		if sender.source != sample.want || sender.fromConnection || sender.source != "" && !validInboxSourceAgent(sender.source) {
			t.Errorf("default attribution for %q = %+v, want reported ID %q", sample.name, sender, sample.want)
		}
	}
}

func TestHostedMCPDisabledAndIsolatedRoutes(t *testing.T) {
	api := NewAPI(nil, AuthSettings{Mode: "cloud", PublicURL: "https://api.example.test"}, "")
	for _, route := range []string{"/mcp", "/mcp/hosted", "/authorize", "/register", "/token", "/revoke"} {
		response := httptest.NewRecorder()
		api.ServeHTTP(response, httptest.NewRequest(http.MethodGet, route, nil))
		if response.Code != http.StatusGone {
			t.Fatalf("%s status = %d", route, response.Code)
		}
	}
	response := httptest.NewRecorder()
	api.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/v2/instance", nil))
	metadata, err := decode(response.Body.Bytes())
	if err != nil || field(metadata, "hostedMcp") != nil || number(field(metadata, "desktopConnector")) != 1 {
		t.Fatalf("disabled capability: %s", response.Body)
	}
}

func TestHostedMCPAllowsOnlySafeConfiguredCallbacks(t *testing.T) {
	for _, uri := range []string{"https://agent.example.test/callback", "http://127.0.0.1:51300/finish", "http://[::1]:51100/callback", "http://localhost:8787/callback"} {
		if !validHostedMCPRedirect(uri) {
			t.Errorf("rejected %q", uri)
		}
	}
	for _, uri := range []string{
		"http://external.test/callback", "https://user@external.test/callback", "https://example.test/callback#fragment",
		"https://example.test/callback?state=foo", "https://example.test/callback?iss=foo", "https://example.test\u005c.evil.test/callback",
		"https://example.test/callback?other=%zz", "https://example.test/callback?other=1;code=secret",
		"https://example.test:65536/callback", "cursor://anysphere.cursor-mcp/oauth/callback",
	} {
		if validHostedMCPRedirect(uri) {
			t.Errorf("allowed %q", uri)
		}
	}
	if _, err := loadHostedMCPSettings("true", "true", "", "", AuthSettings{Mode: "self-hosted"}); err == nil {
		t.Fatal("self-hosted settings enabled managed Hosted MCP")
	}
	settings := AuthSettings{Mode: "cloud", PublicURL: "https://api.example.test", DashboardURL: "https://app.example.test", dashboardKey: strings.Repeat("f", 32)}
	if _, err := loadHostedMCPSettings("true", "", "", "", settings); err == nil {
		t.Fatal("missing callbacks should not implicitly enable open registration")
	}
	if _, err := loadHostedMCPSettings("true", "tru", "https://agent.example.test/callback", "", settings); err == nil {
		t.Fatal("malformed open registration setting should fail")
	}
	if config, err := loadHostedMCPSettings("true", "true", "", "", settings); err != nil || !config.openRegistration {
		t.Fatalf("open registration should not need a static callback: %v", err)
	}
}

func TestHostedMCPFilePagingPreservesContents(t *testing.T) {
	q := &Queries{}
	textBody := strings.Repeat("á", hostedMCPPage-1) + "😀\n"
	first := hostedMCPFilePage(q, []byte(textBody), "SKILL.md", 2, 0, true, audienceTeam)
	if first["hash"] != bytesHash([]byte(textBody)) || first["encoding"] != "utf8" || first["offsetUnit"] != "utf16" || !flag(first["executable"]) {
		t.Fatalf("wrong file metadata: %v", first)
	}
	second := hostedMCPFilePage(q, []byte(textBody), "SKILL.md", 2, number(first["nextOffset"]), true, audienceTeam)
	if number(second["offset"]) != hostedMCPPage-1 || text(first["text"])+text(second["text"]) != textBody || q.err != nil {
		t.Fatal("file paging failed")
	}
	binary := []byte{0, 0xff, 1, 0}
	b := hostedMCPFilePage(q, binary, "fixture.bin", 2, 0, false, audienceTeam)
	decoded, err := base64.StdEncoding.DecodeString(text(b["data"]))
	if err != nil || !bytes.Equal(decoded, binary) || b["encoding"] != "base64" {
		t.Fatalf("binary changed: %v, %v", b, err)
	}
}

// hostedMCPContract reads the frozen tool list generated from the protocol:
// the names Hosted MCP may advertise, and the reserved names it never does.
func hostedMCPContract(t *testing.T) (advertised, reserved []string) {
	t.Helper()
	raw, err := os.ReadFile("hosted-mcp-tools.json")
	if err != nil {
		t.Fatal(err)
	}
	var entries []struct{ Name, Status, Target string }
	if err := json.Unmarshal(raw, &entries); err != nil {
		t.Fatal(err)
	}
	canonical := []string{}
	for _, entry := range entries {
		switch entry.Status {
		case "canonical":
			canonical = append(canonical, entry.Name)
		case "alias":
		case "reserved":
			reserved = append(reserved, entry.Name)
			continue
		default:
			t.Fatalf("unknown status for %s: %s", entry.Name, entry.Status)
		}
		if includes(advertised, entry.Name) {
			t.Fatalf("%s is listed twice", entry.Name)
		}
		advertised = append(advertised, entry.Name)
	}
	for _, entry := range entries {
		if (entry.Status == "alias") != includes(canonical, entry.Target) {
			t.Fatalf("an alias must name a canonical target, and only an alias has one: %+v", entry)
		}
	}
	return advertised, reserved
}

func TestHostedMCPToolContractIsFrozen(t *testing.T) {
	advertised, reserved := hostedMCPContract(t)
	if len(advertised) != 33 || len(reserved) != 0 {
		t.Fatalf("the frozen contract changed: %v, reserved %v", advertised, reserved)
	}
	// Every tool the service defines is advertised under its contract name.
	grant := hostedMCPGrant{projects: []string{newID()}, types: hostedMCPDataTypes, personal: true, write: true, managed: true}
	tools := append(hostedMCPTools(), hostedMCPConditionalTools(grant)...)
	tools = append(append(tools, hostedMCPInboxTools...), hostedMCPInboxWriteTools...)
	tools = append(tools, hostedMCPCLILoginToolDefinition, hostedMCPSyncToolDefinition)
	names := []string{}
	for _, tool := range tools {
		names = append(names, text(tool["name"]))
	}
	slices.Sort(names)
	sorted := slices.Sorted(slices.Values(advertised))
	if !slices.Equal(names, sorted) {
		t.Fatalf("defined tools %v, contract %v", names, sorted)
	}
	for _, name := range append(slices.Clone(advertised), reserved...) {
		if name == hostedMCPReadProjectResource {
			name = "fetch_resource"
		}
		if known, _ := grant.toolAccess(name); known != !includes(reserved, name) {
			t.Fatalf("a call to %s is handled: %v", name, known)
		}
	}
}

// Hosted MCP lists only the projects a connection can read, so list_projects
// doesn't describe the desktop's list of every active project.
func TestHostedMCPListProjectsDescription(t *testing.T) {
	for _, tool := range hostedMCPTools() {
		if tool["name"] == "list_projects" && !strings.HasPrefix(text(tool["description"]), "List the team projects this connection can read,") {
			t.Fatalf("list_projects: %s", tool["description"])
		}
	}
}

func TestHostedMCPOAuthConnectionAndRevocation(t *testing.T) {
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
	alice, bob, project, otherProject := newID(), newID(), newID(), newID()
	for id, owner := range map[string]string{project: alice, otherProject: bob} {
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.projects(id,name,created_by) values($1,'Hosted MCP fixture',$2);", id, owner); err != nil {
			t.Fatal(err)
		}
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'owner')", id, owner); err != nil {
			t.Fatal(err)
		}
	}
	var client string
	t.Cleanup(func() {
		for _, query := range []string{"delete from orka.hosted_mcp_connections where user_id=$1", "delete from orka.private_cloud_items where owner_id=$1", "delete from orka.cloud_session_preferences where owner_id=$1"} {
			if _, err := store.Pool.Exec(context.Background(), query, alice); err != nil {
				t.Log(err)
			}
		}
		if client != "" {
			if _, err := store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_clients where id=$1", client); err != nil {
				t.Log(err)
			}
		}
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.private_cloud_items where owner_id=$1", bob); err != nil {
			t.Log(err)
		}
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.projects where id in ($1,$2)", project, otherProject); err != nil {
			t.Log(err)
		}
	})
	origin, dashboard := "https://api.example.test", "https://orka.example.test"
	callback := "https://agent.example.test/callback"
	settings := AuthSettings{Mode: "cloud", PublicURL: origin, DashboardURL: dashboard, dashboardKey: strings.Repeat("f", 32), teamCompactSessions: true}
	settings.hostedMCP, err = loadHostedMCPSettings("true", "", callback, otherProject, settings)
	if err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, settings, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) {
		if token == alice || token == bob {
			return token, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}
	resource := origin + hostedMCPPath
	call := func(method, path, user, contentType, payload string, status int) (*httptest.ResponseRecorder, Object) {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, origin+path, strings.NewReader(payload))
		if user != "" {
			req.Header.Set("Authorization", "Bearer "+user)
		}
		if contentType != "" {
			req.Header.Set("Content-Type", contentType)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			req.Header.Set("X-Orka-Dashboard-Key", settings.dashboardKey)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != status {
			t.Fatalf("%s %s -> %d, want %d: %s", method, path, rec.Code, status, rec.Body)
		}
		if rec.Body.Len() == 0 || status == http.StatusSeeOther {
			return rec, nil
		}
		result, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return rec, object(result)
	}
	jsonCall := func(method, path, user string, body any, status int) Object {
		t.Helper()
		_, result := call(method, path, user, "application/json", string(jsonBytes(body)), status)
		return result
	}
	_, metadata := call(http.MethodGet, hostedMCPResourceMetadata, "", "", "", 200)
	if metadata["resource"] != resource || stringsOf(metadata["authorization_servers"])[0] != origin+"/hosted-mcp" {
		t.Fatalf("invalid metadata: %v", metadata)
	}
	_, authority := call(http.MethodGet, hostedMCPAuthorityMetadata, "", "", "", 200)
	if authority["issuer"] != origin+"/hosted-mcp" || !flag(authority["authorization_response_iss_parameter_supported"]) || authority["authorization_endpoint"] != origin+hostedMCPOAuthPrefix+"authorize" {
		t.Fatalf("invalid authorization metadata: %v", authority)
	}
	_, _ = call(http.MethodGet, "/.well-known/oauth-authorization-server", "", "", "", 410)
	clientName := "Hosted test " + newID()
	client = text(jsonCall(http.MethodPost, hostedMCPOAuthPrefix+"register", "", Object{
		"client_name": clientName, "redirect_uris": []string{callback}, "token_endpoint_auth_method": "none",
	}, http.StatusCreated)["client_id"])
	verifier := strings.Repeat("a", 43)
	challenge := sha256.Sum256([]byte(verifier))
	query := url.Values{
		"client_id": {client}, "redirect_uri": {callback}, "response_type": {"code"}, "resource": {resource},
		"scope": {hostedMCPScope}, "state": {"test-state"}, "code_challenge_method": {"S256"},
		"code_challenge": {base64.RawURLEncoding.EncodeToString(challenge[:])},
	}
	rec, _ := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), "", "", "", 303)
	consentURL, _ := url.Parse(rec.Header().Get("Location"))
	tx := consentURL.Query().Get("transaction")
	if consentURL.Host != "orka.example.test" || !validDigest(tx) {
		t.Fatalf("invalid consent redirect %s", consentURL)
	}
	bridgeConsent := dashboardBridgePrefix + hostedMCPAuthorizationPath
	bridgeConnections := dashboardBridgePrefix + hostedMCPConnectionsPath
	setTeamAccess := func(user string, enabled bool, status int) {
		t.Helper()
		jsonCall(http.MethodPost, bridgeConnections, user, Object{"id": project, "action": "set_project_access", "enabled": enabled}, status)
	}
	_, before := call(http.MethodGet, bridgeConsent+"?transaction="+tx, alice, "", "", 200)
	if len(array(before["projects"])) != 0 {
		t.Fatalf("team was available without its owner's approval: %v", before)
	}
	setTeamAccess(bob, true, 403)
	setTeamAccess(alice, true, 200)
	_, preview := call(http.MethodGet, bridgeConsent+"?transaction="+tx, alice, "", "", 200)
	projects := array(preview["projects"])
	if len(projects) != 1 || field(projects[0], "id") != project || !includes(stringsOf(preview["dataTypes"]), "session_tools") {
		t.Fatalf("consent exposed another account's project: %v", preview)
	}
	jsonCall(http.MethodPost, bridgeConsent, alice, Object{"transaction": tx, "decision": "approve", "projectIds": []string{otherProject}, "dataTypes": []string{"context"}}, 403)
	jsonCall(http.MethodPost, bridgeConsent, alice, Object{"transaction": tx, "decision": "approve",
		"projectIds": []string{project}, "dataTypes": []string{"session_tools"}}, 400)
	consent := jsonCall(http.MethodPost, bridgeConsent, alice, Object{"transaction": tx, "decision": "approve",
		"projectIds": []string{project}, "dataTypes": []string{"context", "skills", "sessions"}, "personalCloud": true}, 200)
	approved, _ := url.Parse(text(consent["redirectUrl"]))
	if approved.Host != "agent.example.test" || approved.Query().Get("state") != "test-state" || approved.Query().Get("iss") != origin+"/hosted-mcp" {
		t.Fatalf("invalid client redirect: %s", approved)
	}
	code := approved.Query().Get("code")
	form := url.Values{"grant_type": {"authorization_code"}, "client_id": {client}, "resource": {resource}, "code": {code},
		"code_verifier": {strings.Repeat("b", 43)}, "redirect_uri": {callback}}
	token := func(form url.Values, status int) Object {
		t.Helper()
		_, data := call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", form.Encode(), status)
		return data
	}
	token(form, 400)
	form.Set("code_verifier", verifier)
	form.Set("resource", origin+"/mcp")
	token(form, 400)
	form.Set("resource", resource)
	tokens := token(form, 200)
	token(form, 400)
	access := text(tokens["access_token"])
	if access == "" {
		t.Fatalf("code exchange did not return access: %v", tokens)
	}
	_, _ = call(http.MethodGet, "/v2/connector/tools", access, "", "", 401)
	rec, _ = call(http.MethodPost, hostedMCPPath, alice, "application/json", `{"method":"initialize","jsonrpc":"2.0","id":1}`, 401)
	if !strings.Contains(rec.Header().Get("WWW-Authenticate"), origin+hostedMCPResourceMetadata) {
		t.Fatal("missing MCP resource metadata challenge")
	}
	rpc := func(access, method string, params Object) Object {
		t.Helper()
		return jsonCall(http.MethodPost, hostedMCPPath, access, Object{"id": 1, "jsonrpc": "2.0", "method": method, "params": params}, 200)
	}
	inventory := rpc(access, "tools/list", nil)
	expectedTools := []string{"list_projects", "search_resources", "get_project_context", "list_sessions", "list_skills",
		"read_project_resource", "fetch_resource", "get_skill_file", "list_private_items", "fetch_private_item", "get_private_skill_file", "get_session_tools",
		"get_profile", "list_team_members", "list_requests", "prepare_claude_handoff", "get_resource_history", "compare_revisions", "get_sync_status"}
	advertised, _ := hostedMCPContract(t)
	names := []string{}
	for _, tool := range array(field(inventory["result"], "tools")) {
		name := text(field(tool, "name"))
		if !includes(expectedTools, name) || !includes(advertised, name) || includes(names, name) || !flag(field(field(tool, "annotations"), "readOnlyHint")) {
			t.Fatalf("unexpected tool in the read-only catalog: %v", tool)
		}
		if required, exists := object(field(tool, "inputSchema"))["required"]; exists && array(required) == nil {
			t.Fatalf("tool %s must omit required or return an array: %v", name, required)
		}
		names = append(names, name)
	}
	if len(names) != len(expectedTools) {
		t.Fatalf("incomplete tool catalog: %v", names)
	}
	checkInventory := func() {
		t.Helper()
		current := rpc(access, "tools/list", nil)
		if !bytes.Equal(jsonBytes(current["result"]), jsonBytes(inventory["result"])) {
			t.Fatalf("tool catalog changed with connection permissions: %v", current)
		}
	}
	foreign := rpc(access, "tools/call", Object{"name": "get_project_context", "arguments": Object{"projectId": otherProject}})
	if !flag(field(foreign["result"], "isError")) {
		t.Fatalf("tool accepted foreign project: %v", foreign)
	}
	own := rpc(access, "tools/call", Object{"name": "list_projects", "arguments": Object{}})
	if items := array(field(field(own["result"], "structuredContent"), "items")); len(items) != 1 || field(items[0], "id") != project {
		t.Fatalf("grant did not expose selected project: %v", own)
	}
	// A project with Hosted MCP on that the connection wasn't granted stays out
	// of its list, as new projects start with Hosted MCP on.
	exec := func(query string, args ...any) {
		t.Helper()
		if _, err := store.Pool.Exec(t.Context(), query, args...); err != nil {
			t.Fatal(err)
		}
	}
	exec("insert into orka.members values($1,$2,'member')", otherProject, alice)
	exec("insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,now()-interval '1 minute')", otherProject)
	ungranted := rpc(access, "tools/call", Object{"name": "list_projects", "arguments": Object{}})
	if items := array(field(field(ungranted["result"], "structuredContent"), "items")); len(items) != 1 || field(items[0], "id") != project {
		t.Fatalf("list_projects showed a project the connection wasn't granted: %v", ungranted)
	}
	exec("delete from orka.hosted_mcp_project_access where project_id=$1", otherProject)
	exec("delete from orka.members where project_id=$1 and user_id=$2", otherProject, alice)
	skillID := newID()
	skillBytes := []byte("# Fixture skill\n\nUse the companion script.\n")
	skillHash, err := store.Blobs.Put(project, skillBytes)
	if err != nil {
		t.Fatal(err)
	}
	fixtureSkill := Object{"kind": "skill", "resourceId": skillID, "projectId": project, "deleted": false,
		"owner": alice, "logicalPath": "skills/fixture", "title": "Fixture skill", "revision": 1,
		"files": []Object{{"path": "SKILL.md", "hash": skillHash, "size": len(skillBytes), "executable": false}}}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.resources values($1,$2,1,$3)", project, skillID, fixtureSkill); err != nil {
		t.Fatal(err)
	}
	skillArgs := Object{"projectId": project, "resourceId": skillID, "path": "SKILL.md", "expectedRevision": 1}
	file := rpc(access, "tools/call", Object{"name": "get_skill_file", "arguments": skillArgs})
	fileContent := object(field(file["result"], "structuredContent"))
	if fileContent["text"] != string(skillBytes) || fileContent["hash"] != skillHash {
		t.Fatalf("team skill file was not read at the requested revision: %v", file)
	}
	staleArgs := merge(skillArgs, Object{"expectedRevision": 2})
	stale := rpc(access, "tools/call", Object{"name": "get_skill_file", "arguments": staleArgs})
	if !flag(field(stale["result"], "isError")) {
		t.Fatalf("team skill ignored requested revision: %v", stale)
	}
	ownItem, anotherItem := newID(), newID()
	for id, user := range map[string]string{ownItem: alice, anotherItem: bob} {
		jsonCall(http.MethodPost, privateCloudItemsPath, user, Object{"id": id, "kind": "memory", "title": "Hosted test memory",
			"content": Object{"text": "private fixture contents"}}, 200)
	}
	instructions := newID()
	jsonCall(http.MethodPost, privateCloudItemsPath, alice, Object{"id": instructions, "kind": "instructions", "title": "Private instructions",
		"content": Object{"text": "Use the private instructions"}, "projectId": project}, 200)
	items := rpc(access, "tools/call", Object{"name": "list_private_items", "arguments": Object{}})
	visible := array(field(field(items["result"], "structuredContent"), "items"))
	if len(visible) != 2 || !includes([]string{ownItem, instructions}, text(field(visible[0], "id"))) ||
		!includes([]string{ownItem, instructions}, text(field(visible[1], "id"))) {
		t.Fatalf("unfiltered private list did not return both granted kinds for the account: %v", items)
	}
	items = rpc(access, "tools/call", Object{"name": "list_private_items", "arguments": Object{"kind": "memory"}})
	visible = array(field(field(items["result"], "structuredContent"), "items"))
	if len(visible) != 1 || field(visible[0], "id") != ownItem {
		t.Fatalf("private list crossed accounts or kinds: %v", items)
	}
	for filter, want := range map[string]string{project: instructions, privateCloudNoProject: ownItem} {
		items = rpc(access, "tools/call", Object{"name": "list_private_items", "arguments": Object{"projectId": filter}})
		visible = array(field(field(items["result"], "structuredContent"), "items"))
		if len(visible) != 1 || field(visible[0], "id") != want {
			t.Fatalf("private list for project %q: %v", filter, items)
		}
		named := text(field(visible[0], "projectId"))
		if filter == project && !strings.EqualFold(named, project) || filter != project && named != "" {
			t.Fatalf("private list row names project %q under filter %q", named, filter)
		}
	}
	for _, invalid := range []any{"everything", 7} {
		refused := rpc(access, "tools/call", Object{"name": "list_private_items", "arguments": Object{"projectId": invalid}})
		if !flag(field(refused["result"], "isError")) {
			t.Fatalf("private list accepted project filter %v: %v", invalid, refused)
		}
	}
	filedItem := rpc(access, "tools/call", Object{"name": "fetch_private_item", "arguments": Object{"id": instructions}})
	if source := object(field(filedItem["result"], "structuredContent")); !strings.EqualFold(text(source["projectId"]), project) || source["audience"] != "personal" {
		t.Fatalf("a fetched private item does not name its project and audience: %v", filedItem)
	}
	if preferences := jsonCall(http.MethodGet, privateCloudSettingsPath, alice, nil, 200); preferences["allowMcpRead"] != true {
		t.Fatalf("existing private MCP grants should be enabled by default: %v", preferences)
	}
	jsonCall(http.MethodPut, privateCloudSettingsPath, alice, Object{"allowMcpRead": false}, 200)
	checkInventory()
	ownItemArgs := Object{"name": "fetch_private_item", "arguments": Object{"id": ownItem}}
	if pausedFetch := rpc(access, "tools/call", ownItemArgs); pausedFetch["error"] == nil && !flag(field(pausedFetch["result"], "isError")) {
		t.Fatalf("existing grant read while paused: %v", pausedFetch)
	}
	jsonCall(http.MethodPut, privateCloudSettingsPath, alice, Object{"allowMcpRead": true}, 200)
	if resumed := rpc(access, "tools/call", ownItemArgs); field(field(resumed["result"], "structuredContent"), "id") != ownItem {
		t.Fatalf("existing grant did not resume: %v", resumed)
	}
	forbiddenItem := rpc(access, "tools/call", Object{"name": "fetch_private_item", "arguments": Object{"id": anotherItem}})
	if !flag(field(forbiddenItem["result"], "isError")) {
		t.Fatalf("private fetch crossed accounts: %v", forbiddenItem)
	}
	privateSession, minimalSession, teamSession, legacySession, device := newID(), newID(), newID(), newID(), newID()
	transcript := Object{"format": cloudTranscriptFormat, "provider": "pi", "includeToolCalls": true, "turns": []Object{
		{"role": "user", "text": "Read local context"},
		{"role": "assistant", "text": "Finished the work", "tools": []Object{
			{"name": "read", "input": "README.md", "output": "first fixture output"},
			{"name": "inspect", "input": "draft.md", "output": "second fixture output", "isError": true},
		}},
	}}
	jsonCall(http.MethodPost, privateCloudItemsPath, alice, Object{"id": privateSession, "kind": "session",
		"title": "Private fixture session", "content": transcript, "toolDetailsConsent": "selected"}, 200)
	jsonCall(http.MethodPost, privateCloudItemsPath, alice, Object{"id": minimalSession, "kind": "session",
		"title": "Minimal fixture session", "content": Object{"format": cloudTranscriptFormat, "provider": "pi",
			"turns": []Object{{"role": "user", "text": "Read local context"}}}}, 200)
	narrow := store.Pool.QueryRow(t.Context(), "update orka.hosted_mcp_connections set data_types=array['context'] where user_id=$1 returning id", alice)
	var narrowedConnection string
	if err := narrow.Scan(&narrowedConnection); err != nil {
		t.Fatal(err)
	}
	checkInventory()
	if refused := rpc(access, "tools/call", Object{"name": "get_skill_file", "arguments": skillArgs}); refused["error"] == nil {
		t.Fatalf("discoverable skill tool accepted a connection without skill consent: %v", refused)
	}
	contextOnly := rpc(access, "tools/call", Object{"name": "list_private_items", "arguments": Object{"limit": 1}})
	first := array(field(field(contextOnly["result"], "structuredContent"), "items"))
	if len(first) != 1 || field(first[0], "kind") != "instructions" || field(field(contextOnly["result"], "structuredContent"), "nextCursor") == nil {
		t.Fatalf("private list must filter ungranted sessions before pagination: %v", contextOnly)
	}
	if _, err := store.Pool.Exec(t.Context(), "update orka.hosted_mcp_connections set data_types=array['context','skills','sessions'] where id=$1", narrowedConnection); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.devices(id,owner,name) values($1,$2,'Hosted MCP fixture Mac')", device, alice); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.devices where id=$1", device); err != nil {
			t.Log(err)
		}
	})
	teamRequest := newID()
	stage := jsonCall(http.MethodPost, teamSessionBlobsPath, alice, Object{"projectId": project, "resourceId": teamSession,
		"requestId": teamRequest, "deviceId": device, "title": "Team fixture session", "content": transcript, "toolDetailsConsent": "selected"}, 200)
	published := jsonCall(http.MethodPost, "/v2/sharing/selected", alice, Object{"version": 2, "id": teamRequest, "projectId": project,
		"deviceId": device, "baseRevision": 0, "resource": Object{"resourceId": teamSession, "kind": "session", "source": "pi", "logicalPath": "pi/" + teamSession,
			"title": "Team fixture session", "sessionFormat": cloudTranscriptFormat, "files": []any{stage["file"]}, "deleted": false}}, 200)
	teamRevision := number(field(field(field(published["receipt"], "event"), "resource"), "revision"))
	if published["status"] != "published" || teamRevision == 0 {
		t.Fatalf("could not publish team fixture: %v", published)
	}
	legacyBytes := []byte(`{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"old-tool"}]}}` + "\n")
	legacyHash, err := store.Blobs.Put(project, legacyBytes)
	if err != nil {
		t.Fatal(err)
	}
	legacy := Object{"kind": "session", "resourceId": legacySession, "projectId": project, "deleted": false, "source": "claude",
		"owner": alice, "logicalPath": "claude/" + legacySession, "title": "Historical native session", "revision": 30,
		"files": []Object{{"path": "session.jsonl", "hash": legacyHash, "size": len(legacyBytes), "executable": false}}}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.resources values($1,$2,30,$3)", project, legacySession, legacy); err != nil {
		t.Fatal(err)
	}
	privateArgs := Object{"audience": "personal", "resourceId": privateSession, "expectedRevision": 1}
	teamArgs := Object{"audience": "team", "projectId": project, "resourceId": teamSession, "expectedRevision": teamRevision}
	for _, args := range []Object{privateArgs, teamArgs} {
		if refused := rpc(access, "tools/call", Object{"name": "get_session_tools", "arguments": args}); refused["error"] == nil {
			t.Fatalf("session consent alone granted tool details: %v", refused)
		}
	}
	ordinary := rpc(access, "tools/call", Object{"name": "fetch_resource", "arguments": Object{"projectId": project, "resourceId": teamSession}})
	conversation := text(field(field(ordinary["result"], "structuredContent"), "text"))
	if !strings.Contains(conversation, "Finished the work") || strings.Contains(conversation, "fixture output") {
		t.Fatalf("ordinary hosted team read must return prose only: %v", ordinary)
	}
	memoryID := newID()
	memoryBytes := []byte("This is the published test memory.\nUse score_v2 and flag!\n")
	memoryHash, err := store.Blobs.Put(project, memoryBytes)
	if err != nil {
		t.Fatal(err)
	}
	memory := Object{"kind": "memory", "resourceId": memoryID, "projectId": project, "deleted": false,
		"owner": alice, "logicalPath": "memories/" + memoryID + ".md", "title": "Published 100% rule", "revision": 31,
		"files": []Object{{"path": "content.md", "hash": memoryHash, "size": len(memoryBytes), "executable": false}}}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.resources values($1,$2,31,$3)", project, memoryID, memory); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"search_resources", "get_project_context"} {
		for _, query := range []struct {
			text string
			want bool
		}{
			{"SCORE_V2\tRULE 100%", true},
			{"flag! score_v2", true},
			{"flag? score_v2", false},
			{"score%v2", false},
			{"10_%", false},
		} {
			response := rpc(access, "tools/call", Object{"name": name, "arguments": Object{"projectId": project, "query": query.text}})
			page := object(field(response["result"], "structuredContent"))
			if page == nil || slices.ContainsFunc(array(page["items"]), func(item any) bool { return field(item, "id") == memoryID }) != query.want {
				t.Fatalf("%s query %q: expected fixture match %t, got %v", name, query.text, query.want, response)
			}
		}
	}
	for _, query := range []string{"fixture skill", "skill fixture"} {
		response := rpc(access, "tools/call", Object{"name": "list_skills", "arguments": Object{"projectId": project, "query": query}})
		page := object(field(response["result"], "structuredContent"))
		if page == nil || slices.ContainsFunc(array(page["items"]), func(item any) bool { return field(item, "id") == skillID }) != (query == "fixture skill") {
			t.Fatalf("list_skills must still match phrases; query %q returned %v", query, response)
		}
	}
	for _, fixture := range []struct {
		id       string
		revision int64
		content  string
	}{
		{teamSession, teamRevision, "Finished the work"},
		{memoryID, 31, string(memoryBytes)},
	} {
		args := Object{"projectId": project, "resourceId": fixture.id, "expectedRevision": fixture.revision}
		current := rpc(access, "tools/call", Object{"name": "read_project_resource", "arguments": args})
		legacy := rpc(access, "tools/call", Object{"name": "fetch_resource", "arguments": args})
		page := object(field(current["result"], "structuredContent"))
		if !bytes.Equal(jsonBytes(current["result"]), jsonBytes(legacy["result"])) ||
			!strings.Contains(text(page["text"]), fixture.content) || number(page["revision"]) != fixture.revision ||
			page["url"] != origin+"/mcp/source/"+project+"/"+fixture.id {
			t.Fatalf("hosted project reader did not return the same published resource as the legacy name: %v", current)
		}
	}
	foreignRead := rpc(access, "tools/call", Object{"name": "read_project_resource", "arguments": Object{"projectId": otherProject, "resourceId": memoryID}})
	if !flag(field(foreignRead["result"], "isError")) {
		t.Fatalf("hosted project reader accepted an out-of-grant project: %v", foreignRead)
	}
	t.Run("ranked context through Hosted MCP", func(t *testing.T) {
		checkHostedContextRanking(t, store, project, alice, func(name string, args Object) Object {
			return rpc(access, "tools/call", Object{"name": name, "arguments": args})
		})
	})
	var detailAccess string
	{
		auth, _ := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), "", "", "", 303)
		detailURL, _ := url.Parse(auth.Header().Get("Location"))
		detail := jsonCall(http.MethodPost, bridgeConsent, alice, Object{"transaction": detailURL.Query().Get("transaction"), "decision": "approve",
			"projectIds": []string{project}, "dataTypes": []string{"sessions", "session_tools"}, "personalCloud": true}, 200)
		redirect, _ := url.Parse(text(detail["redirectUrl"]))
		form.Set("code", redirect.Query().Get("code"))
		detailAccess = text(token(form, 200)["access_token"])
		ungrantedMemory := rpc(detailAccess, "tools/call", Object{"name": "read_project_resource", "arguments": Object{"projectId": project, "resourceId": memoryID}})
		if !flag(field(ungrantedMemory["result"], "isError")) {
			t.Fatalf("a session-only grant could read team memory: %v", ungrantedMemory)
		}
		toolPage := func(args Object) Object {
			result := rpc(detailAccess, "tools/call", Object{"name": "get_session_tools", "arguments": args})
			data := object(field(result["result"], "structuredContent"))
			if data == nil {
				t.Fatalf("session tools unavailable: %v", result)
			}
			return data
		}
		for _, args := range []Object{privateArgs, teamArgs} {
			page := toolPage(args)
			records := array(page["tools"])
			if len(records) != 1 || field(records[0], "output") != "first fixture output" || number(page["nextOffset"]) != 1 {
				t.Fatalf("first tool page: %v", page)
			}
			page = toolPage(merge(args, Object{"offset": page["nextOffset"]}))
			records = array(page["tools"])
			if len(records) != 1 || field(records[0], "output") != "second fixture output" || page["nextOffset"] != nil {
				t.Fatalf("final tool page: %v", page)
			}
			if result := rpc(detailAccess, "tools/call", Object{"name": "get_session_tools", "arguments": merge(args, Object{"expectedRevision": number(args["expectedRevision"]) + 1})}); !flag(field(result["result"], "isError")) {
				t.Fatalf("tool detail read ignored exact revision: %v", result)
			}
		}
		for _, args := range []Object{
			merge(privateArgs, Object{"resourceId": minimalSession}),
			merge(teamArgs, Object{"resourceId": legacySession, "expectedRevision": 30}),
		} {
			page := toolPage(args)
			if len(array(page["tools"])) != 0 || page["nextOffset"] != nil {
				t.Fatalf("session without opted-in compact records returned tool details: %v", page)
			}
		}
	}
	if _, err := store.Pool.Exec(t.Context(), "delete from orka.members where project_id=$1 and user_id=$2", project, alice); err != nil {
		t.Fatal(err)
	}
	removed := rpc(access, "tools/call", Object{"name": "list_projects", "arguments": Object{}})
	if len(array(field(field(removed["result"], "structuredContent"), "items"))) != 0 {
		t.Fatalf("approved connections bypass membership revocation: %v", removed)
	}
	// The connection still reads Only me skills, so the tool stays available.
	removedFile := rpc(access, "tools/call", Object{"name": "get_skill_file", "arguments": skillArgs})
	if !flag(field(removedFile["result"], "isError")) {
		t.Fatalf("hosted skill remained after membership loss: %v", removedFile)
	}
	jsonCall(http.MethodPut, privateCloudSettingsPath, alice, Object{"allowMcpRead": false}, 200)
	checkInventory()
	jsonCall(http.MethodPut, privateCloudSettingsPath, alice, Object{"allowMcpRead": true}, 200)
	if result := rpc(detailAccess, "tools/call", Object{"name": "get_session_tools", "arguments": teamArgs}); !flag(field(result["result"], "isError")) {
		t.Fatalf("tool-detail grant bypassed live team membership: %v", result)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'owner')", project, alice); err != nil {
		t.Fatal(err)
	}
	for _, enabled := range []bool{false, true} {
		setTeamAccess(alice, enabled, 200)
		previous := rpc(access, "tools/call", Object{"name": "list_projects", "arguments": Object{}})
		if len(array(field(field(previous["result"], "structuredContent"), "items"))) != 0 {
			t.Fatalf("older consent granted access after team was switched to %t: %v", enabled, previous)
		}
	}
	reauthorize, _ := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), "", "", "", 303)
	reauthorizeURL, _ := url.Parse(reauthorize.Header().Get("Location"))
	accepted := jsonCall(http.MethodPost, bridgeConsent, alice, Object{"transaction": reauthorizeURL.Query().Get("transaction"), "decision": "approve",
		"projectIds": []string{project}, "dataTypes": []string{"sessions", "session_tools"}, "personalCloud": true}, 200)
	acceptedCallback, _ := url.Parse(text(accepted["redirectUrl"]))
	form.Set("code", acceptedCallback.Query().Get("code"))
	fresh := rpc(text(token(form, 200)["access_token"]), "tools/call", Object{"name": "list_projects", "arguments": Object{}})
	if items := array(field(field(fresh["result"], "structuredContent"), "items")); len(items) != 1 || field(items[0], "id") != project {
		t.Fatalf("fresh consent should restore project access: %v", fresh)
	}
	listed := jsonCall(http.MethodGet, bridgeConnections, alice, nil, 200)
	var id string
	for _, connection := range array(listed["items"]) {
		if !includes(stringsOf(field(connection, "dataTypes")), "session_tools") {
			id = text(field(connection, "id"))
		}
	}
	if id == "" {
		t.Fatal("missing original hosted connection")
	}
	jsonCall(http.MethodPost, bridgeConnections, bob, Object{"id": id, "action": "revoke"}, 404)
	refresh := url.Values{"grant_type": {"refresh_token"}, "client_id": {client}, "resource": {resource}, "refresh_token": {text(tokens["refresh_token"])}}
	rotated := token(refresh, 200)
	_, _ = call(http.MethodPost, hostedMCPPath, access, "application/json", `{"method":"ping","jsonrpc":"2.0","id":1}`, 401)
	newAccess := text(rotated["access_token"])
	rpc(newAccess, "ping", nil)
	jsonCall(http.MethodPost, bridgeConnections, alice, Object{"id": id, "action": "revoke"}, 200)
	_, _ = call(http.MethodPost, hostedMCPPath, newAccess, "application/json", `{"method":"ping","jsonrpc":"2.0","id":1}`, 401)
}

func TestHostedMCPExtendedReadToolsAndConsentBoundaries(t *testing.T) {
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

	alice, project := newID(), newID()
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.projects(id,name,created_by,governed) values($1,'Extended Tools Fixture',$2,true)", project, alice); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'owner')", project, alice); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,now()-interval '1 minute')", project); err != nil {
		t.Fatal(err)
	}

	origin, dashboard, callback := "https://api.example.test", "https://orka.example.test", "https://agent.example.test/callback"
	settings := AuthSettings{Mode: "cloud", PublicURL: origin, DashboardURL: dashboard, dashboardKey: strings.Repeat("f", 32)}
	settings.hostedMCP, err = loadHostedMCPSettings("true", "", callback, project, settings)
	if err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, settings, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) {
		if token == alice {
			return token, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}

	// Seed a 2-revision memory via create_memory + direct revision 2 snapshot so history/compare/handoff all have real content.
	memID := newID()
	rev1Text := []byte("Initial architecture decision.")
	rev2Text := []byte("Initial architecture decision.\nUpdated with hosted MCP notes.")
	h1, err := store.Blobs.Put(project, rev1Text)
	if err != nil {
		t.Fatal(err)
	}
	h2, err := store.Blobs.Put(project, rev2Text)
	if err != nil {
		t.Fatal(err)
	}
	snap1 := Object{"kind": "memory", "resourceId": memID, "projectId": project, "deleted": false, "owner": alice, "updatedBy": alice,
		"updatedAt": "2026-12-01T10:00:00Z", "source": "shared", "logicalPath": "knowledge/arch.md", "title": "Architecture", "revision": 1,
		"files": []Object{{"path": "content.md", "hash": h1, "size": len(rev1Text), "executable": false}}}
	snap2 := Object{"kind": "memory", "resourceId": memID, "projectId": project, "deleted": false, "owner": alice, "updatedBy": alice,
		"updatedAt": "2026-12-02T10:00:00Z", "source": "shared", "logicalPath": "knowledge/arch.md", "title": "Architecture", "revision": 2,
		"files": []Object{{"path": "content.md", "hash": h2, "size": len(rev2Text), "executable": false}}}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.resources values($1,$2,2,$3)", project, memID, snap2); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.snapshots values($1,$2,1,$3),($1,$2,2,$4)", project, memID, snap1, snap2); err != nil {
		t.Fatal(err)
	}
	requestIDs := map[string]string{}
	for _, class := range []string{"memory", "skill"} {
		id := newID()
		requestIDs[class] = id
		request := Object{"id": id, "projectId": project, "author": alice, "type": "access",
			"title": class + " access", "requestedClass": class, "status": "pending", "policyRevision": 1, "createdAt": stamp()}
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.review_requests values($1,$2,$3,$2::uuid::text,$4,'{}')", project, id, alice, request); err != nil {
			t.Fatal(err)
		}
	}

	var clientID string
	t.Cleanup(func() {
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_connections where user_id=$1", alice)
		if clientID != "" {
			_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_clients where id=$1", clientID)
		}
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", project)
	})

	call := func(method, path, user, contentType, payload string, status int) (*httptest.ResponseRecorder, Object) {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, origin+path, strings.NewReader(payload))
		if user != "" {
			req.Header.Set("Authorization", "Bearer "+user)
		}
		if contentType != "" {
			req.Header.Set("Content-Type", contentType)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			req.Header.Set("X-Orka-Dashboard-Key", settings.dashboardKey)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != status {
			t.Fatalf("%s %s -> %d, want %d: %s", method, path, rec.Code, status, rec.Body)
		}
		if rec.Body.Len() == 0 || status == http.StatusSeeOther {
			return rec, nil
		}
		result, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return rec, object(result)
	}

	_, reg := call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", "application/json", string(jsonBytes(Object{
		"client_name": "Routine Bot " + newID(), "redirect_uris": []string{callback}, "token_endpoint_auth_method": "none",
	})), 201)
	clientID = text(reg["client_id"])

	connect := func(dataTypes []string) string {
		t.Helper()
		verifier := strings.Repeat("d", 43)
		sum := sha256.Sum256([]byte(verifier))
		q := url.Values{
			"client_id": {clientID}, "redirect_uri": {callback}, "response_type": {"code"}, "resource": {origin + hostedMCPPath},
			"scope": {hostedMCPScope}, "state": {"st"}, "code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])},
		}
		rec, _ := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+q.Encode(), "", "", "", 303)
		u, _ := url.Parse(rec.Header().Get("Location"))
		_, approved := call(http.MethodPost, dashboardBridgePrefix+hostedMCPAuthorizationPath, alice, "application/json", string(jsonBytes(Object{
			"transaction": u.Query().Get("transaction"), "decision": "approve", "projectIds": []string{project}, "dataTypes": dataTypes, "personalCloud": false,
		})), 200)
		cb, _ := url.Parse(text(approved["redirectUrl"]))
		form := url.Values{"grant_type": {"authorization_code"}, "client_id": {clientID}, "resource": {origin + hostedMCPPath}, "code": {cb.Query().Get("code")}, "code_verifier": {verifier}, "redirect_uri": {callback}}
		_, tok := call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", form.Encode(), 200)
		return text(tok["access_token"])
	}

	rpc := func(access, method string, params Object) Object {
		t.Helper()
		_, res := call(http.MethodPost, hostedMCPPath, access, "application/json", string(jsonBytes(Object{"id": 1, "jsonrpc": "2.0", "method": method, "params": params})), 200)
		return res
	}

	// Grant with context only: profile, team members, history, compare, handoff, and requests all succeed.
	ctxAccess := connect([]string{"context"})
	inventory := rpc(ctxAccess, "tools/list", nil)
	var handoffSchema Object
	for _, tool := range array(field(inventory["result"], "tools")) {
		if field(tool, "name") == "prepare_claude_handoff" {
			handoffSchema = object(field(tool, "inputSchema"))
		}
	}
	if required := stringsOf(handoffSchema["required"]); len(required) != 2 || !includes(required, "projectId") || !includes(required, "goal") {
		t.Fatalf("handoff schema must require only projectId and goal: %v", handoffSchema)
	}
	profile := rpc(ctxAccess, "tools/call", Object{"name": "get_profile", "arguments": Object{}})
	if text(field(field(profile["result"], "structuredContent"), "id")) != alice {
		t.Fatalf("get_profile failed: %v", profile)
	}
	members := rpc(ctxAccess, "tools/call", Object{"name": "list_team_members", "arguments": Object{"projectId": project}})
	if len(array(field(field(members["result"], "structuredContent"), "members"))) != 1 {
		t.Fatalf("list_team_members failed: %v", members)
	}
	history := rpc(ctxAccess, "tools/call", Object{"name": "get_resource_history", "arguments": Object{"projectId": project, "resourceId": memID}})
	if len(array(field(field(history["result"], "structuredContent"), "items"))) != 2 {
		t.Fatalf("get_resource_history failed: %v", history)
	}
	compared := rpc(ctxAccess, "tools/call", Object{"name": "compare_revisions", "arguments": Object{"projectId": project, "resourceId": memID, "fromRevision": 1, "toRevision": 2}})
	if flag(field(compared["result"], "isError")) {
		t.Fatalf("compare_revisions failed: %v", compared)
	}
	handoff := rpc(ctxAccess, "tools/call", Object{"name": "prepare_claude_handoff", "arguments": Object{"projectId": project, "goal": "Continue hosted MCP architecture work", "resourceIds": []string{memID}}})
	if flag(field(handoff["result"], "isError")) || !strings.Contains(text(field(field(handoff["result"], "structuredContent"), "markdown")), "Updated with hosted MCP notes.") {
		t.Fatalf("prepare_claude_handoff failed: %v", handoff)
	}
	assertRequests := func(access, onlyClass string) {
		t.Helper()
		requests := rpc(access, "tools/call", Object{"name": "list_requests", "arguments": Object{"projectId": project}})
		items := array(field(field(requests["result"], "structuredContent"), "items"))
		if len(items) != 1 || field(items[0], "id") != requestIDs[onlyClass] {
			t.Fatalf("expected only %s requests: %v", onlyClass, requests)
		}
	}
	assertRequests(ctxAccess, "memory")

	// Grant with skills only: must NOT read memory history or diffs even though get_resource_history is listed for skills.
	skillsAccess := connect([]string{"skills"})
	assertRequests(skillsAccess, "skill")
	blockedHistory := rpc(skillsAccess, "tools/call", Object{"name": "get_resource_history", "arguments": Object{"projectId": project, "resourceId": memID}})
	if !flag(field(blockedHistory["result"], "isError")) {
		t.Fatalf("skills-only grant leaked memory history: %v", blockedHistory)
	}
	blockedCompare := rpc(skillsAccess, "tools/call", Object{"name": "compare_revisions", "arguments": Object{"projectId": project, "resourceId": memID, "fromRevision": 1, "toRevision": 2}})
	if !flag(field(blockedCompare["result"], "isError")) {
		t.Fatalf("skills-only grant leaked memory diff: %v", blockedCompare)
	}
	// Read descriptors stay stable, while calls still require the selected data types.
	skillsInventory := rpc(skillsAccess, "tools/list", nil)
	if !bytes.Equal(jsonBytes(inventory["result"]), jsonBytes(skillsInventory["result"])) {
		t.Fatalf("the read catalog changed between context and skills grants: %v", skillsInventory)
	}
	blockedHandoff := rpc(skillsAccess, "tools/call", Object{"name": "prepare_claude_handoff", "arguments": Object{"projectId": project, "goal": "Prepare a handoff", "resourceIds": []string{memID}}})
	if blockedHandoff["error"] == nil {
		t.Fatalf("skills-only grant could call prepare_claude_handoff: %v", blockedHandoff)
	}
}

func TestHostedMCPRedirectIntersectionAndCIMD(t *testing.T) {
	for _, valid := range []string{"https://grok.com/oauth/mcp-client.json", "https://clients.example.test/v1/mcp.json"} {
		if !validHostedMCPCIMDURL(valid) {
			t.Errorf("rejected valid CIMD URL %q", valid)
		}
	}
	for _, invalid := range []string{"http://grok.com/oauth/mcp-client.json", "https://grok.com/", "https://grok.com", "https://grok.com/a?x=1", "https://grok.com/a#frag", "https://u@grok.com/a"} {
		if validHostedMCPCIMDURL(invalid) {
			t.Errorf("allowed invalid CIMD URL %q", invalid)
		}
	}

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

	alice := newID()
	origin, dashboard := "https://api.example.test", "https://orka.example.test"
	allowedCallback := "https://www.cursor.com/agents/mcp/oauth/callback"
	grokCallback := "https://grok.com/connectors-oauth-exchange-code/"
	cimdURL := "https://grok.com/oauth/mcp-client.json"

	settings := AuthSettings{Mode: "cloud", PublicURL: origin, DashboardURL: dashboard, dashboardKey: strings.Repeat("f", 32)}
	settings.hostedMCP, err = loadHostedMCPSettings("true", "", allowedCallback+","+grokCallback, "", settings)
	if err != nil {
		t.Fatal(err)
	}
	if err := configureHostedMCPCIMD(&settings, map[string]string{"ORKA_HOSTED_MCP_CIMD_URLS": cimdURL}); err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, settings, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) {
		if token == alice {
			return token, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}
	cimdBody := string(jsonBytes(Object{
		"client_id":                  cimdURL,
		"client_name":                "Grok",
		"redirect_uris":              []string{grokCallback, "http://localhost:8787/callback"},
		"token_endpoint_auth_method": "none",
	}))
	api.cimdFetch = func(_ context.Context, rawURL string) ([]byte, error) {
		if rawURL != cimdURL {
			t.Fatalf("unexpected CIMD fetch for %s", rawURL)
		}
		return []byte(cimdBody), nil
	}
	var dcrClientID string
	t.Cleanup(func() {
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_connections where user_id=$1", alice)
		if dcrClientID != "" {
			_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_clients where id=$1", dcrClientID)
		}
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_clients where registration_hash=$1", hostedMCPCIMDHash(cimdURL))
	})

	call := func(method, path, user, contentType, payload string, status int) (*httptest.ResponseRecorder, Object) {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, origin+path, strings.NewReader(payload))
		if user != "" {
			req.Header.Set("Authorization", "Bearer "+user)
		}
		if contentType != "" {
			req.Header.Set("Content-Type", contentType)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			req.Header.Set("X-Orka-Dashboard-Key", settings.dashboardKey)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != status {
			t.Fatalf("%s %s -> %d, want %d: %s", method, path, rec.Code, status, rec.Body)
		}
		if rec.Body.Len() == 0 || status == http.StatusSeeOther {
			return rec, nil
		}
		result, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return rec, object(result)
	}

	// 1. Metadata advertises CIMD when configured.
	_, authority := call(http.MethodGet, hostedMCPAuthorityMetadata, "", "", "", 200)
	if !flag(authority["client_id_metadata_document_supported"]) {
		t.Fatalf("expected client_id_metadata_document_supported=true: %v", authority)
	}

	// 2. DCR intersects redirect_uris and keeps only allowlisted HTTPS callbacks.
	_, malformed := call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", "application/json", string(jsonBytes(Object{
		"client_name": "Malformed fixture", "redirect_uris": []any{allowedCallback, 123}, "token_endpoint_auth_method": "none",
	})), 400)
	if text(malformed["error"]) != "invalid_client_metadata" {
		t.Fatalf("expected invalid_client_metadata, got %v", malformed)
	}
	_, rejected := call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", "application/json", string(jsonBytes(Object{
		"client_name": "Unknown", "redirect_uris": []string{"https://evil.example.test/callback", "http://localhost:8787/callback"}, "token_endpoint_auth_method": "none",
	})), 400)
	if text(rejected["error"]) != "invalid_redirect_uri" {
		t.Fatalf("expected invalid_redirect_uri, got %v", rejected)
	}
	_, registered := call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", "application/json", string(jsonBytes(Object{
		"client_name": "Cursor " + newID(), "redirect_uris": []string{allowedCallback, "http://localhost:8787/callback"}, "token_endpoint_auth_method": "none",
	})), 201)
	dcrClientID = text(registered["client_id"])
	returnedURIs := stringsOf(registered["redirect_uris"])
	if len(returnedURIs) != 1 || returnedURIs[0] != allowedCallback {
		t.Fatalf("expected only allowlisted callback, got %v", returnedURIs)
	}

	// Dropped loopback callback is still rejected at /authorize.
	verifier := strings.Repeat("c", 43)
	challengeSum := sha256.Sum256([]byte(verifier))
	challenge := base64.RawURLEncoding.EncodeToString(challengeSum[:])
	resource := origin + hostedMCPPath
	droppedQuery := url.Values{
		"client_id": {dcrClientID}, "redirect_uri": {"http://localhost:8787/callback"}, "response_type": {"code"},
		"resource": {resource}, "scope": {hostedMCPScope}, "state": {"s1"}, "code_challenge_method": {"S256"}, "code_challenge": {challenge},
	}
	call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+droppedQuery.Encode(), "", "", "", 400)

	// 3. Configure open DCR alongside the exact CIMD allowlists.
	settings.hostedMCP.openRegistration = true
	unlistedCIMD := url.Values{
		"client_id": {"https://unlisted.example.test/client.json"}, "redirect_uri": {grokCallback}, "response_type": {"code"},
		"resource": {resource}, "scope": {hostedMCPScope}, "state": {"s2"}, "code_challenge_method": {"S256"}, "code_challenge": {challenge},
	}
	call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+unlistedCIMD.Encode(), "", "", "", 400)

	cimdQuery := url.Values{
		"client_id": {cimdURL}, "redirect_uri": {grokCallback}, "response_type": {"code"},
		"resource": {resource}, "scope": {hostedMCPScope}, "state": {"cimd-state"}, "code_challenge_method": {"S256"}, "code_challenge": {challenge},
	}
	validCIMDBody := cimdBody
	cimdBody = string(jsonBytes(Object{
		"client_id": cimdURL, "redirect_uris": []string{grokCallback},
	}))
	_, unnamed := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+cimdQuery.Encode(), "", "", "", 400)
	if text(unnamed["error"]) != "invalid_client" {
		t.Fatalf("expected invalid_client for a document without a name, got %v", unnamed)
	}
	cimdBody = string(jsonBytes(Object{
		"client_id": cimdURL, "client_name": "Grok", "redirect_uris": []string{grokCallback, "not a callback URL"}, "token_endpoint_auth_method": "none",
	}))
	_, invalidCIMD := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+cimdQuery.Encode(), "", "", "", 400)
	if text(invalidCIMD["error"]) != "invalid_client" {
		t.Fatalf("expected invalid_client, got %v", invalidCIMD)
	}
	cimdBody = validCIMDBody
	rec, _ := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+cimdQuery.Encode(), "", "", "", 303)
	consentURL, _ := url.Parse(rec.Header().Get("Location"))
	tx := consentURL.Query().Get("transaction")
	bridgeConsent := dashboardBridgePrefix + hostedMCPAuthorizationPath
	_, preview := call(http.MethodGet, bridgeConsent+"?transaction="+tx, alice, "", "", 200)
	if text(preview["clientName"]) != "Grok" {
		t.Fatalf("expected CIMD clientName Grok, got %v", preview)
	}
	_, approved := call(http.MethodPost, bridgeConsent, alice, "application/json", string(jsonBytes(Object{
		"transaction": tx, "decision": "approve", "projectIds": []string{}, "dataTypes": []string{"context"}, "personalCloud": true,
	})), 200)
	approvedURL, _ := url.Parse(text(approved["redirectUrl"]))
	code := approvedURL.Query().Get("code")

	tokenForm := url.Values{"grant_type": {"authorization_code"}, "client_id": {cimdURL}, "resource": {resource}, "code": {code}, "code_verifier": {verifier}, "redirect_uri": {grokCallback}}
	_, tokens := call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", tokenForm.Encode(), 200)
	access := text(tokens["access_token"])
	_, read := call(http.MethodPost, hostedMCPPath, access, "application/json", `{"id":1,"jsonrpc":"2.0","method":"tools/call","params":{"name":"list_private_items","arguments":{}}}`, 200)
	if _, ok := object(field(read["result"], "structuredContent"))["items"]; !ok {
		t.Fatalf("expected private item listing, got %v", read)
	}

	refreshForm := url.Values{"grant_type": {"refresh_token"}, "client_id": {cimdURL}, "resource": {resource}, "refresh_token": {text(tokens["refresh_token"])}}
	_, rotated := call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", refreshForm.Encode(), 200)
	newAccess := text(rotated["access_token"])
	call(http.MethodPost, hostedMCPPath, newAccess, "application/json", `{"id":2,"jsonrpc":"2.0","method":"ping"}`, 200)
	trustedCallbacks := settings.hostedMCP.redirectURIs
	settings.hostedMCP.redirectURIs = []string{allowedCallback}
	call(http.MethodPost, hostedMCPPath, newAccess, "application/json", `{"id":3,"jsonrpc":"2.0","method":"ping"}`, 401)
	refreshForm.Set("refresh_token", text(rotated["refresh_token"]))
	call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", refreshForm.Encode(), 400)
	settings.hostedMCP.redirectURIs = trustedCallbacks

	revokeForm := url.Values{"client_id": {cimdURL}, "token": {newAccess}}
	call(http.MethodPost, hostedMCPOAuthPrefix+"revoke", "", "application/x-www-form-urlencoded", revokeForm.Encode(), 200)
	call(http.MethodPost, hostedMCPPath, newAccess, "application/json", `{"id":3,"jsonrpc":"2.0","method":"ping"}`, 401)
}

func TestHostedMCPOptInWriteConsentGovernanceAndInbox(t *testing.T) {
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

	alice, bob, project, otherProject := newID(), newID(), newID(), newID()
	for id, owner := range map[string]string{project: alice, otherProject: bob} {
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.projects(id,name,created_by) values($1,'Write Consent Fixture',$2)", id, owner); err != nil {
			t.Fatal(err)
		}
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'owner')", id, owner); err != nil {
			t.Fatal(err)
		}
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,now()-interval '1 minute')", id); err != nil {
			t.Fatal(err)
		}
	}

	planID := newID()
	policy := defaultProjectRules()
	policy["plan"] = Object{"mode": "suggest", "create": "suggest", "canShare": false}
	if _, err := store.Pool.Exec(t.Context(), "update orka.projects set governed=true,policy=$2 where id=$1", project, policy); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'member')", project, bob); err != nil {
		t.Fatal(err)
	}
	initialPlan := []byte("Plan before review.")
	planHash, err := store.Blobs.Put(project, initialPlan)
	if err != nil {
		t.Fatal(err)
	}
	plan := Object{"kind": "plan", "resourceId": planID, "projectId": project, "deleted": false, "owner": alice, "updatedBy": alice,
		"updatedAt": stamp(), "source": "codex", "logicalPath": "codex/fixture.md", "title": "Fixture plan", "revision": 1,
		"files": []Object{{"path": "content.md", "hash": planHash, "size": len(initialPlan), "executable": false}}}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.resources values($1,$2,1,$3)", project, planID, plan); err != nil {
		t.Fatal(err)
	}
	origin, dashboard, callback := "https://api.example.test", "https://orka.example.test", "https://agent.example.test/callback"
	approvedInboxCallback := "https://claude.ai/api/mcp/auth_callback"
	grokInboxCallback := "https://grok.com/connectors-oauth-exchange-code/"
	settings := AuthSettings{Mode: "cloud", PublicURL: origin, DashboardURL: dashboard, dashboardKey: strings.Repeat("f", 32)}
	settings.hostedMCP, err = loadHostedMCPSettings("true", "", strings.Join([]string{callback, approvedInboxCallback, grokInboxCallback}, ","), project+","+otherProject, settings)
	if err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, settings, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) {
		if token == alice || token == bob {
			return token, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}

	var clientIDs []string
	t.Cleanup(func() {
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.inbox_messages where author_id in ($1,$2)", alice, bob)
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.cloud_session_preferences where owner_id in ($1,$2)", alice, bob)
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_connections where user_id in ($1,$2)", alice, bob)
		for _, clientID := range clientIDs {
			_, _ = store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_clients where id=$1", clientID)
		}
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.projects where id in ($1,$2)", project, otherProject)
	})

	call := func(method, path, user, contentType, payload string, status int) (*httptest.ResponseRecorder, Object) {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, origin+path, strings.NewReader(payload))
		if user != "" {
			req.Header.Set("Authorization", "Bearer "+user)
		}
		if contentType != "" {
			req.Header.Set("Content-Type", contentType)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			req.Header.Set("X-Orka-Dashboard-Key", settings.dashboardKey)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != status {
			t.Fatalf("%s %s -> %d, want %d: %s", method, path, rec.Code, status, rec.Body)
		}
		if rec.Body.Len() == 0 || status == http.StatusSeeOther {
			return rec, nil
		}
		result, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return rec, object(result)
	}

	readScope, writeScope := hostedMCPScope, hostedMCPScopeFor(true)
	_, issuer := call(http.MethodGet, hostedMCPAuthorityMetadata, "", "", "", 200)
	if got := stringsOf(issuer["scopes_supported"]); !slices.Equal(got, []string{readScope, hostedMCPWriteScope}) {
		t.Fatalf("expected issuer to offer both scopes: %v", issuer)
	}
	_, resource := call(http.MethodGet, hostedMCPResourceMetadata, "", "", "", 200)
	if got := stringsOf(resource["scopes_supported"]); !slices.Equal(got, []string{readScope, hostedMCPWriteScope}) {
		t.Fatalf("expected resource to advertise both scopes: %v", resource)
	}
	resourceChallenge := `Bearer resource_metadata="` + origin + hostedMCPResourceMetadata + `"`
	for token, want := range map[string]string{
		"":              resourceChallenge,
		"invalid-token": resourceChallenge + `, error="invalid_token"`,
	} {
		challenge, _ := call(http.MethodPost, hostedMCPPath, token, "application/json", `{"jsonrpc":"2.0","id":1,"method":"ping"}`, 401)
		if got := challenge.Header().Get("WWW-Authenticate"); got != want {
			t.Fatalf("expected unscoped bearer challenge %q, got %q", want, got)
		}
	}
	for _, query := range []string{"scope=profile", "scope=+", "scope=orka.read&scope=orka.write"} {
		_, failure := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query, "", "", "", 400)
		if failure["error"] != "invalid_scope" {
			t.Fatalf("authorization allowed an unsupported or repeated scope parameter: %v", failure)
		}
	}

	clientCallbacks := map[string]string{}
	registerAt := func(scope any, want, redirect, name string) string {
		t.Helper()
		request := Object{"client_name": name, "redirect_uris": []string{redirect}, "token_endpoint_auth_method": "none"}
		if scope != nil {
			request["scope"] = scope
		}
		_, result := call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", "application/json", string(jsonBytes(request)), 201)
		id := text(result["client_id"])
		clientIDs = append(clientIDs, id)
		if id == "" || result["scope"] != want {
			t.Fatalf("registration scope=%v, want %q", result["scope"], want)
		}
		clientCallbacks[id] = redirect
		return id
	}
	register := func(scope any, want string) string {
		t.Helper()
		return registerAt(scope, want, callback, "Fixture agent "+newID())
	}
	defaultClient := register(nil, writeScope)
	readClient := register(readScope, readScope)
	writeClient := registerAt(writeScope, writeScope, callback, "Codex")
	emptyScopeClient := register("", writeScope)
	register(false, readScope)
	register("profile", readScope)
	bridgeConsent := dashboardBridgePrefix + hostedMCPAuthorizationPath
	tokenRequest := func(form url.Values, scope string) Object {
		t.Helper()
		if scope != "" {
			form.Set("scope", scope)
		}
		_, token := call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", form.Encode(), 200)
		return token
	}
	authorizeSelection := func(user, clientID string, requested []string, exchangeScope string, types, destinations []string, personal bool, approveStatus int) Object {
		t.Helper()
		callback := clientCallbacks[clientID]
		verifier := strings.Repeat("w", 43)
		sum := sha256.Sum256([]byte(verifier))
		q := url.Values{
			"client_id": {clientID}, "redirect_uri": {callback}, "response_type": {"code"}, "resource": {origin + hostedMCPPath},
			"state": {"ws"}, "code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])},
		}
		if requested != nil {
			q["scope"] = requested
		}
		rec, _ := call(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+q.Encode(), "", "", "", 303)
		u, _ := url.Parse(rec.Header().Get("Location"))
		tx := u.Query().Get("transaction")
		_, preview := call(http.MethodGet, bridgeConsent+"?transaction="+tx, user, "", "", 200)
		scope := q.Get("scope")
		wantWrite := scope == "" || scope == writeScope || scope == hostedMCPWriteScope
		offered := stringsOf(preview["dataTypes"])
		if preview["writeRequested"] != wantWrite || includes(offered, hostedMCPWriteType) != wantWrite ||
			!includes(offered, hostedMCPInboxType) || includes(offered, hostedMCPInboxManage) != wantWrite || includes(offered, hostedMCPFeedbackType) != wantWrite ||
			!includes(offered, handoffMCPRead) || includes(offered, handoffMCPWrite) != wantWrite {
			t.Fatalf("consent preview for %q: %v", requested, preview)
		}
		_, approved := call(http.MethodPost, bridgeConsent, user, "application/json", string(jsonBytes(Object{
			"transaction": tx, "decision": "approve", "projectIds": destinations, "dataTypes": types, "personalCloud": personal,
		})), approveStatus)
		if approveStatus != 200 {
			return nil
		}
		cb, _ := url.Parse(text(approved["redirectUrl"]))
		return tokenRequest(url.Values{
			"grant_type": {"authorization_code"}, "client_id": {clientID}, "resource": {origin + hostedMCPPath},
			"code": {cb.Query().Get("code")}, "code_verifier": {verifier}, "redirect_uri": {callback},
		}, exchangeScope)
	}
	authorize := func(user, clientID string, requested []string, exchangeScope string, selectWrite bool) Object {
		t.Helper()
		types := []string{"context"}
		if selectWrite {
			types = append(types, hostedMCPWriteType)
		}
		return authorizeSelection(user, clientID, requested, exchangeScope, types, []string{project}, false, 200)
	}
	refresh := func(clientID string, previous Object, scope string) Object {
		t.Helper()
		return tokenRequest(url.Values{
			"grant_type": {"refresh_token"}, "client_id": {clientID}, "resource": {origin + hostedMCPPath},
			"refresh_token": {text(previous["refresh_token"])},
		}, scope)
	}
	rpc := func(access, method string, params Object) Object {
		t.Helper()
		_, res := call(http.MethodPost, hostedMCPPath, access, "application/json", string(jsonBytes(Object{"id": 1, "jsonrpc": "2.0", "method": method, "params": params})), 200)
		return res
	}
	assertRead := func(token Object) {
		t.Helper()
		if token["scope"] != readScope {
			t.Fatalf("token scope=%v, want %q", token["scope"], readScope)
		}
		inventory := rpc(text(token["access_token"]), "tools/list", nil)
		tools := array(field(inventory["result"], "tools"))
		if len(tools) == 0 {
			t.Fatal("expected the read catalog")
		}
		for _, tool := range tools {
			if field(field(tool, "annotations"), "readOnlyHint") != true {
				t.Fatalf("read catalog includes a write tool: %v", tool)
			}
		}
	}
	defaultReadConsent := authorize(alice, defaultClient, nil, "", false)
	assertRead(defaultReadConsent)
	assertRead(refresh(defaultClient, defaultReadConsent, ""))
	assertRead(authorize(alice, writeClient, []string{readScope}, readScope, false))
	unchecked := authorize(alice, writeClient, []string{writeScope}, writeScope, false)
	assertRead(unchecked)
	assertRead(refresh(writeClient, unchecked, ""))
	tok := authorize(alice, writeClient, []string{hostedMCPWriteScope}, "", true)
	if tok["scope"] != writeScope {
		t.Fatalf("token scope=%v, want %q", tok["scope"], writeScope)
	}
	writeAccess := text(tok["access_token"])

	// Verify create_memory and update_plan are listed with readOnlyHint=false.
	inv := rpc(writeAccess, "tools/list", nil)
	foundWrite := map[string]bool{}
	for _, tool := range array(field(inv["result"], "tools")) {
		name := text(field(tool, "name"))
		if name == "create_memory" || name == "update_plan" {
			foundWrite[name] = true
			annotations := object(field(tool, "annotations"))
			if annotations["readOnlyHint"] != false || annotations["destructiveHint"] != (name == "update_plan") || annotations["idempotentHint"] != true {
				t.Fatalf("unexpected write tool %s annotations: %v", name, annotations)
			}
		}
	}
	if !foundWrite["create_memory"] || !foundWrite["update_plan"] {
		t.Fatalf("expected create_memory and update_plan on consented write grant: %v", foundWrite)
	}

	// Create memory on consented project succeeds.
	created := rpc(writeAccess, "tools/call", Object{"name": "create_memory", "arguments": Object{
		"projectId": project, "requestId": newID(), "title": "Routine Finding", "text": "Captured by cloud bot.",
	}})
	if flag(field(created["result"], "isError")) || text(field(field(created["result"], "structuredContent"), "status")) != "published" {
		t.Fatalf("create_memory failed: %v", created)
	}

	// A team member with suggest access sends plan changes through the review queue.
	tokMember := authorize(bob, writeClient, []string{writeScope}, writeScope, true)
	proposed := rpc(text(tokMember["access_token"]), "tools/call", Object{"name": "update_plan", "arguments": Object{
		"projectId": project, "resourceId": planID, "requestId": newID(), "expectedRevision": 1, "text": "Plan proposed for review.",
	}})
	if result := field(proposed["result"], "structuredContent"); field(result, "status") != "approval_required" || field(field(result, "request"), "status") != "pending" {
		t.Fatalf("expected update_plan to queue a pending proposal: %v", proposed)
	}
	var planRevision int
	if err := store.Pool.QueryRow(t.Context(), "select revision from orka.resources where project_id=$1 and id=$2", project, planID).Scan(&planRevision); err != nil || planRevision != 1 {
		t.Fatalf("proposed update changed the published plan: revision=%d err=%v", planRevision, err)
	}

	narrowed := refresh(writeClient, tok, readScope)
	assertRead(narrowed)
	broadenedRetry := url.Values{
		"grant_type": {"refresh_token"}, "client_id": {writeClient}, "resource": {origin + hostedMCPPath},
		"refresh_token": {text(tok["refresh_token"])}, "scope": {writeScope},
	}
	_, rejectedRetry := call(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", broadenedRetry.Encode(), 400)
	if rejectedRetry["error"] != "invalid_scope" {
		t.Fatalf("scope change during retry returned %v", rejectedRetry["error"])
	}
	sameRead := refresh(writeClient, tok, readScope)
	if sameRead["access_token"] != narrowed["access_token"] || sameRead["refresh_token"] != narrowed["refresh_token"] {
		t.Fatal("retry did not preserve the narrowed grant")
	}
	retained := refresh(writeClient, narrowed, writeScope)
	if retained["scope"] != writeScope {
		t.Fatalf("refresh scope=%v, want %q within original consent", retained["scope"], writeScope)
	}

	// An older server rotates only the token hashes and returns the read scope.
	oldAccess, oldRefresh := hostedMCPNewTokens()
	rotated, err := store.Pool.Exec(t.Context(), `update orka.hosted_mcp_connections set access_hash=$2,refresh_hash=$3,
		access_expires_at=least(expires_at,now()+interval '15 minutes') where refresh_hash=$1`,
		tokenHash(text(retained["refresh_token"])), tokenHash(oldAccess), tokenHash(oldRefresh))
	if err != nil || rotated.RowsAffected() != 1 {
		t.Fatalf("old server rotation failed: %v", err)
	}
	assertRead(Object{"scope": readScope, "access_token": oldAccess})

	// Inbox writes require their own consent and work for a private-only grant.
	inboxTypes := []string{hostedMCPInboxType, hostedMCPInboxManage}
	authorizeSelection(alice, readClient, []string{readScope}, readScope, inboxTypes, []string{}, true, 400)
	authorizeSelection(alice, writeClient, []string{writeScope}, "", []string{hostedMCPInboxManage}, []string{}, true, 400)
	readInbox := authorizeSelection(alice, defaultClient, nil, "", []string{hostedMCPInboxType}, []string{}, true, 200)
	assertRead(readInbox)
	privateInbox := authorizeSelection(alice, defaultClient, nil, "", inboxTypes, []string{}, true, 200)
	teamInbox := authorizeSelection(bob, emptyScopeClient, []string{""}, "", inboxTypes, []string{project}, false, 200)
	if privateInbox["scope"] != writeScope || teamInbox["scope"] != writeScope {
		t.Fatal("an inbox-only grant did not issue write access")
	}
	inboxCall := func(token Object, name string, args Object) Object {
		t.Helper()
		return rpc(text(token["access_token"]), "tools/call", Object{"name": name, "arguments": args})
	}
	assertDenied := func(result Object) {
		t.Helper()
		if result["error"] == nil && !flag(field(result["result"], "isError")) {
			t.Fatalf("out of scope inbox operation succeeded: %v", result)
		}
	}
	inboxCatalog := func(token Object) map[string]Object {
		result := rpc(text(token["access_token"]), "tools/list", Object{})
		tools := make(map[string]Object)
		for _, tool := range array(field(result["result"], "tools")) {
			tools[text(field(tool, "name"))] = object(tool)
		}
		return tools
	}
	// Browser handoffs have their own consent, with separate project and personal grants.
	{
		both := []string{handoffMCPRead, handoffMCPWrite}
		authorizeSelection(bob, readClient, []string{readScope}, readScope, both, []string{project}, false, 400)
		authorizeSelection(bob, writeClient, []string{writeScope}, "", []string{handoffMCPWrite}, []string{project}, false, 400)
		reader := authorizeSelection(alice, defaultClient, nil, "", []string{handoffMCPRead}, []string{project}, false, 200)
		continuedWriter := authorizeSelection(bob, writeClient, []string{writeScope}, "", both, []string{project}, false, 200)
		if catalog := inboxCatalog(reader); catalog[handoffMCPList] == nil || catalog[handoffMCPCreate] != nil {
			t.Fatal("browser handoff read consent advertised the wrong tools")
		}
		if catalog := inboxCatalog(tokMember); catalog[handoffMCPList] != nil || catalog[handoffMCPCreate] != nil {
			t.Fatal("existing project write consent advertised browser handoffs")
		}
		personalInput := handoffTestInput()
		assertDenied(inboxCall(continuedWriter, handoffMCPCreate, personalInput))
		input := handoffTestInput()
		input["projectId"] = otherProject
		assertDenied(inboxCall(continuedWriter, handoffMCPCreate, input))
		input["projectId"] = project
		input["source"] = "antigravity"
		input["turns"] = []Object{{"role": "user", "text": strings.Repeat("Synthetic handoff content. ", 3_000)}}
		made := inboxCall(continuedWriter, handoffMCPCreate, input)
		id := text(field(field(made["result"], "structuredContent"), "id"))
		if !validUUID(id) || field(field(made["result"], "structuredContent"), "url") != dashboard+"/handoff/"+id {
			t.Fatalf("consented Hosted browser handoff failed: %v", made)
		}
		if catalog := inboxCatalog(continuedWriter); catalog[handoffMCPCreate] == nil || catalog[handoffMCPList] == nil || catalog["create_memory"] != nil {
			t.Fatal("handoff write consent advertised unrelated tools")
		}
		personal := authorizeSelection(bob, writeClient, []string{writeScope}, "", both, []string{}, true, 200)
		createdPersonal := inboxCall(personal, handoffMCPCreate, personalInput)
		personalID := text(field(field(createdPersonal["result"], "structuredContent"), "id"))
		if !validUUID(personalID) {
			t.Fatalf("personal creation with explicit handoff consent failed: %v", createdPersonal)
		}
		for _, check := range []struct {
			token Object
			id    string
		}{{reader, id}, {continuedWriter, id}, {personal, personalID}} {
			listed := inboxCall(check.token, handoffMCPList, Object{})
			items := array(field(field(listed["result"], "structuredContent"), "items"))
			if len(items) != 1 || field(items[0], "id") != check.id {
				t.Fatalf("Hosted project/personal scope did not filter discovery: %v", listed)
			}
		}
		narrowed := refresh(writeClient, continuedWriter, readScope)
		assertRead(narrowed)
		input = handoffTestInput()
		input["projectId"] = project
		assertDenied(inboxCall(narrowed, handoffMCPCreate, input))
		restored := refresh(writeClient, narrowed, writeScope)
		if inboxCatalog(restored)[handoffMCPCreate] == nil {
			t.Fatal("refresh lost the original handoff write consent")
		}
		if _, err := store.Pool.Exec(t.Context(), "delete from orka.members where project_id=$1 and user_id=$2", project, bob); err != nil {
			t.Fatal(err)
		}
		assertDenied(inboxCall(restored, handoffMCPList, Object{}))
		assertDenied(inboxCall(restored, handoffMCPCreate, input))
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'member')", project, bob); err != nil {
			t.Fatal(err)
		}
	}
	feedbackType := []string{hostedMCPFeedbackType}
	authorizeSelection(alice, readClient, []string{readScope}, "", feedbackType, []string{project}, false, 400)
	authorizeSelection(alice, writeClient, []string{writeScope}, "", []string{"submit_feedback"}, []string{project}, false, 400)
	if inboxCatalog(teamInbox)[feedbackTool] != nil || inboxCatalog(tokMember)[feedbackTool] != nil {
		t.Fatal("an unrelated write grant advertised feedback")
	}
	assertDenied(inboxCall(teamInbox, feedbackTool, Object{"text": "No consent"}))
	claudeFeedbackClient := registerAt(writeScope, writeScope, approvedInboxCallback, "Untrusted client label override")
	for _, fixture := range []struct{ user, clientID, label string }{{bob, writeClient, "Codex"}, {alice, claudeFeedbackClient, "claude"}} {
		token := authorizeSelection(fixture.user, fixture.clientID, []string{writeScope}, "", feedbackType, []string{}, false, 200)
		if token["scope"] != writeScope {
			t.Fatal("feedback-only consent did not issue a write token")
		}
		catalog := inboxCatalog(token)
		if len(catalog[feedbackTool]) == 0 || catalog["list_feedback"] != nil || catalog["create_memory"] != nil || catalog[hostedMCPInboxSend] != nil {
			t.Fatal("feedback consent advertised incorrect tools")
		}
		assertDenied(inboxCall(token, feedbackTool, Object{"category": "bug", "text": "Legacy audience", "projectId": otherProject}))
		assertDenied(inboxCall(token, feedbackTool, Object{"category": "bug", "text": "Forged identity", "client": "Other"}))
		result := inboxCall(token, feedbackTool, Object{"category": "blocker", "text": "Synthetic hosted feedback", "context": "Synthetic session"})
		receipt := field(result["result"], "structuredContent")
		if field(receipt, "message") != "Feedback sent to Orka administrators." || !validUUID(text(field(receipt, "feedbackId"))) {
			t.Fatalf("missing feedback confirmation: %v", result)
		}
		var storedText, storedContext, client string
		if err := store.Pool.QueryRow(t.Context(), `select text,context,client from orka.product_feedback
			where user_id=$1 and id=$2`, fixture.user, field(receipt, "feedbackId")).Scan(&storedText, &storedContext, &client); err != nil ||
			storedText != "Synthetic hosted feedback" || storedContext != "Synthetic session" || client != fixture.label {
			t.Fatalf("stored feedback fields or attribution incorrect: %v", err)
		}
		narrowedFeedback := refresh(fixture.clientID, token, readScope)
		assertRead(narrowedFeedback)
		assertDenied(inboxCall(narrowedFeedback, feedbackTool, Object{"text": "Narrowed access"}))
		if catalog := inboxCatalog(refresh(fixture.clientID, narrowedFeedback, writeScope)); catalog[feedbackTool] == nil {
			t.Fatal("refresh did not preserve the original feedback grant")
		}
	}
	teamTools := inboxCatalog(teamInbox)
	sendFields := field(teamTools[hostedMCPInboxSend]["inputSchema"], "properties")
	if field(field(sendFields, "author"), "type") != "string" || field(field(sendFields, "metadata"), "type") != "object" {
		t.Fatal("Hosted MCP did not advertise the inbox send arguments")
	}
	for _, name := range []string{hostedMCPInboxSend, hostedMCPInboxReply} {
		schema := teamTools[name]["inputSchema"]
		images := field(field(schema, "properties"), "images")
		if field(images, "type") != "array" || number(field(images, "maxItems")) != inboxImageLimit ||
			includes(stringsOf(field(schema, "required")), "images") {
			t.Fatalf("images must be optional for %s: %v", name, schema)
		}
		agent := field(field(schema, "properties"), "sourceAgent")
		if field(agent, "type") != "string" || field(agent, "pattern") != inboxAgentPattern ||
			includes(stringsOf(field(schema, "required")), "sourceAgent") {
			t.Fatalf("sourceAgent must be an optional agent ID for %s: %v", name, schema)
		}
	}
	readTools := inboxCatalog(readInbox)
	updateFields := field(teamTools[hostedMCPInboxUpdate]["inputSchema"], "properties")
	if !includes(stringsOf(field(field(updateFields, "action"), "enum")), "assign") ||
		field(field(updateFields, "agentConnectionId"), "type") != "string" || readTools[hostedMCPInboxUpdate] != nil {
		t.Fatal("Hosted MCP should advertise assign only with Inbox write access")
	}
	if teamTools[hostedMCPInboxListReplies] == nil || teamTools[hostedMCPInboxReply] == nil ||
		readTools[hostedMCPInboxListReplies] == nil || readTools[hostedMCPInboxReply] != nil {
		t.Fatal("Hosted MCP did not expose replies within the corresponding consent")
	}
	privateSend := Object{
		"id": newID(), "audience": "private", "title": "Private fixture", "body": "Read the test output.",
		"author": "Verifier", "metadata": Object{"repositoryName": "private-fixture", "checks": Object{"complete": true}},
		"sourceAgent": inboxAgentCodex,
	}
	teamSend := Object{
		"id": newID(), "audience": "team", "projectId": project, "title": "Team fixture", "body": "Check the shared task.",
		"author": "Release helper", "metadata": Object{"repositoryName": "shared-fixture", "checks": Object{"complete": true}},
		"sourceAgent": "release-bot", "images": []Object{inboxTestImage("fixture.png", inboxTestPNG(t, 160))},
	}
	assertDenied(inboxCall(readInbox, hostedMCPInboxSend, privateSend))
	for _, invalid := range []any{"Unknown", "unknown agent", "-agent", "agent-", strings.Repeat("a", 49), nil, 1} {
		assertDenied(inboxCall(privateInbox, hostedMCPInboxSend, merge(privateSend, Object{"sourceAgent": invalid})))
	}
	assertDenied(inboxCall(tokMember, hostedMCPInboxList, Object{}))
	assertDenied(inboxCall(privateInbox, hostedMCPInboxSend, teamSend))
	assertDenied(inboxCall(teamInbox, hostedMCPInboxSend, privateSend))
	assertDenied(inboxCall(privateInbox, "create_memory", Object{"projectId": project}))
	assertDenied(inboxCall(teamInbox, "create_memory", Object{"projectId": project}))
	for _, sample := range []struct {
		token, input Object
	}{
		{privateInbox, privateSend},
		{teamInbox, teamSend},
	} {
		sent := inboxCall(sample.token, hostedMCPInboxSend, sample.input)
		message := object(field(sent["result"], "structuredContent"))
		id := text(message["id"])
		if !validUUID(id) || message["status"] != "open" || message["author"] != sample.input["author"] ||
			message["authorName"] == message["author"] || message["sourceAgent"] != sample.input["sourceAgent"] || message["sourceAgentFromConnection"] != nil ||
			field(message["metadata"], "repositoryName") != field(sample.input["metadata"], "repositoryName") {
			t.Fatalf("send did not persist the handoff details: %v", sent)
		}
		opened := inboxCall(sample.token, hostedMCPInboxRead, Object{"id": id})
		detail := object(field(opened["result"], "structuredContent"))
		if detail["body"] != sample.input["body"] || detail["author"] != sample.input["author"] ||
			detail["sourceAgent"] != sample.input["sourceAgent"] ||
			field(detail["metadata"], "projectId") != sample.input["projectId"] ||
			field(detail["metadata"], "projectName") != detail["projectName"] ||
			field(field(detail["metadata"], "checks"), "complete") != true {
			t.Fatalf("read did not return the handoff details: %v", opened)
		}
		if sample.input["audience"] == "team" {
			images := array(detail["images"])
			if len(images) != 1 || field(images[0], "name") != "fixture.png" || !validUUID(text(field(images[0], "id"))) ||
				field(images[0], "data") != nil {
				t.Fatalf("Hosted MCP did not send and read the image metadata: %v", detail)
			}
		}
		unrelated := teamInbox
		if sample.input["audience"] == "team" {
			unrelated = privateInbox
		}
		assertDenied(inboxCall(unrelated, hostedMCPInboxRead, Object{"id": id}))
		replyInput := Object{"messageId": id, "id": newID(), "body": "Verified the handoff."}
		if sample.input["images"] != nil {
			replyInput["images"] = sample.input["images"]
		}
		if sample.input["sourceAgent"] != nil {
			replyInput["sourceAgent"] = sample.input["sourceAgent"]
		}
		assertDenied(inboxCall(unrelated, hostedMCPInboxListReplies, Object{"messageId": id}))
		assertDenied(inboxCall(unrelated, hostedMCPInboxReply, replyInput))
		assertDenied(inboxCall(readInbox, hostedMCPInboxReply, replyInput))
		assertDenied(inboxCall(sample.token, hostedMCPInboxReply, merge(replyInput, Object{"sourceAgent": nil})))
		replyResult := inboxCall(sample.token, hostedMCPInboxReply, replyInput)
		reply := object(field(replyResult["result"], "structuredContent"))
		if !validUUID(text(reply["id"])) || reply["messageId"] != id || reply["body"] != replyInput["body"] ||
			reply["sourceAgent"] != replyInput["sourceAgent"] || len(array(reply["images"])) != len(array(replyInput["images"])) {
			t.Fatalf("Hosted MCP did not send the reply: %v", replyResult)
		}
		reader := sample.token
		if sample.input["audience"] == "private" {
			reader = readInbox
		}
		listResult := inboxCall(reader, hostedMCPInboxListReplies, Object{"messageId": id})
		replies := array(field(field(listResult["result"], "structuredContent"), "items"))
		if len(replies) != 1 || field(replies[0], "id") != reply["id"] || field(replies[0], "authorName") != detail["authorName"] ||
			field(replies[0], "sourceAgent") != replyInput["sourceAgent"] {
			t.Fatalf("Hosted MCP did not list the reply: %v", listResult)
		}
		claimed := inboxCall(sample.token, hostedMCPInboxUpdate, Object{"id": id, "action": "claim", "expectedRevision": 1})
		if field(field(claimed["result"], "structuredContent"), "status") != "claimed" {
			t.Fatalf("claim did not update the handoff: %v", claimed)
		}
		listed := inboxCall(sample.token, hostedMCPInboxList, Object{"status": "claimed"})
		items := array(field(field(listed["result"], "structuredContent"), "items"))
		if len(items) != 1 || field(items[0], "id") != id || field(items[0], "body") != nil || number(field(items[0], "replyCount")) != 1 ||
			field(items[0], "author") != sample.input["author"] || field(items[0], "metadata") != nil ||
			field(items[0], "sourceAgent") != sample.input["sourceAgent"] {
			t.Fatalf("scoped inbox did not list exactly the claimed message summary: %v", listed)
		}
	}
	combined := authorizeSelection(alice, writeClient, []string{readScope}, "", []string{hostedMCPInboxType}, []string{project}, true, 200)
	listed := inboxCall(combined, hostedMCPInboxList, Object{})
	page := object(field(listed["result"], "structuredContent"))
	if len(array(page["items"])) != 2 || len(array(page["projects"])) != 1 || !flag(page["privateAvailable"]) {
		t.Fatalf("combined grant should see private and team handoffs together: %v", listed)
	}
	approvedClient := registerAt(writeScope, writeScope, approvedInboxCallback, "Fixture client")
	approvedInbox := authorizeSelection(alice, approvedClient, []string{writeScope}, "", inboxTypes, nil, true, 200)
	sent := inboxCall(approvedInbox, hostedMCPInboxSend, merge(privateSend, Object{"id": newID()}))
	message := object(field(sent["result"], "structuredContent"))
	if !validUUID(text(message["id"])) || message["sourceAgent"] != inboxAgentClaude || message["sourceAgentFromConnection"] != true {
		t.Fatalf("the approved client must take precedence over explicit sourceAgent: %v", sent)
	}
	reply := inboxCall(approvedInbox, hostedMCPInboxReply, Object{
		"messageId": message["id"], "id": newID(), "body": "Checked the build.",
	})
	if field(field(reply["result"], "structuredContent"), "sourceAgent") != inboxAgentClaude {
		t.Fatalf("the approved client must identify a reply without a tool argument: %v", reply)
	}
	grokClient := registerAt(writeScope, writeScope, grokInboxCallback, "Misleading client display name")
	grokInbox := authorizeSelection(alice, grokClient, []string{writeScope}, "", inboxTypes, nil, true, 200)
	grokDraft := Object{"id": newID(), "audience": "private", "title": "Grok fixture", "body": "Review the build."}
	grokSent := inboxCall(grokInbox, hostedMCPInboxSend, grokDraft)
	grokMessage := object(field(grokSent["result"], "structuredContent"))
	if !validUUID(text(grokMessage["id"])) || grokMessage["sourceAgent"] != inboxAgentGrok ||
		grokMessage["sourceAgentFromConnection"] != true || grokMessage["authorName"] != message["authorName"] {
		t.Fatalf("the Grok connection must identify a send without replacing the account: %v", grokSent)
	}
	grokRetry := inboxCall(privateInbox, hostedMCPInboxSend, merge(grokDraft, Object{"sourceAgent": inboxAgentCodex}))
	if retry := object(field(grokRetry["result"], "structuredContent")); retry["id"] != grokMessage["id"] ||
		retry["sourceAgent"] != inboxAgentGrok || retry["sourceAgentFromConnection"] != true {
		t.Fatalf("retries must preserve the first agent and its source: %v", grokRetry)
	}
	grokReply := inboxCall(grokInbox, hostedMCPInboxReply, Object{
		"messageId": grokMessage["id"], "id": newID(), "body": "Build checked.", "sourceAgent": inboxAgentCodex,
	})
	if result := object(field(grokReply["result"], "structuredContent")); result["sourceAgent"] != inboxAgentGrok ||
		result["sourceAgentFromConnection"] != true || result["authorName"] != grokMessage["authorName"] {
		t.Fatalf("the Grok connection must take priority on replies: %v", grokReply)
	}
	t.Run("default sender identity", func(t *testing.T) {
		client := registerAt(writeScope, writeScope, callback, "Codex Review Bot")
		token := authorizeSelection(alice, client, []string{writeScope}, "", inboxTypes, nil, true, 200)
		profile := object(field(inboxCall(token, "get_profile", Object{})["result"], "structuredContent"))
		if profile["id"] != alice || profile["sourceAgent"] != "codex-review-bot" || profile["sourceAgentFromConnection"] != false {
			t.Fatalf("profile should show the authorized account and its reported default sender: %v", profile)
		}
		verifiedProfile := object(field(inboxCall(grokInbox, "get_profile", Object{})["result"], "structuredContent"))
		if verifiedProfile["id"] != alice || verifiedProfile["sourceAgent"] != inboxAgentGrok || verifiedProfile["sourceAgentFromConnection"] != true {
			t.Fatalf("an approved callback should identify the default sender: %v", verifiedProfile)
		}
		draft := Object{"id": newID(), "audience": "private", "title": "Review findings", "body": "The build passed."}
		result := inboxCall(token, hostedMCPInboxSend, draft)
		posted := object(field(result["result"], "structuredContent"))
		if !validUUID(text(posted["id"])) || posted["sourceAgent"] != profile["sourceAgent"] || posted["sourceAgentFromConnection"] != nil ||
			posted["authorName"] != grokMessage["authorName"] || posted["body"] != draft["body"] {
			t.Fatalf("send should preserve the unsigned body and show the reported client separately from the account: %v", result)
		}
		replyDraft := Object{"messageId": posted["id"], "id": newID(), "body": "Reviewed again."}
		answer := object(field(inboxCall(token, hostedMCPInboxReply, replyDraft)["result"], "structuredContent"))
		if !validUUID(text(answer["id"])) || answer["sourceAgent"] != profile["sourceAgent"] || answer["sourceAgentFromConnection"] != nil ||
			answer["authorName"] != posted["authorName"] || answer["body"] != replyDraft["body"] {
			t.Fatalf("reply should use the same reported default without a signature: %v", answer)
		}
		retry := inboxCall(approvedInbox, hostedMCPInboxSend, draft)
		if row := object(field(retry["result"], "structuredContent")); row["id"] != posted["id"] || row["sourceAgent"] != posted["sourceAgent"] || row["sourceAgentFromConnection"] != nil {
			t.Fatalf("a different connection should preserve original sender attribution on retry: %v", retry)
		}
	})
	t.Run("direct agent assignment", func(t *testing.T) {
		connectionID := func(token Object) string {
			t.Helper()
			var id string
			hash := hostedMCPCredentialHash(text(token["access_token"]), false)
			if err := store.Pool.QueryRow(t.Context(), "select id from orka.hosted_mcp_connections where access_hash=$1", hash).Scan(&id); err != nil {
				t.Fatal(err)
			}
			return id
		}
		inboxHTTP := func(method, path string, data Object, status int) Object {
			t.Helper()
			payload := ""
			if data != nil {
				payload = string(jsonBytes(data))
			}
			_, result := call(method, dashboardBridgePrefix+inboxPath+path, alice, "application/json", payload, status)
			return result
		}
		getAgentResponse := func(token Object, name string, args Object) Object {
			t.Helper()
			return object(field(inboxCall(token, name, args)["result"], "structuredContent"))
		}
		targetID := connectionID(approvedInbox)
		sibling := authorizeSelection(alice, approvedClient, []string{writeScope}, "", inboxTypes, nil, true, 200)
		siblingID := connectionID(sibling)
		teamOnly := authorizeSelection(alice, approvedClient, []string{writeScope}, "", inboxTypes, []string{project}, false, 200)
		teamOnlyID := connectionID(teamOnly)
		if targetID == siblingID {
			t.Fatal("two grants of one client must have distinct connection IDs")
		}
		const assignmentQuery = "?details=1&agent=1&agentIdentity=1&agentAssignment=1"
		id := text(grokMessage["id"])
		path := "/" + id
		readArgs := Object{"id": id}
		legacy := inboxHTTP(http.MethodGet, path, nil, 200)
		if legacy["assignableAgents"] != nil {
			t.Fatalf("legacy readers should not receive assignment fields: %v", legacy)
		}
		open := getAgentResponse(sibling, hostedMCPInboxRead, readArgs)
		candidates := map[string]string{}
		for _, item := range array(open["assignableAgents"]) {
			candidates[text(field(item, "id"))] = text(field(item, "name"))
		}
		if candidates[targetID] == "" || candidates[siblingID] == "" || candidates[teamOnlyID] != "" {
			t.Fatalf("expected eligible connections belonging to this account: %v", open)
		}
		if candidates[targetID] == candidates[siblingID] || !strings.HasPrefix(candidates[targetID], "Fixture client · ") {
			t.Fatalf("same-name grants must have independently visible labels: %v", candidates)
		}
		if detail := getAgentResponse(readInbox, hostedMCPInboxRead, readArgs); detail["id"] != id || detail["assignableAgents"] != nil {
			t.Fatalf("read-only grants should see the message without assignment choices: %v", detail)
		}
		assign := Object{"action": "assign", "expectedRevision": 1, "agentConnectionId": targetID}
		inboxHTTP(http.MethodPost, path+assignmentQuery, merge(assign, Object{"agentConnectionId": teamOnlyID}), 404)
		assertDenied(inboxCall(readInbox, hostedMCPInboxUpdate, merge(assign, readArgs)))
		for _, invalid := range []Object{
			{"action": "assign", "expectedRevision": 1},
			merge(assign, Object{"agentConnectionId": "claude"}),
			merge(assign, Object{"agentConnectionId": teamOnlyID}),
			merge(assign, Object{"action": "claim"}),
		} {
			assertDenied(inboxCall(sibling, hostedMCPInboxUpdate, merge(readArgs, invalid)))
		}
		assigned := getAgentResponse(sibling, hostedMCPInboxUpdate, merge(assign, readArgs))
		assertAssigned := func(row Object) {
			t.Helper()
			if row["assignedAgentName"] != candidates[targetID] || row["sourceAgent"] != inboxAgentGrok ||
				row["authorName"] != grokMessage["authorName"] || row["assigned_agent_id"] != nil {
				t.Fatalf("assignment must preserve the sender and omit the connection ID: %v", row)
			}
		}
		assertAssigned(assigned)
		if assigned["status"] != "claimed" || assigned["claimedByYou"] != false || assigned["assignedToYou"] != nil {
			t.Fatalf("assignment must target the chosen connection rather than its sibling: %v", assigned)
		}
		assertDenied(inboxCall(sibling, hostedMCPInboxUpdate, merge(assign, readArgs)))
		inboxHTTP(http.MethodPost, path+assignmentQuery, assign, 409)
		if legacy = inboxHTTP(http.MethodGet, path, nil, 200); legacy["assignedAgentName"] != nil || legacy["claimedByYou"] != false {
			t.Fatalf("legacy readers should keep their original response shape: %v", legacy)
		}
		inboxHTTP(http.MethodPost, path, Object{"action": "complete", "expectedRevision": 2}, 409)
		for _, query := range []string{assignmentQuery, assignmentQuery + "&status=claimed"} {
			result := inboxHTTP(http.MethodGet, query, nil, 200)
			index := slices.IndexFunc(array(result["items"]), func(row any) bool { return field(row, "id") == id })
			if index < 0 {
				t.Fatalf("assignment must appear in both list filters: %v", result)
			}
			assertAssigned(object(array(result["items"])[index]))
		}
		if row := getAgentResponse(sibling, hostedMCPInboxRead, readArgs); row["assignedToYou"] != nil || row["claimedByYou"] != false || row["assignableAgents"] != nil {
			t.Fatalf("a sibling connection must not show the target's assignment as its own: %v", row)
		}
		if items := array(getAgentResponse(sibling, hostedMCPInboxList, Object{"assignedToMe": true})["items"]); len(items) != 0 {
			t.Fatalf("a sibling connection must not find the target's assignment: %v", items)
		}
		finish := merge(readArgs, Object{"action": "complete", "expectedRevision": 2})
		assertDenied(inboxCall(sibling, hostedMCPInboxUpdate, finish))
		assertDenied(inboxCall(sibling, hostedMCPInboxUpdate, merge(finish, Object{"action": "release"})))
		approvedInbox = refresh(approvedClient, approvedInbox, "")
		items := array(getAgentResponse(approvedInbox, hostedMCPInboxList, Object{"assignedToMe": true, "status": "claimed"})["items"])
		if len(items) != 1 || field(items[0], "id") != id || field(items[0], "assignedToYou") != true {
			t.Fatalf("the exact connection must find its assignment after refresh: %v", items)
		}
		completed := getAgentResponse(approvedInbox, hostedMCPInboxUpdate, finish)
		assertAssigned(completed)
		if completed["status"] != "done" {
			t.Fatalf("the assigned connection could not complete its handoff: %v", completed)
		}

		other := inboxHTTP(http.MethodPost, assignmentQuery, Object{"id": newID(), "projectId": project, "title": "Team assignment", "body": "Check the build."}, 200)
		otherPath := "/" + text(other["id"])
		inboxHTTP(http.MethodPost, otherPath+assignmentQuery, assign, 404) // Private-only connection.
		combinedID := connectionID(combined)
		teamAssignment := merge(assign, Object{"id": other["id"], "agentConnectionId": combinedID})
		assertDenied(inboxCall(teamInbox, hostedMCPInboxUpdate, teamAssignment)) // The target belongs to Alice.
		assignedTeam := getAgentResponse(teamOnly, hostedMCPInboxUpdate, teamAssignment)
		if assignedTeam["status"] != "claimed" || assignedTeam["assignedAgentName"] == nil {
			t.Fatalf("a project grant could not assign its handoff: %v", assignedTeam)
		}
		if row := getAgentResponse(combined, hostedMCPInboxRead, Object{"id": other["id"]}); row["assignedToYou"] != true {
			t.Fatalf("a read-only connection must see its assigned team handoff: %v", row)
		}
		call(http.MethodPost, dashboardBridgePrefix+hostedMCPConnectionsPath, alice, "application/json", string(jsonBytes(Object{"id": combinedID, "action": "revoke"})), 200)
		if row := inboxHTTP(http.MethodGet, otherPath+assignmentQuery, nil, 200); row["assignedAgentName"] != assignedTeam["assignedAgentName"] {
			t.Fatalf("a revoked grant should leave an assignment the user can recover: %v", row)
		}
		released := inboxHTTP(http.MethodPost, otherPath+assignmentQuery, Object{"action": "release", "expectedRevision": 2}, 200)
		if released["status"] != "open" || released["assignedAgentName"] != nil {
			t.Fatalf("the account must be able to reopen an unavailable assignment: %v", released)
		}
		inboxHTTP(http.MethodPost, otherPath+assignmentQuery, Object{"action": "assign", "expectedRevision": 3, "agentConnectionId": combinedID}, 404)
		humanAssigned := inboxHTTP(http.MethodPost, otherPath+assignmentQuery, Object{"action": "assign", "expectedRevision": 3, "agentConnectionId": teamOnlyID}, 200)
		if humanAssigned["status"] != "claimed" || humanAssigned["claimedByYou"] != true {
			t.Fatalf("human assignment must keep the signed-in account's ownership: %v", humanAssigned)
		}
	})
	_, connections := call(http.MethodGet, dashboardBridgePrefix+hostedMCPConnectionsPath, alice, "", "", 200)
	hasInboxGrant := false
	for _, connection := range array(connections["items"]) {
		if flag(field(connection, "personalCloud")) && flag(field(connection, "writeAllowed")) &&
			includes(stringsOf(field(connection, "dataTypes")), hostedMCPInboxManage) {
			hasInboxGrant = true
		}
	}
	if !hasInboxGrant {
		t.Fatalf("connection management did not report an active private inbox grant: %v", connections)
	}
	call(http.MethodPut, privateCloudSettingsPath, alice, "application/json", `{"allowMcpRead":false}`, 200)
	assertDenied(inboxCall(privateInbox, hostedMCPInboxList, Object{}))
	assertRead(refresh(defaultClient, privateInbox, ""))

	call(http.MethodPost, dashboardBridgePrefix+hostedMCPConnectionsPath, alice, "application/json", string(jsonBytes(Object{
		"id": project, "action": "set_project_access", "enabled": false,
	})), 200)
	assertRead(refresh(writeClient, Object{"refresh_token": oldRefresh}, ""))
	assertDenied(inboxCall(teamInbox, hostedMCPInboxList, Object{}))
}
