package server

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"slices"
	"strings"
	"testing"
)

// cliFixture is a Hosted MCP service with CLI sign-in turned on, two accounts
// and a project each. Alice also belongs to Bob's project.
type cliFixture struct {
	t                                 *testing.T
	store                             *Store
	api                               *API
	origin, callback                  string
	alice, bob, project, otherProject string
}

func newCLIFixture(t *testing.T, mode string) *cliFixture {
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
	f := &cliFixture{t: t, store: store, origin: "https://api.example.test", callback: "https://agent.example.test/callback",
		alice: newID(), bob: newID(), project: newID(), otherProject: newID()}
	for id, owner := range map[string]string{f.project: f.alice, f.otherProject: f.bob} {
		f.exec("insert into orka.projects(id,name,created_by) values($1,'CLI fixture',$2)", id, owner)
		f.exec("insert into orka.members values($1,$2,'owner')", id, owner)
		f.exec("insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,now()-interval '1 hour')", id)
	}
	f.exec("insert into orka.members values($1,$2,'member')", f.otherProject, f.alice)
	t.Cleanup(func() {
		for _, query := range []string{
			// Tickets and credentials leave with their connection.
			`with gone as (delete from orka.hosted_mcp_connections where user_id in ($1,$2) returning client_id)
				delete from orka.hosted_mcp_clients where id in (select client_id from gone)`,
			"delete from orka.private_cloud_items where owner_id in ($1,$2)",
			"delete from orka.cloud_session_preferences where owner_id in ($1,$2)",
			"delete from orka.devices where owner in ($1,$2)",
			"delete from orka.intake where author in ($1,$2)",
		} {
			if _, err := store.Pool.Exec(context.Background(), query, f.alice, f.bob); err != nil {
				t.Log(err)
			}
		}
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.projects where id in ($1,$2)", f.project, f.otherProject); err != nil {
			t.Log(err)
		}
	})
	settings := AuthSettings{Mode: mode, Password: mode == "self-hosted", PublicURL: f.origin}
	if mode == "cloud" {
		settings.DashboardURL, settings.dashboardKey = "https://orka.example.test", strings.Repeat("f", 32)
	}
	settings.hostedMCP, err = loadHostedMCPSettings("true", "", f.callback, "", settings)
	if err != nil {
		t.Fatal(err)
	}
	if err := configureCLILogin(&settings, "true"); err != nil {
		t.Fatal(err)
	}
	f.api = NewAPI(store, settings, "")
	f.api.Authenticate = func(_ context.Context, token string) (string, error) {
		if token == f.alice || token == f.bob {
			return token, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}
	return f
}

func (f *cliFixture) exec(query string, args ...any) {
	f.t.Helper()
	if _, err := f.store.Pool.Exec(f.t.Context(), query, args...); err != nil {
		f.t.Fatal(err)
	}
}

func (f *cliFixture) count(query string, args ...any) int {
	f.t.Helper()
	var n int
	if err := f.store.Pool.QueryRow(f.t.Context(), query, args...).Scan(&n); err != nil {
		f.t.Fatal(err)
	}
	return n
}

func (f *cliFixture) request(method, path string, headers map[string]string, body string) *httptest.ResponseRecorder {
	f.t.Helper()
	req := httptest.NewRequestWithContext(f.t.Context(), method, f.origin+path, strings.NewReader(body))
	// Both the desktop and the CLI support resource permissions.
	req.Header.Set("X-Orka-Governance", "1")
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	if strings.HasPrefix(path, dashboardBridgePrefix) {
		req.Header.Set("X-Orka-Dashboard-Key", f.api.Settings.dashboardKey)
	}
	for key, value := range headers {
		req.Header.Set(key, value)
	}
	rec := httptest.NewRecorder()
	f.api.ServeHTTP(rec, req)
	return rec
}

// call sends JSON with an optional bearer token and checks the status.
func (f *cliFixture) call(method, path, token string, body any, status int) Object {
	f.t.Helper()
	headers, payload := map[string]string{}, ""
	if token != "" {
		headers["Authorization"] = "Bearer " + token
	}
	if body != nil {
		payload = string(jsonBytes(body))
	}
	rec := f.request(method, path, headers, payload)
	if rec.Code != status {
		f.t.Fatalf("%s %s -> %d, want %d: %s", method, path, rec.Code, status, rec.Body)
	}
	if rec.Body.Len() == 0 {
		return nil
	}
	result, err := decode(rec.Body.Bytes())
	if err != nil {
		f.t.Fatal(err)
	}
	return object(result)
}

// connect stores a consented connection and returns its access token.
func (f *cliFixture) connect(user string, types, projects []string, personal, write bool) (access, connection string) {
	f.t.Helper()
	client, connection := newID(), newID()
	access = base64.RawURLEncoding.EncodeToString(randomBytes(32))
	hash := hostedMCPCredentialHash(access, false)
	f.exec("insert into orka.hosted_mcp_clients(id,registration_hash,name,redirect_uris) values($1,$2,'CLI agent',$3)", client, "fixture:"+client, []string{f.callback})
	f.exec(`insert into orka.hosted_mcp_connections(id,user_id,client_id,redirect_uri,project_ids,data_types,personal_cloud,access_hash,refresh_hash,
		access_expires_at,expires_at,consented_at,write_granted,write_access_hash)
		values($1,$2,$3,$4,$5::text[]::uuid[],$6,$7,$8,$9,now()+interval '15 minutes',now()+interval '30 days',now(),$10,case when $10 then $8 end)`,
		connection, user, client, f.callback, projects, types, personal, hash, tokenHash(newID()), write)
	return access, connection
}

// tool calls a Hosted MCP tool and returns its structured result, text and error flag.
func (f *cliFixture) tool(access, name string, args Object) (Object, string, bool) {
	f.t.Helper()
	response := f.call(http.MethodPost, hostedMCPPath, access, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
		"params": Object{"name": name, "arguments": args}}, 200)
	result := object(response["result"])
	if result == nil {
		f.t.Fatalf("%s returned no result: %v", name, response)
	}
	return object(result["structuredContent"]), text(field(array(result["content"])[0], "text")), flag(result["isError"])
}

func (f *cliFixture) ticket(access string, args Object) string {
	f.t.Helper()
	answer, message, failed := f.tool(access, hostedMCPCLILoginTool, args)
	if failed || !cliTicketPattern.MatchString(text(answer["ticket"])) {
		f.t.Fatalf("ticket creation failed: %s %v", message, answer)
	}
	return text(answer["ticket"])
}

func TestHostedMCPCLISettings(t *testing.T) {
	env := func(values ...string) map[string]string {
		result := map[string]string{"PUBLIC_URL": "https://sync.example.test", "ORKA_HOSTED_MCP_ENABLED": "true",
			"ORKA_HOSTED_MCP_REDIRECT_URIS": "https://agent.example.test/callback"}
		for i := 0; i < len(values); i += 2 {
			result[values[i]] = values[i+1]
		}
		return result
	}
	for value, want := range map[string]bool{"": false, "false": false, "true": true} {
		settings, err := SettingsFromEnv(env("ORKA_HOSTED_MCP_CLI_LOGIN", value), false)
		if err != nil || settings.hostedMCP.cliLogin != want {
			t.Fatalf("ORKA_HOSTED_MCP_CLI_LOGIN=%q: %v %v", value, settings.hostedMCP, err)
		}
	}
	for _, invalid := range []map[string]string{
		env("ORKA_HOSTED_MCP_CLI_LOGIN", "yes"), env("ORKA_HOSTED_MCP_CLI_LOGIN", "TRUE"),
		env("ORKA_HOSTED_MCP_ENABLED", "false", "ORKA_HOSTED_MCP_CLI_LOGIN", "true"),
	} {
		if _, err := SettingsFromEnv(invalid, false); err == nil {
			t.Fatalf("accepted invalid CLI sign-in configuration: %v", invalid)
		}
	}
	if settings, err := SettingsFromEnv(map[string]string{"ORKA_HOSTED_MCP_CLI_LOGIN": "false"}, false); err != nil || settings.hostedMCP != nil {
		t.Fatalf("turning CLI sign-in off without Hosted MCP failed: %v", err)
	}
	api := &API{Settings: AuthSettings{hostedMCP: &hostedMCPSettings{}}}
	all := []string{"context", hostedMCPCLILogin, "sessions", hostedMCPCLIWrites}
	if got := api.offeredTypes(all); !slices.Equal(got, []string{"context", "sessions"}) {
		t.Fatalf("switch off still offers CLI types: %v", got)
	}
	api.Settings.hostedMCP.cliLogin = true
	if got := api.offeredTypes(all); !slices.Equal(got, all) {
		t.Fatalf("switch on dropped types: %v", got)
	}
}

func TestHostedMCPCLIDataTypeDependencies(t *testing.T) {
	for _, tc := range []struct {
		types []string
		valid bool
	}{
		{[]string{"context", hostedMCPCLILogin}, true},
		{[]string{"sessions", "session_tools", hostedMCPCLILogin}, true},
		// The CLI reads a session only with its tool records, so this reads nothing.
		{[]string{"sessions", hostedMCPCLILogin, hostedMCPCLIWrites}, false},
		{[]string{"skills", hostedMCPCLILogin, hostedMCPCLIWrites}, true},
		{[]string{hostedMCPInboxType, hostedMCPCLILogin}, false},
		{[]string{hostedMCPCLILogin}, false},
		{[]string{"context", hostedMCPCLIWrites}, false},
	} {
		if got := hostedMCPValidDataTypes(tc.types) != nil; got != tc.valid {
			t.Fatalf("%v valid=%v, want %v", tc.types, got, tc.valid)
		}
	}
	types := []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}
	if got := hostedMCPDataTypesForWrite(types, false, false, false, false, false, false); !slices.Equal(got, types[:2]) {
		t.Fatalf("CLI writes stayed without write access: %v", got)
	}
	if got := hostedMCPDataTypesForWrite(types, false, false, false, false, false, true); !slices.Equal(got, types) {
		t.Fatalf("CLI writes were dropped: %v", got)
	}
	if label, ok := cliLabel(" laptop "); !ok || label != "laptop" {
		t.Fatalf("label=%v %v", label, ok)
	}
	for _, invalid := range []any{"", " ", strings.Repeat("a", 65), "two\nlines", 3} {
		if _, ok := cliLabel(invalid); ok {
			t.Fatalf("accepted label %q", invalid)
		}
	}
	if _, ok := cliLabel(strings.Repeat("é", 64)); !ok {
		t.Fatal("label limit counts bytes instead of characters")
	}
}

func TestHostedMCPCLIConsentOffersSignIn(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	consent := dashboardBridgePrefix + hostedMCPAuthorizationPath
	client := text(f.call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", Object{
		"client_name": "CLI consent " + newID(), "redirect_uris": []string{f.callback}, "token_endpoint_auth_method": "none",
	}, http.StatusCreated)["client_id"])
	start := func(scope string) (string, Object, string) {
		t.Helper()
		verifier := strings.Repeat("v", 43)
		sum := sha256.Sum256([]byte(verifier))
		query := url.Values{"client_id": {client}, "redirect_uri": {f.callback}, "response_type": {"code"}, "resource": {f.origin + hostedMCPPath},
			"scope": {scope}, "state": {"cli"}, "code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])}}
		rec := f.request(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), nil, "")
		location, _ := url.Parse(rec.Header().Get("Location"))
		tx := location.Query().Get("transaction")
		return tx, f.call(http.MethodGet, consent+"?transaction="+tx, f.alice, nil, 200), verifier
	}
	exchange := func(tx, verifier string, types []string, scope string) Object {
		t.Helper()
		approved := f.call(http.MethodPost, consent, f.alice, Object{"transaction": tx, "decision": "approve", "projectIds": []string{f.project},
			"dataTypes": types}, 200)
		redirect, _ := url.Parse(text(approved["redirectUrl"]))
		form := url.Values{"grant_type": {"authorization_code"}, "client_id": {client}, "resource": {f.origin + hostedMCPPath},
			"code": {redirect.Query().Get("code")}, "code_verifier": {verifier}, "redirect_uri": {f.callback}, "scope": {scope}}
		rec := f.request(http.MethodPost, hostedMCPOAuthPrefix+"token", map[string]string{"Content-Type": "application/x-www-form-urlencoded"}, form.Encode())
		token, _ := decode(rec.Body.Bytes())
		if rec.Code != 200 {
			t.Fatalf("token exchange -> %d: %s", rec.Code, rec.Body)
		}
		return object(token)
	}

	// Both CLI permissions are offered when the client asks to write.
	writeScope := hostedMCPScopeFor(true)
	tx, preview, verifier := start(writeScope)
	if offered := stringsOf(preview["dataTypes"]); !includes(offered, hostedMCPCLILogin) || !includes(offered, hostedMCPCLIWrites) {
		t.Fatalf("consent did not offer CLI sign-in: %v", preview)
	}
	// Sign-in needs a kind thencee can read, and consent says so as the
	// self-hosted page does. Sessions don't count without their tool calls.
	generic := "Choose at least one audience and data type"
	needsReadable := "To sign in the thencee CLI, also choose memories, skills, or sessions with their tool calls."
	for _, tc := range []struct {
		types   []string
		message string
	}{
		{[]string{"context", hostedMCPCLIWrites}, generic},
		{[]string{hostedMCPInboxType, hostedMCPCLILogin}, needsReadable},
		{[]string{"sessions", hostedMCPCLILogin}, needsReadable},
	} {
		refused := f.call(http.MethodPost, consent, f.alice, Object{"transaction": tx, "decision": "approve", "projectIds": []string{f.project}, "dataTypes": tc.types}, 400)
		if refused["error"] != tc.message {
			t.Fatalf("%v: %v", tc.types, refused)
		}
	}
	token := exchange(tx, verifier, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, writeScope)
	tools := f.call(http.MethodPost, hostedMCPPath, text(token["access_token"]), Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 200)
	var listed Object
	for _, tool := range array(field(tools["result"], "tools")) {
		if text(field(tool, "name")) == hostedMCPCLILoginTool {
			listed = object(tool)
		}
	}
	if annotations := object(listed["annotations"]); listed == nil || annotations["readOnlyHint"] != false || annotations["idempotentHint"] != false {
		t.Fatalf("CLI sign-in tool missing or read-only: %v", listed)
	}
	answer, message, failed := f.tool(text(token["access_token"]), hostedMCPCLILoginTool, Object{})
	if failed || !flag(field(answer["access"], "write")) {
		t.Fatalf("write connection created a read-only ticket: %s %v", message, answer)
	}

	// A read-only client cannot choose CLI writes, and its tickets are read-only.
	tx, preview, verifier = start(hostedMCPScope)
	if offered := stringsOf(preview["dataTypes"]); !includes(offered, hostedMCPCLILogin) || includes(offered, hostedMCPCLIWrites) {
		t.Fatalf("read-only consent offered CLI writes: %v", preview)
	}
	f.call(http.MethodPost, consent, f.alice, Object{"transaction": tx, "decision": "approve", "projectIds": []string{f.project},
		"dataTypes": []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}}, 400)
	token = exchange(tx, verifier, []string{"context", hostedMCPCLILogin}, hostedMCPScope)
	if _, message, failed := f.tool(text(token["access_token"]), hostedMCPCLILoginTool, Object{"readOnly": false}); !failed || !strings.Contains(message, "read-only") {
		t.Fatalf("read-only connection created a write ticket: %s", message)
	}

	// With the switch off, the service stops offering CLI sign-in and refuses it.
	f.api.Settings.hostedMCP.cliLogin = false
	tx, preview, _ = start(writeScope)
	if offered := stringsOf(preview["dataTypes"]); includes(offered, hostedMCPCLILogin) || includes(offered, hostedMCPCLIWrites) {
		t.Fatalf("consent offered CLI sign-in while it is off: %v", preview)
	}
	f.call(http.MethodPost, consent, f.alice, Object{"transaction": tx, "decision": "approve", "projectIds": []string{f.project},
		"dataTypes": []string{"context", hostedMCPCLILogin}}, 400)
	// Nor does it advise on a sign-in it doesn't offer, as the page doesn't.
	if refused := f.call(http.MethodPost, consent, f.alice, Object{"transaction": tx, "decision": "approve", "projectIds": []string{f.project},
		"dataTypes": []string{hostedMCPInboxType, hostedMCPCLILogin}}, 400); refused["error"] != generic {
		t.Fatalf("consent advised on CLI sign-in while it is off: %v", refused)
	}
	tools = f.call(http.MethodPost, hostedMCPPath, text(token["access_token"]), Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 200)
	for _, tool := range array(field(tools["result"], "tools")) {
		if text(field(tool, "name")) == hostedMCPCLILoginTool {
			t.Fatal("CLI sign-in tool listed while it is off")
		}
	}
	refused := f.call(http.MethodPost, hostedMCPPath, text(token["access_token"]), Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
		"params": Object{"name": hostedMCPCLILoginTool, "arguments": Object{}}}, 200)
	if refused["error"] == nil {
		t.Fatalf("CLI sign-in tool ran while it is off: %v", refused)
	}
}

func TestHostedMCPCLITickets(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, connection := f.connect(f.alice, []string{"context", "sessions", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project, f.otherProject}, true, true)
	answer, message, failed := f.tool(access, hostedMCPCLILoginTool, Object{"label": " work laptop "})
	ticket := text(answer["ticket"])
	if failed || !cliTicketPattern.MatchString(ticket) || answer["server"] != f.origin ||
		answer["command"] != "npx thencee login --server "+f.origin+" --ticket "+ticket {
		t.Fatalf("unexpected ticket: %s %v", message, answer)
	}
	grant := object(answer["access"])
	if grant["connectionId"] != connection || grant["clientName"] != "CLI agent" || !flag(grant["write"]) ||
		len(array(grant["projectIds"])) != 2 || !flag(grant["personal"]) || !slices.Equal(stringsOf(grant["kinds"]), []string{"memory", "instructions", "plan"}) {
		t.Fatalf("unexpected ticket access: %v", grant)
	}
	for _, phrase := range []string{"Run this in the terminal where thencee should work: `" + text(answer["command"]) + "`.", "expires at ",
		"(2 projects, Only me items, can save changes)", "Its credential is stored on this machine, in the system keychain where available. Don't save or repeat the ticket."} {
		if !strings.Contains(message, phrase) {
			t.Fatalf("instructions missing %q: %s", phrase, message)
		}
	}
	if f.count(`select count(*) from orka.cli_tickets where ticket_hash=$1 and connection_id=$2 and user_id=$3 and write and label='work laptop'
		and consumed_at is null and expires_at between now()+interval '9 minutes' and now()+interval '10 minutes'`, cliTicketHash(ticket), connection, f.alice) != 1 ||
		f.count("select count(*) from orka.cli_tickets where ticket_hash like 'thencee%'") != 0 {
		t.Fatal("ticket was not stored as a hash")
	}
	readOnly, _, _ := f.tool(access, hostedMCPCLILoginTool, Object{"readOnly": true})
	if flag(field(readOnly["access"], "write")) {
		t.Fatalf("readOnly ticket can write: %v", readOnly)
	}
	for _, invalid := range []Object{{"readOnly": "yes"}, {"label": ""}, {"label": strings.Repeat("a", 65)}, {"server": f.origin}} {
		if _, message, failed := f.tool(access, hostedMCPCLILoginTool, invalid); !failed || !strings.Contains(message, "Invalid tool arguments") {
			t.Fatalf("accepted %v: %s", invalid, message)
		}
	}

	// Five unused tickets per connection, and thirty per account an hour.
	f.ticket(access, nil)
	f.ticket(access, nil)
	f.ticket(access, nil)
	if _, message, failed := f.tool(access, hostedMCPCLILoginTool, nil); !failed || !strings.Contains(message, "5 unused thencee tickets") {
		t.Fatalf("sixth unused ticket: %s", message)
	}
	f.exec("update orka.cli_tickets set expires_at=now() where connection_id=$1", connection)
	f.exec(`insert into orka.cli_tickets(ticket_hash,connection_id,user_id,write,expires_at,consumed_at)
		select md5(random()::text),$1,$2,false,now(),now() from generate_series(1,24)`, connection, f.alice)
	f.ticket(access, nil)
	if _, message, failed := f.tool(access, hostedMCPCLILoginTool, nil); !failed || !strings.Contains(message, "hourly limit") {
		t.Fatalf("ticket over the hourly limit: %s", message)
	}

	// A connection without CLI sign-in has no tool.
	other, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, true)
	refused := f.call(http.MethodPost, hostedMCPPath, other, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
		"params": Object{"name": hostedMCPCLILoginTool, "arguments": Object{}}}, 200)
	if refused["error"] == nil {
		t.Fatalf("connection without CLI sign-in created a ticket: %v", refused)
	}
}

func TestHostedMCPCLIListedWrite(t *testing.T) {
	testCLIListedWrite(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIListedWrite(t *testing.T) {
	testCLIListedWrite(t, newCLIFixture(t, "self-hosted"))
}

// The connections list shows each thencee sign-in's write as its live grant
// has it. The connection's own write fields still say what the assistant can
// save right now, which needs the connection's resource and a destination.
func testCLIListedWrite(t *testing.T, f *cliFixture) {
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, false, true)
	writer, reader := f.signIn(access), text(f.login(f.ticket(access, Object{"readOnly": true}), http.StatusCreated)["credential"])
	check := func(when string, want, granted, allowed bool) {
		t.Helper()
		listed := map[string]any{}
		for _, row := range array(f.call(http.MethodGet, hostedMCPConnectionsPath, f.alice, nil, 200)["items"]) {
			if field(row, "id") == connection && (field(row, "writeGranted") != granted || field(row, "writeAllowed") != allowed ||
				includes(stringsOf(field(row, "dataTypes")), hostedMCPCLIWrites) != granted) {
				t.Fatalf("%s: the connection is listed as %v, want writeGranted %v and writeAllowed %v", when, row, granted, allowed)
			}
			for _, login := range array(field(row, "cliLogins")) {
				listed[text(field(login, "id"))] = field(login, "write")
			}
		}
		for token, write := range map[string]bool{writer: want, reader: false} {
			status := f.alive(token, 200)
			if granted, shown := field(status["grant"], "write"), listed[text(status["credentialId"])]; granted != write || shown != write {
				t.Fatalf("%s: the grant has write %v and the list %v, want %v", when, granted, shown, write)
			}
		}
	}
	check("as consented", true, true, true)
	// thencee's write doesn't depend on the assistant's own access token.
	f.exec("update orka.hosted_mcp_connections set write_access_hash=null where id=$1", connection)
	check("without the assistant's write", true, true, false)
	f.exec("update orka.projects set archived_at=now() where id=$1", f.project)
	check("without an active project", true, false, false)
	f.exec("update orka.projects set archived_at=null where id=$1", f.project)
	f.exec("update orka.hosted_mcp_connections set resource_uri='https://elsewhere.example.test/mcp' where id=$1", connection)
	check("with a resource this server doesn't name", true, false, false)
	f.exec("update orka.hosted_mcp_connections set write_granted=false where id=$1", connection)
	check("without the connection's write", false, false, false)
}

func TestHostedMCPCLIAccountCap(t *testing.T) {
	testCLIAccountCap(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLIAccountCap(t *testing.T) {
	testCLIAccountCap(t, newCLIFixture(t, "self-hosted"))
}

// A revoked connection's sign-ins stop counting toward the account's limit at
// once, rather than when cleanup removes them a day later.
func testCLIAccountCap(t *testing.T, f *cliFixture) {
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	_, other := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	f.exec(`insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,expires_at)
		select gen_random_uuid(),$1,$2,'fixture:'||gen_random_uuid(),false,now()+interval '30 days' from generate_series(1,$3::int)`, other, f.alice, cliAccountLimit)
	ticket := f.ticket(access, nil)
	if refused := f.login(ticket, http.StatusTooManyRequests); refused["code"] != "sign_in_limit" {
		t.Fatalf("at the limit: %v", refused)
	}
	// Both revoke routes set only the connection's revoked_at.
	f.exec("update orka.hosted_mcp_connections set revoked_at=coalesce(revoked_at,now()) where id=$1", other)
	f.login(ticket, http.StatusCreated)
}
