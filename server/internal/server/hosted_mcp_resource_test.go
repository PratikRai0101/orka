package server

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"net/http/httptest"
	"net/url"
	"os"
	"strings"
	"testing"
)

func TestHostedMCPOAuthResourceBinding(t *testing.T) {
	t.Run("allowlisted client", func(t *testing.T) { testHostedMCPOAuthResourceBinding(t, false) })
	t.Run("self-registered Cursor client", func(t *testing.T) { testHostedMCPOAuthResourceBinding(t, true) })
}

func testHostedMCPOAuthResourceBinding(t *testing.T, openRegistration bool) {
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

	const origin = "https://api.example.test"
	const dashboard = "https://app.example.test"
	const trustedCallback = "https://agent.example.test/callback"
	const cursorCallback = "http://localhost:8787/callback"
	const cursorWebCallback = "https://www.cursor.com/agents/mcp/oauth/callback"
	const cursorLegacyCallback = "cursor://anysphere.cursor-mcp/oauth/callback"
	const standaloneHost = "mcp.example.test"
	const standalone = "https://" + standaloneHost + hostedMCPStandalonePath
	const legacy = origin + hostedMCPPath
	const consentPath = dashboardBridgePrefix + hostedMCPAuthorizationPath
	const connectionsPath = dashboardBridgePrefix + hostedMCPConnectionsPath
	user := newID()
	settings := AuthSettings{Mode: "cloud", PublicURL: origin, DashboardURL: dashboard, dashboardKey: strings.Repeat("f", 32)}
	openMode := "false"
	callback := trustedCallback
	redirects := []string{callback}
	if openRegistration {
		openMode = "true"
		callback = cursorCallback
		redirects = []string{cursorLegacyCallback, cursorWebCallback, cursorCallback}
	}
	settings.hostedMCP, err = loadHostedMCPSettings("true", openMode, trustedCallback, "", settings)
	if err != nil {
		t.Fatal(err)
	}
	settings.hostedMCP.standaloneURL = standalone
	settings.hostedMCP.gatewayKey = strings.Repeat("ab", 32)
	api := NewAPI(store, settings, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) {
		if token == user {
			return user, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}
	call := func(method, path, contentType, body, bearer string, status int) (*httptest.ResponseRecorder, Object) {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, origin+path, strings.NewReader(body))
		if contentType != "" {
			req.Header.Set("Content-Type", contentType)
		}
		if bearer != "" {
			req.Header.Set("Authorization", "Bearer "+bearer)
		}
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			req.Header.Set("X-Orka-Dashboard-Key", settings.dashboardKey)
		}
		if path == hostedMCPInternalPath {
			req.Host = standaloneHost
			req.Header.Set(hostedMCPGatewayHeader, settings.hostedMCP.gatewayKey)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != status {
			t.Fatalf("%s %s: status %d, want %d: %s", method, req.URL.Path, rec.Code, status, rec.Body)
		}
		if rec.Body.Len() == 0 || status == 303 {
			return rec, nil
		}
		result, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return rec, object(result)
	}
	post := func(path, bearer string, in Object, status int) Object {
		t.Helper()
		_, out := call("POST", path, "application/json", string(jsonBytes(in)), bearer, status)
		return out
	}
	postForm := func(route string, form url.Values, status int) Object {
		t.Helper()
		_, out := call("POST", hostedMCPOAuthPrefix+route, "application/x-www-form-urlencoded", form.Encode(), "", status)
		return out
	}
	rejected := post(hostedMCPOAuthPrefix+"register", "", Object{
		"redirect_uris": []string{cursorLegacyCallback, "http://outside.example.test/callback"},
	}, 400)
	if rejected["error"] != "invalid_redirect_uri" {
		t.Fatalf("unexpected registration error: %v", rejected)
	}
	clientName := "Resource test " + newID()
	registered := post(hostedMCPOAuthPrefix+"register", "", Object{
		"client_name": clientName, "redirect_uris": redirects,
	}, 201)
	client := text(registered["client_id"])
	if openRegistration && strings.Join(stringsOf(registered["redirect_uris"]), ",") != cursorWebCallback+","+cursorCallback {
		t.Fatalf("registration should return only HTTPS and loopback callbacks: %v", registered)
	}
	t.Cleanup(func() {
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.private_cloud_items where owner_id=$1", user); err != nil {
			t.Error(err)
		}
		for _, query := range []string{"delete from orka.hosted_mcp_connections where client_id=$1", "delete from orka.hosted_mcp_clients where id=$1"} {
			if _, err := store.Pool.Exec(context.Background(), query, client); err != nil {
				t.Error(err)
			}
		}
	})
	privateItem := newID()
	post(privateCloudItemsPath, user, Object{
		"id": privateItem, "kind": "memory", "title": "Endpoint audience fixture", "content": Object{"text": "Private fixture contents"},
	}, 200)
	verifier := strings.Repeat("a", 43)
	challenge := sha256.Sum256([]byte(verifier))
	params := url.Values{
		"client_id": {client}, "redirect_uri": {callback}, "response_type": {"code"}, "state": {"state"},
		"code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(challenge[:])},
	}
	params["resource"] = []string{legacy, standalone}
	call("GET", hostedMCPOAuthPrefix+"authorize?"+params.Encode(), "", "", "", 400)
	params.Set("resource", standalone)
	for _, unmatched := range []string{cursorLegacyCallback, callback + "/different"} {
		params.Set("redirect_uri", unmatched)
		failed, _ := call("GET", hostedMCPOAuthPrefix+"authorize?"+params.Encode(), "", "", "", 400)
		if failed.Header().Get("Location") != "" {
			t.Fatal("a mismatched callback must not redirect the browser")
		}
	}
	params.Set("redirect_uri", callback)
	start := func(resource string) string {
		t.Helper()
		params.Set("resource", resource)
		rec, _ := call("GET", hostedMCPOAuthPrefix+"authorize?"+params.Encode(), "", "", "", 303)
		approval, err := url.Parse(rec.Header().Get("Location"))
		if err != nil || !validDigest(approval.Query().Get("transaction")) {
			t.Fatal("invalid consent redirect")
		}
		return approval.Query().Get("transaction")
	}
	approve := func(tx, expected string) string {
		t.Helper()
		_, preview := call("GET", consentPath+"?transaction="+tx, "", "", user, 200)
		if preview["resource"] != expected {
			t.Fatalf("consent resource = %v, want %s", preview["resource"], expected)
		}
		expectedName := clientName
		if openRegistration {
			expectedName = "Unverified client · " + clientName
		}
		callbackURL, _ := url.Parse(callback)
		if preview["clientName"] != expectedName || preview["redirectHost"] != callbackURL.Host {
			t.Fatalf("consent should identify the client and callback host: %v", preview)
		}
		response := post(consentPath, user, Object{"transaction": tx, "decision": "approve", "projectIds": []string{}, "personalCloud": true, "dataTypes": []string{"context"}}, 200)
		redirect, err := url.Parse(text(response["redirectUrl"]))
		if err != nil || redirect.Query().Get("iss") != origin+hostedMCPIssuerPath || !validDigest(redirect.Query().Get("code")) {
			t.Fatal("invalid client redirect")
		}
		return redirect.Query().Get("code")
	}
	if openRegistration {
		denied := start(standalone)
		response := post(consentPath, user, Object{"transaction": denied, "decision": "deny"}, 200)
		if response["redirectUrl"] != dashboard+"/connections" {
			t.Fatalf("denial should keep the user on Orka: %v", response)
		}
		call("GET", consentPath+"?transaction="+denied, "", "", user, 404)
	}
	startLegacy := start(legacy)
	if _, err := store.Pool.Exec(t.Context(), "update orka.hosted_mcp_authorizations set resource_uri=null where transaction_hash=$1", tokenHash(startLegacy)); err != nil {
		t.Fatal(err)
	}
	grant := url.Values{"grant_type": {"authorization_code"}, "client_id": {client}, "code_verifier": {verifier}, "redirect_uri": {callback}}
	grant.Set("code", approve(startLegacy, legacy))
	grant.Set("resource", standalone)
	postForm("token", grant, 400)
	grant.Set("resource", legacy)
	legacyTokens := postForm("token", grant, 200)
	legacyAccess := text(legacyTokens["access_token"])
	if _, err := store.Pool.Exec(t.Context(), "update orka.hosted_mcp_connections set resource_uri=null where access_hash=$1", tokenHash(legacyAccess)); err != nil {
		t.Fatal(err)
	}
	post(hostedMCPPath, legacyAccess, Object{"jsonrpc": "2.0", "id": 1, "method": "ping"}, 200)

	startStandalone := start(standalone)
	var previousBinaryMatches bool
	if err := store.Pool.QueryRow(t.Context(), "select exists(select 1 from orka.hosted_mcp_authorizations where transaction_hash=$1)", tokenHash(startStandalone)).Scan(&previousBinaryMatches); err != nil || previousBinaryMatches {
		t.Fatalf("legacy consent lookup should miss the standalone transaction: %v / %t", err, previousBinaryMatches)
	}
	code := approve(startStandalone, standalone)
	if err := store.Pool.QueryRow(t.Context(), "select exists(select 1 from orka.hosted_mcp_authorizations where code_hash=$1)", tokenHash(code)).Scan(&previousBinaryMatches); err != nil || previousBinaryMatches {
		t.Fatalf("legacy code lookup should miss the standalone authorization: %v / %t", err, previousBinaryMatches)
	}
	grant.Set("code", code)
	postForm("token", grant, 400)
	grant.Set("resource", standalone)
	if openRegistration {
		grant.Set("redirect_uri", cursorWebCallback)
		postForm("token", grant, 400)
		grant.Set("redirect_uri", callback)
	}
	standaloneTokens := postForm("token", grant, 200)
	standaloneAccess := text(standaloneTokens["access_token"])
	if err := store.Pool.QueryRow(t.Context(), "select exists(select 1 from orka.hosted_mcp_connections where access_hash=$1 or refresh_hash=$2)", tokenHash(standaloneAccess), tokenHash(text(standaloneTokens["refresh_token"]))).Scan(&previousBinaryMatches); err != nil || previousBinaryMatches {
		t.Fatalf("legacy token lookup should miss standalone credentials: %v / %t", err, previousBinaryMatches)
	}
	post(hostedMCPPath, standaloneAccess, Object{"jsonrpc": "2.0", "id": 1, "method": "ping"}, 401)
	read := Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": Object{
		"name": "list_private_items", "arguments": Object{"kind": "memory"},
	}}
	post(hostedMCPInternalPath, legacyAccess, read, 401)
	standaloneRead := post(hostedMCPInternalPath, standaloneAccess, read, 200)
	items := array(field(field(standaloneRead["result"], "structuredContent"), "items"))
	if len(items) != 1 || field(items[0], "id") != privateItem {
		t.Fatalf("the standalone grant should read the permitted fixture: %v", standaloneRead)
	}
	refresh := url.Values{"grant_type": {"refresh_token"}, "client_id": {client}, "refresh_token": {text(standaloneTokens["refresh_token"])}, "resource": {legacy}}
	postForm("token", refresh, 400)
	refresh.Set("resource", standalone)
	rotated := postForm("token", refresh, 200)
	refresh.Set("resource", legacy)
	postForm("token", refresh, 400)
	refresh.Set("resource", standalone)
	otherClient := text(post(hostedMCPOAuthPrefix+"register", "", Object{
		"client_name": "Other " + clientName, "redirect_uris": redirects,
	}, 201)["client_id"])
	if otherClient == "" || otherClient == client {
		t.Fatal("expected a distinct second OAuth client")
	}
	t.Cleanup(func() {
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.hosted_mcp_clients where id=$1", otherClient); err != nil {
			t.Error(err)
		}
	})
	refresh.Set("client_id", otherClient)
	if retry := postForm("token", refresh, 400); retry["error"] != "invalid_grant" {
		t.Fatalf("refresh retry from another client returned %v", retry["error"])
	}
	refresh.Set("client_id", client)
	if _, err := store.Pool.Exec(t.Context(), "update orka.hosted_mcp_connections set access_expires_at=access_expires_at-interval '5 seconds' where refresh_hash=$1",
		hostedMCPCredentialHash(text(rotated["refresh_token"]), true)); err != nil {
		t.Fatal(err)
	}
	retried := postForm("token", refresh, 200)
	if retried["access_token"] != rotated["access_token"] || retried["refresh_token"] != rotated["refresh_token"] ||
		retried["scope"] != rotated["scope"] || number(retried["expires_in"]) >= number(rotated["expires_in"]) {
		t.Fatal("refresh retry changed the issued credentials, scope, or expiry")
	}
	refresh.Set("refresh_token", text(rotated["refresh_token"]))
	body := refresh.Encode()
	startRefresh := make(chan struct{})
	responses := make(chan *httptest.ResponseRecorder, 2)
	for _, instance := range []*API{api, NewAPI(store, settings, "")} {
		go func() {
			req := httptest.NewRequestWithContext(t.Context(), "POST", origin+hostedMCPOAuthPrefix+"token", strings.NewReader(body))
			req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
			rec := httptest.NewRecorder()
			<-startRefresh
			instance.ServeHTTP(rec, req)
			responses <- rec
		}()
	}
	close(startRefresh)
	var pair Object
	for range cap(responses) {
		rec := <-responses
		result, err := decode(rec.Body.Bytes())
		tokens := object(result)
		if rec.Code != 200 || err != nil || tokens["refresh_token"] == rotated["refresh_token"] || text(tokens["access_token"]) == "" {
			t.Fatal("concurrent request did not receive a new token pair")
		}
		if pair != nil && (tokens["access_token"] != pair["access_token"] || tokens["refresh_token"] != pair["refresh_token"]) {
			t.Fatal("server instances disagreed on the token pair for the same refresh")
		}
		pair = tokens
	}
	rotated = pair

	_, list := call("GET", connectionsPath, "", "", user, 200)
	if list["serverUrl"] != legacy || len(array(list["items"])) != 2 {
		t.Fatal("staging should list both connections and keep the legacy default")
	}
	api.Settings.hostedMCP.preferStandalone = true
	_, list = call("GET", connectionsPath, "", "", user, 200)
	if list["serverUrl"] != standalone {
		t.Fatal("cutover should advertise the standalone URL")
	}
	if openRegistration {
		api.Settings.hostedMCP.openRegistration = false
		post(hostedMCPInternalPath, text(rotated["access_token"]), read, 401)
		refresh.Set("refresh_token", text(rotated["refresh_token"]))
		postForm("token", refresh, 400)
		api.Settings.hostedMCP.openRegistration = true
		post(hostedMCPInternalPath, text(rotated["access_token"]), read, 200)
	}
	postForm("revoke", url.Values{"client_id": {client}, "token": {text(standaloneTokens["refresh_token"])}}, 200)
	refresh.Set("refresh_token", text(rotated["refresh_token"]))
	postForm("token", refresh, 400)
	post(hostedMCPInternalPath, text(rotated["access_token"]), read, 401)
	refresh.Set("resource", legacy)
	refresh.Set("refresh_token", text(legacyTokens["refresh_token"]))
	legacyRotated := postForm("token", refresh, 200)
	post(hostedMCPPath, text(legacyRotated["access_token"]), read, 200)
	if _, err := store.Pool.Exec(t.Context(), "update orka.hosted_mcp_connections set refresh_retry_until=now()-interval '1 second' where refresh_hash=$1",
		hostedMCPCredentialHash(text(legacyRotated["refresh_token"]), false)); err != nil {
		t.Fatal(err)
	}
	if replay := postForm("token", refresh, 400); replay["error"] != "invalid_grant" {
		t.Fatalf("expired refresh retry returned %v", replay["error"])
	}
	post(hostedMCPPath, text(legacyRotated["access_token"]), read, 401)

	grant.Set("resource", legacy)
	grant.Set("code", approve(start(legacy), legacy))
	older := postForm("token", grant, 200)
	refresh.Set("refresh_token", text(older["refresh_token"]))
	first := postForm("token", refresh, 200)
	refresh.Set("refresh_token", text(first["refresh_token"]))
	latest := postForm("token", refresh, 200)
	refresh.Set("refresh_token", text(older["refresh_token"]))
	if replay := postForm("token", refresh, 400); replay["error"] != "invalid_grant" {
		t.Fatalf("a token older than the previous refresh token returned %v", replay["error"])
	}
	post(hostedMCPPath, text(latest["access_token"]), read, 401)
}
