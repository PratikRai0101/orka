package server

import (
	"context"
	"maps"
	"net/http"
	"net/http/httptest"
	"net/url"
	"slices"
	"strings"
	"testing"
)

// /v2/instance names the Hosted MCP server a desktop installs for assistants.
// It is the resource its OAuth metadata names, so an assistant authorizes for
// the URL it was given.
func TestHostedMCPInstanceNamesTheServer(t *testing.T) {
	const origin, standalone = "https://api.example.test", "https://mcp.example.test/mcp"
	get := func(handler http.Handler, target string) Object {
		t.Helper()
		rec := httptest.NewRecorder()
		handler.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, target, nil))
		value, err := decode(rec.Body.Bytes())
		if rec.Code != http.StatusOK || err != nil {
			t.Fatalf("GET %s -> %d: %s", target, rec.Code, rec.Body)
		}
		return object(value)
	}
	for _, mode := range []string{"self-hosted", "cloud"} {
		env := func(values ...string) map[string]string {
			result := map[string]string{"DEPLOYMENT_MODE": mode, "PUBLIC_URL": origin, "ORKA_HOSTED_MCP_REDIRECT_URIS": "https://agent.example.test/callback"}
			if mode == "cloud" {
				result["DASHBOARD_URL"], result["DASHBOARD_PROXY_SECRET"] = "https://app.example.test", strings.Repeat("f", 32)
			}
			for i := 0; i < len(values); i += 2 {
				result[values[i]] = values[i+1]
			}
			return result
		}
		api := func(env map[string]string) *API {
			t.Helper()
			settings, err := SettingsFromEnv(env, false)
			if err != nil {
				t.Fatalf("%s: %v", mode, err)
			}
			return NewAPI(nil, settings, "")
		}
		if off := get(api(env()), origin+"/v2/instance"); off["hostedMcp"] != nil || off["hostedMcpServer"] != nil {
			t.Fatalf("%s: Hosted MCP is off, but the instance names a server: %v", mode, off)
		}
		gateway := []string{"ORKA_HOSTED_MCP_ENABLED", "true", "ORKA_HOSTED_MCP_PUBLIC_URL", standalone, "ORKA_HOSTED_MCP_GATEWAY_KEY", strings.Repeat("6a", 32)}
		for _, tc := range []struct {
			name                 string
			env                  map[string]string
			cliLogin, standalone bool
			thenceePackage       string
		}{
			{name: "on", env: env("ORKA_HOSTED_MCP_ENABLED", "true")},
			{name: "sign-in on", env: env("ORKA_HOSTED_MCP_ENABLED", "true", "ORKA_HOSTED_MCP_CLI_LOGIN", "true"), cliLogin: true},
			{name: "sign-in off", env: env("ORKA_HOSTED_MCP_ENABLED", "true", "ORKA_HOSTED_MCP_CLI_LOGIN", "false")},
			// Clients show thencee commands only for the package the operator
			// named, and only while thencee can sign in.
			{name: "package", env: env("ORKA_HOSTED_MCP_ENABLED", "true", "ORKA_HOSTED_MCP_CLI_LOGIN", "true", "ORKA_THENCEE_PACKAGE", "thencee@^0.2"),
				cliLogin: true, thenceePackage: "thencee@^0.2"},
			{name: "package with sign-in off", env: env("ORKA_HOSTED_MCP_ENABLED", "true", "ORKA_THENCEE_PACKAGE", "thencee@^0.2")},
			// A staged endpoint is named once the operator prefers it, as in Dashboard.
			{name: "staged gateway", env: env(gateway...)},
			{name: "preferred gateway", env: env(append(gateway, "ORKA_HOSTED_MCP_PREFER_STANDALONE", "true", "ORKA_HOSTED_MCP_CLI_LOGIN", "true")...),
				cliLogin: true, standalone: true},
		} {
			instance := get(api(tc.env), origin+"/v2/instance")
			server := object(instance["hostedMcpServer"])
			if number(instance["hostedMcp"]) != 1 || server == nil || server["cliLogin"] != tc.cliLogin || (number(instance["cliLogin"]) == 1) != tc.cliLogin {
				t.Fatalf("%s, %s: %v", mode, tc.name, instance)
			}
			if named, ok := server["thenceePackage"]; ok != (tc.thenceePackage != "") || (ok && named != tc.thenceePackage) {
				t.Fatalf("%s, %s: thenceePackage %v, want %q", mode, tc.name, named, tc.thenceePackage)
			}
			if _, err := ValidateContract("hostedMCPServer", server); err != nil {
				t.Fatalf("%s, %s: the server breaks the contract: %v %v", mode, tc.name, server, err)
			}
			metadata := get(api(tc.env), origin+hostedMCPResourceMetadata)
			if tc.standalone {
				gatewayEnv := maps.Clone(tc.env)
				gatewayEnv["ORKA_HOSTED_MCP_API_ORIGIN"] = origin
				gatewayEnv["ORKA_HOSTED_MCP_UPSTREAM_URL"] = "http://api.internal" + hostedMCPInternalPath
				handler, err := hostedMCPGateway(gatewayEnv)
				if err != nil {
					t.Fatal(err)
				}
				metadata = get(handler, "https://mcp.example.test"+hostedMCPStandaloneMetadata)
			}
			if text(server["url"]) == "" || server["url"] != metadata["resource"] {
				t.Fatalf("%s, %s: the instance names %v, but the metadata names %v", mode, tc.name, server["url"], metadata["resource"])
			}
		}
	}
}

func TestHostedMCPDesktopReadsItsConnections(t *testing.T) {
	testDesktopReadsConnections(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPDesktopReadsItsConnections(t *testing.T) {
	testDesktopReadsConnections(t, newCLIFixture(t, "self-hosted"))
}

// A desktop session reads its own account's connections, as the Dashboard
// does, and changes nothing.
func testDesktopReadsConnections(t *testing.T, f *cliFixture) {
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	credential := f.signIn(access)
	credentialID := text(f.alive(credential, 200)["credentialId"])
	_, sessions := f.connect(f.alice, []string{"sessions"}, []string{f.project, f.otherProject}, true, false)
	_, bobs := f.connect(f.bob, []string{"context"}, []string{f.otherProject}, false, false)

	list := func(token string) (Object, []string) {
		t.Helper()
		result := f.call(http.MethodGet, hostedMCPConnectionsPath, token, nil, 200)
		for _, contract := range []string{"hostedMCPConnectionList", "cliConnectionList"} {
			if _, err := ValidateContract(contract, result); err != nil {
				t.Fatalf("the connections list breaks %s: %v %v", contract, result, err)
			}
		}
		ids := []string{}
		for _, row := range array(result["items"]) {
			ids = append(ids, text(field(row, "id")))
			// The contract takes fields a later server adds, so each sign-in's
			// fields are checked here: nothing else may reach the desktop.
			for _, login := range array(field(row, "cliLogins")) {
				if keys := slices.Sorted(maps.Keys(object(login))); !slices.Equal(keys, []string{"createdAt", "expiresAt", "id", "label", "lastUsedAt", "platform", "write"}) {
					t.Fatalf("a sign-in is listed with %v", keys)
				}
			}
		}
		slices.Sort(ids)
		return result, ids
	}
	alices, ids := list(f.alice)
	if !slices.ContainsFunc(array(alices["items"]), func(row any) bool {
		return field(row, "id") == connection && len(array(field(row, "cliLogins"))) == 1
	}) {
		t.Fatalf("Alice's sign-in isn't listed: %v", alices)
	}
	want := []string{connection, sessions}
	slices.Sort(want)
	if !slices.Equal(ids, want) {
		t.Fatalf("Alice's desktop lists %v, want only her own %v", ids, want)
	}
	if _, ids := list(f.bob); !slices.Equal(ids, []string{bobs}) {
		t.Fatalf("Bob's desktop lists %v, want only %s", ids, bobs)
	}
	callback, err := url.Parse(f.callback)
	if err != nil {
		t.Fatal(err)
	}
	for _, row := range array(alices["items"]) {
		// The contract leaves redirectHost optional, so check it by name.
		if field(row, "redirectHost") != callback.Host {
			t.Fatalf("a connection lost its callback host: %v", row)
		}
		if logins := array(field(row, "cliLogins")); field(row, "id") == connection && (len(logins) != 1 || field(logins[0], "id") != credentialID) {
			t.Fatalf("the connection's thencee sign-in is missing: %v", row)
		}
	}
	if alices["serverUrl"] != field(f.call(http.MethodGet, "/v2/instance", "", nil, 200)["hostedMcpServer"], "url") {
		t.Fatalf("the list and the instance name different servers: %v", alices["serverUrl"])
	}
	if f.api.Settings.dashboardBridgeEnabled() {
		if bridged := f.call(http.MethodGet, dashboardBridgePrefix+hostedMCPConnectionsPath, f.alice, nil, 200); string(jsonBytes(bridged)) != string(jsonBytes(alices)) {
			t.Fatalf("the desktop and the Dashboard get different lists:\n%v\n%v", alices, bridged)
		}
	}
	// No credential, hash or callback URL reaches the desktop, by value or by name.
	body := string(jsonBytes(alices))
	secrets := []string{access, credential, "redirect_uri", "registration_hash"}
	for _, query := range []string{"select access_hash from orka.hosted_mcp_connections where user_id=$1", "select refresh_hash from orka.hosted_mcp_connections where user_id=$1",
		"select token_hash from orka.cli_credentials where user_id=$1", "select redirect_uri from orka.hosted_mcp_connections where user_id=$1",
		"select d.registration_hash from orka.hosted_mcp_clients d join orka.hosted_mcp_connections c on c.client_id=d.id where c.user_id=$1"} {
		rows, err := f.store.Pool.Query(t.Context(), query, f.alice)
		if err != nil {
			t.Fatal(err)
		}
		found := len(secrets)
		for rows.Next() {
			var hash string
			if err := rows.Scan(&hash); err != nil {
				t.Fatal(err)
			}
			secrets = append(secrets, hash)
		}
		rows.Close()
		// A query that reads nothing would check nothing.
		if err := rows.Err(); err != nil || len(secrets) == found {
			t.Fatalf("%s found no value to look for: %v", query, err)
		}
	}
	for _, secret := range secrets {
		if strings.Contains(body, secret) {
			t.Fatalf("the list carries %q: %s", secret, body)
		}
	}

	// thencee stays outside the route list.
	expectCLIError(t, f.call(http.MethodGet, hostedMCPConnectionsPath, credential, nil, 403), "routeUnavailable")

	// Every change and consent stay with the Dashboard.
	for _, action := range []Object{{"id": connection, "action": "revoke"}, {"id": credentialID, "action": "revoke_cli_login"},
		{"id": f.project, "action": "set_project_access", "enabled": false}} {
		f.call(http.MethodPost, hostedMCPConnectionsPath, f.alice, action, 404)
	}
	for _, method := range []string{http.MethodPut, http.MethodPatch, http.MethodDelete} {
		f.call(method, hostedMCPConnectionsPath, f.alice, nil, 404)
	}
	f.call(http.MethodGet, hostedMCPAuthorizationPath+"?transaction="+strings.Repeat("a", 64), f.alice, nil, 404)
	f.call(http.MethodPost, hostedMCPAuthorizationPath, f.alice, Object{"transaction": strings.Repeat("a", 64), "decision": "deny"}, 404)
	f.alive(credential, 200)
	if f.count("select count(*) from orka.hosted_mcp_connections where id=$1 and revoked_at is null", connection) != 1 ||
		f.count("select count(*) from orka.hosted_mcp_project_access where project_id=$1 and enabled", f.project) != 1 {
		t.Fatal("a desktop changed a connection or a project's team access")
	}

	// Without Hosted MCP there is no list to read.
	config := f.api.Settings.hostedMCP
	f.api.Settings.hostedMCP = nil
	f.call(http.MethodGet, hostedMCPConnectionsPath, f.alice, nil, 404)
	f.api.Settings.hostedMCP = config
}

// The self-hosted connections page names the server /v2/instance names.
func TestSelfHostedMCPConnectionsPageNamesTheServer(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	f.api.selfHostedSignIn = func(_ context.Context, email, _ string) (string, string, error) { return f.alice, email, nil }
	signIn := f.request(http.MethodPost, hostedMCPManagePath, map[string]string{"Content-Type": "application/x-www-form-urlencoded", "Origin": f.origin},
		url.Values{"action": {"signin"}, "email": {"alice@self.test"}, "password": {"secret"}}.Encode())
	if signIn.Code != http.StatusSeeOther {
		t.Fatalf("connections sign-in -> %d", signIn.Code)
	}
	headers := map[string]string{"Origin": f.origin}
	for _, cookie := range signIn.Result().Cookies() {
		headers["Cookie"] = cookie.Name + "=" + cookie.Value
	}
	config := f.api.Settings.hostedMCP
	config.standaloneURL = "https://mcp.example.test/mcp"
	for _, preferred := range []bool{false, true} {
		config.preferStandalone = preferred
		server := text(field(f.call(http.MethodGet, "/v2/instance", "", nil, 200)["hostedMcpServer"], "url"))
		if page := f.request(http.MethodGet, hostedMCPManagePath, headers, "").Body.String(); !strings.Contains(page, "Server URL: <code>"+server+"</code>") {
			t.Fatalf("preferring the gateway %v: the instance names %s, but the page says %s", preferred, server, page)
		}
	}
}
