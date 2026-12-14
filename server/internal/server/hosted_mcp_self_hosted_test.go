package server

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"regexp"
	"slices"
	"strings"
	"sync"
	"testing"
)

func TestSelfHostedMCPConsentAndRevocationFlow(t *testing.T) {
	// Self-hosted still requires PUBLIC_URL.
	if _, err := loadHostedMCPSettings("true", "", "https://agent.example.test/callback", "", AuthSettings{Mode: "self-hosted"}); err == nil {
		t.Fatal("self-hosted enabled without PUBLIC_URL")
	}
	if _, err := loadHostedMCPSettings("true", "", "https://agent.example.test/callback", "", AuthSettings{Mode: "self-hosted", PublicURL: "https://sync.example.test"}); err != nil {
		t.Fatalf("self-hosted with PUBLIC_URL failed: %v", err)
	}

	if _, err := loadHostedMCPSettings("true", "true", "", "", AuthSettings{Mode: "self-hosted", PublicURL: "https://sync.example.test"}); err == nil {
		t.Fatal("self-hosted enabled open registration without a Dashboard")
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

	alice, project := newID(), newID()
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.projects(id,name,created_by) values($1,'Self-Hosted Pilot',$2)", project, alice); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.members values($1,$2,'owner')", project, alice); err != nil {
		t.Fatal(err)
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.cloud_session_preferences(owner_id,private_mcp_read) values($1,false)", alice); err != nil {
		t.Fatal(err)
	}

	origin, callback := "https://sync.example.test", "https://agent.example.test/callback"
	settings := AuthSettings{Mode: "self-hosted", Password: true, PublicURL: origin}
	settings.hostedMCP, err = loadHostedMCPSettings("true", "", callback, "", settings)
	if err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, settings, "")
	api.selfHostedSignIn = func(_ context.Context, email, password string) (string, string, error) {
		if email == "alice@self.test" && password == "secret-pass" {
			return alice, email, nil
		}
		return "", "", &HTTPError{Status: 401, Message: "Invalid email or password"}
	}

	// Managed cloud must not expose self-hosted consent/manage routes.
	cloudSettings := AuthSettings{Mode: "cloud", PublicURL: origin, DashboardURL: "https://dash.example.test", dashboardKey: strings.Repeat("f", 32)}
	cloudSettings.hostedMCP, err = loadHostedMCPSettings("true", "", callback, "", cloudSettings)
	if err != nil {
		t.Fatal(err)
	}
	cloudAPI := NewAPI(store, cloudSettings, "")
	for _, route := range []string{hostedMCPConsentPath, hostedMCPManagePath} {
		rec := httptest.NewRecorder()
		cloudAPI.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, origin+route, nil))
		if rec.Code != 404 {
			t.Fatalf("managed cloud exposed %s -> %d", route, rec.Code)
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

	// 1. Register client via DCR.
	regReq := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPOAuthPrefix+"register", strings.NewReader(string(jsonBytes(Object{
		"client_name": "SelfHosted Bot " + newID(), "redirect_uris": []string{callback}, "token_endpoint_auth_method": "none",
	}))))
	regReq.Header.Set("Content-Type", "application/json")
	regRec := httptest.NewRecorder()
	api.ServeHTTP(regRec, regReq)
	if regRec.Code != 201 {
		t.Fatalf("register -> %d: %s", regRec.Code, regRec.Body)
	}
	regBody, _ := decode(regRec.Body.Bytes())
	clientID = text(field(regBody, "client_id"))
	if field(regBody, "scope") != hostedMCPScopeFor(true) {
		t.Fatalf("registration without a scope should advertise read and write: %v", regBody)
	}

	// 2. Authorize redirects to built-in /hosted-mcp/consent.
	verifier := strings.Repeat("s", 43)
	sum := sha256.Sum256([]byte(verifier))
	challenge := base64.RawURLEncoding.EncodeToString(sum[:])
	authQuery := url.Values{
		"client_id": {clientID}, "redirect_uri": {callback}, "response_type": {"code"},
		"resource": {origin + hostedMCPPath}, "state": {"oss-state"},
		"code_challenge_method": {"S256"}, "code_challenge": {challenge},
	}
	for _, invalidScope := range []string{"scope=orka.read%", "scope=orka.read%&scope=orka.write"} {
		req := httptest.NewRequestWithContext(t.Context(), http.MethodGet, origin+hostedMCPOAuthPrefix+"authorize?"+authQuery.Encode()+"&"+invalidScope, nil)
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		result, _ := decode(rec.Body.Bytes())
		if rec.Code != 400 || field(result, "error") != "invalid_request" || rec.Header().Get("Location") != "" {
			t.Fatalf("authorization accepted malformed scope parameters: %d %s", rec.Code, rec.Body)
		}
	}
	authorize := func() *url.URL {
		t.Helper()
		authRec := httptest.NewRecorder()
		api.ServeHTTP(authRec, httptest.NewRequestWithContext(t.Context(), http.MethodGet, origin+hostedMCPOAuthPrefix+"authorize?"+authQuery.Encode(), nil))
		if authRec.Code != 303 {
			t.Fatalf("authorize -> %d: %s", authRec.Code, authRec.Body)
		}
		consentURL, _ := url.Parse(authRec.Header().Get("Location"))
		if consentURL.Path != hostedMCPConsentPath {
			t.Fatalf("expected redirect to %s, got %s", hostedMCPConsentPath, consentURL)
		}
		return consentURL
	}
	consentURL := authorize()
	tx := consentURL.Query().Get("transaction")

	// 2b. Initial GET /hosted-mcp/consent sets browser-compatible Referrer-Policy and callback form-action CSP.
	initConsentRec := httptest.NewRecorder()
	api.ServeHTTP(initConsentRec, httptest.NewRequestWithContext(t.Context(), http.MethodGet, origin+hostedMCPConsentPath+"?transaction="+tx, nil))
	if initConsentRec.Code != 200 {
		t.Fatalf("initial consent GET -> %d: %s", initConsentRec.Code, initConsentRec.Body)
	}
	if got := initConsentRec.Header().Get("Referrer-Policy"); got != "strict-origin" {
		t.Fatalf("consent Referrer-Policy = %q, want strict-origin", got)
	}
	if csp := initConsentRec.Header().Get("Content-Security-Policy"); !strings.Contains(csp, "form-action 'self' https://agent.example.test;") || !strings.Contains(csp, "base-uri 'none'") || strings.Contains(csp, "img-src") {
		t.Fatalf("consent CSP missing callback form-action: %q", csp)
	}

	// 3. Sign in via POST /hosted-mcp/consent with browser Origin header.
	signInForm := url.Values{"transaction": {tx}, "action": {"signin"}, "email": {"alice@self.test"}, "password": {"secret-pass"}}
	signInReq := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPConsentPath, strings.NewReader(signInForm.Encode()))
	signInReq.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	signInReq.Header.Set("Origin", origin)
	signInRec := httptest.NewRecorder()
	api.ServeHTTP(signInRec, signInReq)
	if signInRec.Code != 303 {
		t.Fatalf("signin -> %d: %s", signInRec.Code, signInRec.Body)
	}
	cookies := signInRec.Result().Cookies()
	if len(cookies) == 0 {
		t.Fatal("missing consent cookie after sign-in")
	}

	// 4. Only me access is paused and the project owner has not enabled team access.
	getConsentReq := httptest.NewRequestWithContext(t.Context(), http.MethodGet, origin+hostedMCPConsentPath+"?transaction="+tx, nil)
	for _, c := range cookies {
		getConsentReq.AddCookie(c)
	}
	getConsentRec := httptest.NewRecorder()
	api.ServeHTTP(getConsentRec, getConsentReq)
	if body := getConsentRec.Body.String(); !strings.Contains(body, "No destinations are available") || !strings.Contains(body, `class="primary" disabled`) || strings.Contains(body, "Self-Hosted Pilot") {
		t.Fatalf("consent should have no eligible destinations: %s", body)
	}

	manage := func(method string, form url.Values, cookies []*http.Cookie) *httptest.ResponseRecorder {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), method, origin+hostedMCPManagePath, strings.NewReader(form.Encode()))
		req.Header.Set("Origin", origin)
		if method == http.MethodPost {
			req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		}
		for _, cookie := range cookies {
			req.AddCookie(cookie)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		return rec
	}
	managementSignIn := manage(http.MethodPost, url.Values{"action": {"signin"}, "email": {"alice@self.test"}, "password": {"secret-pass"}}, nil)
	if managementSignIn.Code != 303 {
		t.Fatalf("connections sign-in -> %d: %s", managementSignIn.Code, managementSignIn.Body)
	}
	mCookies := managementSignIn.Result().Cookies()
	changeProject := func(action string) {
		t.Helper()
		rec := manage(http.MethodGet, nil, mCookies)
		proof := regexp.MustCompile(`name="projectProof" value="([^"]+)"`).FindStringSubmatch(rec.Body.String())
		if len(proof) != 2 || !strings.Contains(rec.Body.String(), `value="`+action+`"`) {
			t.Fatalf("missing team action %s: %s", action, rec.Body)
		}
		rec = manage(http.MethodPost, url.Values{"action": {action}, "project": {project}, "projectProof": {proof[1]}}, mCookies)
		if rec.Code != 303 {
			t.Fatalf("team action %s -> %d: %s", action, rec.Code, rec.Body)
		}
	}
	changeProject("enable_project")
	getConsentRec = httptest.NewRecorder()
	api.ServeHTTP(getConsentRec, getConsentReq)
	if getConsentRec.Code != 200 || !strings.Contains(getConsentRec.Body.String(), "Self-Hosted Pilot") {
		t.Fatalf("consent page did not list owner project: %d %s", getConsentRec.Code, getConsentRec.Body)
	}
	proofMatch := regexp.MustCompile(`name="proof" value="([^"]+)"`).FindStringSubmatch(getConsentRec.Body.String())
	if len(proofMatch) != 2 {
		t.Fatalf("missing proof field in consent HTML")
	}

	consent := getConsentRec.Body.String()
	if !strings.Contains(consent, `popover="auto"`) || !strings.Contains(consent, `data-client="plug"`) ||
		!strings.Contains(consent, `name="dataType" value="session_tools">`) || !strings.Contains(consent, `name="dataType" value="propose_updates">`) ||
		strings.Contains(consent, `value="write_private_items"`) {
		t.Fatalf("expected optional session tool details and self-hosted write permissions under Advanced: %s", consent)
	}

	if csp := getConsentRec.Header().Get("Content-Security-Policy"); !strings.Contains(csp, "img-src data:;") ||
		strings.Contains(csp, "script-src") || strings.Contains(consent, "<script") {
		t.Fatalf("expected embedded consent art with scripts blocked: %s", csp)
	}

	// Submit the default controls as the browser would, without opening Advanced.
	approveForm := url.Values{"transaction": {tx}, "proof": {proofMatch[1]}, "action": {"approve"}}
	for name, selected := range selfHostedMCPCheckedOptions(consent) {
		approveForm[name] = selected
	}
	wantTypes := []string{"context", "sessions", "skills", hostedMCPInboxType, hostedMCPInboxManage}
	if !slices.Equal(approveForm["dataType"], wantTypes) || !slices.Equal(approveForm["projectId"], []string{project}) || approveForm.Has("personalCloud") {
		t.Fatalf("wrong default grant selection: %v", selfHostedMCPCheckedOptions(consent))
	}
	postConsent := func(form url.Values, consentCookies []*http.Cookie) *httptest.ResponseRecorder {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPConsentPath, strings.NewReader(form.Encode()))
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		req.Header.Set("Origin", origin)
		for _, cookie := range consentCookies {
			req.AddCookie(cookie)
		}
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		return rec
	}

	// A validation error must keep a narrowed permission selection.
	retry := postConsent(url.Values{
		"transaction": {tx}, "proof": {proofMatch[1]}, "action": {"approve"}, "dataType": {"context"},
	}, cookies)
	retryHTML := retry.Body.String()
	retryOptions := selfHostedMCPCheckedOptions(retryHTML)
	if retry.Code != 200 || !strings.Contains(retryHTML, "Review your selection in Advanced permissions") ||
		!slices.Equal(retryOptions["dataType"], []string{"context"}) || len(retryOptions["projectId"]) != 0 {
		t.Fatalf("validation error widened the submitted choices: %d %v", retry.Code, retryOptions)
	}
	// A thencee sign-in needs a kind it can read. Sessions alone don't count,
	// because the CLI reads a session only with its tool records.
	api.Settings.hostedMCP.cliLogin = true
	retry = postConsent(url.Values{
		"transaction": {tx}, "proof": {proofMatch[1]}, "action": {"approve"}, "projectId": {project}, "dataType": {"sessions", hostedMCPCLILogin},
	}, cookies)
	if retry.Code != 200 || !strings.Contains(retry.Body.String(), "To sign in the thencee CLI, also choose memories, skills, or sessions with their tool calls.") {
		t.Fatalf("a sign-in that reads nothing was not refused: %d %s", retry.Code, retry.Body)
	}
	api.Settings.hostedMCP.cliLogin = false

	// Signing in to a second OAuth transaction replaces the browser consent cookie.
	otherCookie := &http.Cookie{
		Name:  selfHostedConsentCookie,
		Value: api.signSelfHostedToken("consent:"+newID(), alice+"\talice@self.test"),
	}
	reauth := postConsent(url.Values{
		"transaction": {tx}, "proof": {proofMatch[1]}, "action": {"approve"}, "projectId": {project}, "dataType": {"context"},
	}, []*http.Cookie{otherCookie})
	reauthRetry := regexp.MustCompile(`name="retry" value="([^"]+)"`).FindStringSubmatch(reauth.Body.String())
	if reauth.Code != 200 || len(reauthRetry) != 2 {
		t.Fatalf("stale consent did not retain the retry marker: %d", reauth.Code)
	}
	resignIn := postConsent(url.Values{
		"transaction": {tx}, "retry": {reauthRetry[1]}, "action": {"signin"}, "email": {"alice@self.test"}, "password": {"secret-pass"},
	}, []*http.Cookie{otherCookie})
	if resignIn.Code != 303 {
		t.Fatalf("consent reauthentication failed: %d", resignIn.Code)
	}
	resignedReq := httptest.NewRequestWithContext(t.Context(), http.MethodGet, origin+resignIn.Header().Get("Location"), nil)
	for _, cookie := range resignIn.Result().Cookies() {
		resignedReq.AddCookie(cookie)
	}
	resignedRec := httptest.NewRecorder()
	api.ServeHTTP(resignedRec, resignedReq)
	resignedHTML := resignedRec.Body.String()
	if resignedRec.Code != 200 || !strings.Contains(resignedHTML, "Review your selection in Advanced permissions") || len(selfHostedMCPCheckedOptions(resignedHTML)) != 0 {
		t.Fatalf("reauthentication restored default access: %d %v", resignedRec.Code, selfHostedMCPCheckedOptions(resignedHTML))
	}

	// Consent refuses a project the account can't give a connection.
	for _, unavailable := range []string{newID(), "project"} {
		refused := postConsent(url.Values{
			"transaction": {tx}, "proof": {proofMatch[1]}, "action": {"approve"}, "projectId": {project, unavailable}, "dataType": {"context"},
		}, cookies)
		if refused.Code != 200 || !strings.Contains(refused.Body.String(), "Could not approve this connection.") {
			t.Fatalf("consent to project %q -> %d: %s", unavailable, refused.Code, refused.Body)
		}
	}

	// Approve the defaults to exercise the resulting token and write permission.
	approveRec := postConsent(approveForm, cookies)
	if approveRec.Code != 303 {
		t.Fatalf("approve -> %d: %s", approveRec.Code, approveRec.Body)
	}
	cbURL, _ := url.Parse(approveRec.Header().Get("Location"))
	if cbURL.Host != "agent.example.test" || cbURL.Query().Get("state") != "oss-state" || cbURL.Query().Get("code") == "" {
		t.Fatalf("invalid callback redirect: %s", cbURL)
	}

	// 6. Exchange code and call /mcp/hosted list_projects.
	exchange := func(code string) any {
		t.Helper()
		tokForm := url.Values{"grant_type": {"authorization_code"}, "client_id": {clientID}, "resource": {origin + hostedMCPPath}, "code": {code}, "code_verifier": {verifier}, "redirect_uri": {callback}}
		tokReq := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPOAuthPrefix+"token", strings.NewReader(tokForm.Encode()))
		tokReq.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		tokRec := httptest.NewRecorder()
		api.ServeHTTP(tokRec, tokReq)
		if tokRec.Code != 200 {
			t.Fatalf("token -> %d: %s", tokRec.Code, tokRec.Body)
		}
		token, _ := decode(tokRec.Body.Bytes())
		return token
	}
	tokBody := exchange(cbURL.Query().Get("code"))
	access := text(field(tokBody, "access_token"))

	mcpReq := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPPath, strings.NewReader(`{"id":1,"jsonrpc":"2.0","method":"tools/call","params":{"name":"list_projects","arguments":{}}}`))
	mcpReq.Header.Set("Content-Type", "application/json")
	mcpReq.Header.Set("Authorization", "Bearer "+access)
	mcpRec := httptest.NewRecorder()
	api.ServeHTTP(mcpRec, mcpReq)
	if mcpRec.Code != 200 || !strings.Contains(mcpRec.Body.String(), project) {
		t.Fatalf("list_projects on self-hosted MCP failed: %d %s", mcpRec.Code, mcpRec.Body)
	}

	// A valid tool request is rejected until the connection explicitly includes tool details.
	toolRequest := Object{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": Object{
		"name": "get_session_tools", "arguments": Object{"audience": "team", "projectId": project, "resourceId": newID(), "expectedRevision": 1},
	}}
	sessionTools := func(token string) *httptest.ResponseRecorder {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPPath, strings.NewReader(string(jsonBytes(toolRequest))))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Authorization", "Bearer "+token)
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		return rec
	}
	if rec := sessionTools(access); rec.Code != 200 || !strings.Contains(rec.Body.String(), "Tool unavailable for this Orka connection") {
		t.Fatalf("default consent granted tool detail access: %d %s", rec.Code, rec.Body)
	}

	if field(tokBody, "scope") != hostedMCPScopeFor(true) {
		t.Fatalf("self-hosted inbox consent did not grant write scope: %v", tokBody)
	}
	sendPayload := Object{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": Object{
		"name": hostedMCPInboxSend, "arguments": Object{"id": newID(), "audience": "team", "projectId": project,
			"title": "Self-hosted handoff", "body": "Verify the shared notes."},
	}}
	send := func() *httptest.ResponseRecorder {
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPPath, strings.NewReader(string(jsonBytes(sendPayload))))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Authorization", "Bearer "+access)
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		return rec
	}
	if rec := send(); rec.Code != 200 || !strings.Contains(rec.Body.String(), "Self-hosted handoff") {
		t.Fatalf("self-hosted inbox write failed: %d %s", rec.Code, rec.Body)
	}

	// 7. Disable and re-enable team access. Old consent stays withdrawn.
	if rec := manage(http.MethodGet, nil, mCookies); !strings.Contains(rec.Body.String(), "Team projects (1)") {
		t.Fatalf("active connection should list the team destination: %s", rec.Body)
	}
	api.Settings.hostedMCP.redirectURIs = []string{"https://replacement.example.test/callback"}
	if rec := manage(http.MethodGet, nil, mCookies); !strings.Contains(rec.Body.String(), "Client callback no longer allowed") {
		t.Fatalf("inactive callback should be shown on the connection card: %s", rec.Body)
	}
	api.Settings.hostedMCP.redirectURIs = []string{callback}
	changeProject("disable_project")
	changeProject("enable_project")
	mListRec := manage(http.MethodGet, nil, mCookies)
	if !strings.Contains(mListRec.Body.String(), "No active destinations") {
		t.Fatalf("re-enabling must not restore old consent: %s", mListRec.Body)
	}
	if rec := send(); rec.Code != 200 || !strings.Contains(rec.Body.String(), "Tool unavailable") {
		t.Fatalf("re-enabling must not restore inbox writes: %d %s", rec.Code, rec.Body)
	}
	if got := mListRec.Header().Get("Referrer-Policy"); got != "strict-origin" {
		t.Fatalf("connections Referrer-Policy = %q, want strict-origin", got)
	}
	if csp := mListRec.Header().Get("Content-Security-Policy"); !strings.Contains(csp, "form-action 'self';") {
		t.Fatalf("connections CSP unexpected: %q", csp)
	}
	idMatch := regexp.MustCompile(`name="id" value="([^"]+)"`).FindStringSubmatch(mListRec.Body.String())
	revProofMatch := regexp.MustCompile(`name="proof" value="([^"]+)"><button type="submit" name="action" value="revoke"`).FindStringSubmatch(mListRec.Body.String())
	if len(idMatch) != 2 || len(revProofMatch) != 2 {
		t.Fatalf("missing connection revoke form in %s", mListRec.Body)
	}
	revForm := url.Values{"action": {"revoke"}, "id": {idMatch[1]}, "proof": {revProofMatch[1]}}
	revReq := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPManagePath, strings.NewReader(revForm.Encode()))
	revReq.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	for _, c := range mCookies {
		revReq.AddCookie(c)
	}
	revRec := httptest.NewRecorder()
	api.ServeHTTP(revRec, revReq)
	if revRec.Code != 303 {
		t.Fatalf("revoke -> %d: %s", revRec.Code, revRec.Body)
	}

	// Token is now rejected.
	afterReq := httptest.NewRequestWithContext(t.Context(), http.MethodPost, origin+hostedMCPPath, strings.NewReader(`{"id":2,"jsonrpc":"2.0","method":"ping"}`))
	afterReq.Header.Set("Content-Type", "application/json")
	afterReq.Header.Set("Authorization", "Bearer "+access)
	afterRec := httptest.NewRecorder()
	api.ServeHTTP(afterRec, afterReq)
	if afterRec.Code != 401 {
		t.Fatalf("revoked token still accepted: %d", afterRec.Code)
	}

	// 9. A read-only request can opt in to the session tool endpoint.
	authQuery.Set("scope", hostedMCPScope)
	toolConsentURL := authorize()
	toolTransaction := toolConsentURL.Query().Get("transaction")
	signInForm.Set("transaction", toolTransaction)
	toolSignIn := postConsent(signInForm, nil)
	if toolSignIn.Code != 303 {
		t.Fatalf("session tool opt-in sign-in -> %d: %s", toolSignIn.Code, toolSignIn.Body)
	}
	toolCookies := toolSignIn.Result().Cookies()
	toolConsentReq := httptest.NewRequestWithContext(t.Context(), http.MethodGet, toolConsentURL.String(), nil)
	for _, cookie := range toolCookies {
		toolConsentReq.AddCookie(cookie)
	}
	toolConsentRec := httptest.NewRecorder()
	api.ServeHTTP(toolConsentRec, toolConsentReq)
	toolProof := regexp.MustCompile(`name="proof" value="([^"]+)"`).FindStringSubmatch(toolConsentRec.Body.String())
	if toolConsentRec.Code != 200 || len(toolProof) != 2 {
		t.Fatalf("session tool opt-in review -> %d: %s", toolConsentRec.Code, toolConsentRec.Body)
	}
	if strings.Contains(toolConsentRec.Body.String(), `value="manage_inbox"`) {
		t.Fatal("explicit read-only request offered Inbox write access")
	}
	toolApproval := postConsent(url.Values{
		"transaction": {toolTransaction}, "proof": {toolProof[1]}, "action": {"approve"},
		"projectId": {project}, "dataType": {"sessions", "session_tools"},
	}, toolCookies)
	if toolApproval.Code != 303 {
		t.Fatalf("session tool opt-in approval -> %d: %s", toolApproval.Code, toolApproval.Body)
	}
	toolCallback, _ := url.Parse(toolApproval.Header().Get("Location"))
	toolAccess := text(field(exchange(toolCallback.Query().Get("code")), "access_token"))
	// The fixture has no source for this session ID. The call must reach the data lookup.
	if rec := sessionTools(toolAccess); rec.Code != 200 || !strings.Contains(rec.Body.String(), "Source unavailable") {
		t.Fatalf("explicit opt-in did not grant the session tool endpoint: %d %s", rec.Code, rec.Body)
	}
}

func selfHostedMCPCheckedOptions(markup string) url.Values {
	options := url.Values{}
	checked := regexp.MustCompile(`<input type="checkbox" name="([^"]+)" value="([^"]+)" checked>`)
	for _, match := range checked.FindAllStringSubmatch(markup, -1) {
		options.Add(match[1], match[2])
	}
	return options
}

func TestSelfHostedMCPReadOnlyAndProjectLimit(t *testing.T) {
	projects := make([]any, selfHostedMCPProjectLimit+1)
	for i := range projects {
		projects[i] = Object{"id": newID(), "name": "Eligible project"}
	}
	for _, tc := range []struct {
		name     string
		count    int
		capHint  bool
		selected int
	}{
		{"limit", selfHostedMCPProjectLimit, false, selfHostedMCPProjectLimit},
		{"over limit", selfHostedMCPProjectLimit + 1, true, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			_, markup := selfHostedMCPConsentOptions(projects[:tc.count], hostedMCPDataTypes, true, false, nil)
			options := selfHostedMCPCheckedOptions(markup)
			if markup == "" || len(options["projectId"]) != tc.selected || options.Get("personalCloud") != "1" ||
				strings.Contains(markup, `value="manage_inbox"`) || strings.Contains(markup, `value="propose_updates"`) ||
				strings.Contains(markup, "Choose up to 100 team projects") != tc.capHint {
				t.Fatalf("expected %d selected projects, Only me items, Read access, and project cap notice %t, got %v", tc.selected, tc.capHint, options)
			}
		})
	}
}

func TestSelfHostedMCPConsentClientIconUsesApprovedCallback(t *testing.T) {
	const known = "https://www.cursor.com/agents/mcp/oauth/callback"
	const otherPath = "https://www.cursor.com/unverified/callback"
	settings := &hostedMCPSettings{redirectURIs: []string{known, otherPath}}
	if icon := settings.selfHostedConsentClientIcon(known); icon != "cursor" {
		t.Fatalf("expected recognized approved icon, got %q", icon)
	}
	for _, redirect := range []string{otherPath, "http://localhost:8080/callback", "https://claude.ai/api/mcp/auth_callback"} {
		if icon := settings.selfHostedConsentClientIcon(redirect); icon != "plug" {
			t.Fatalf("unrecognized or unapproved callback %q displayed %q", redirect, icon)
		}
	}
}

func TestSelfHostedMCPDependentPermissions(t *testing.T) {
	narrowed := selfHostedMCPSelectedTypes([]string{"context", "session_tools", hostedMCPInboxManage}, true)
	if !slices.Equal(narrowed, []string{"context"}) {
		t.Fatalf("turning off parent permissions kept dependent access: %v", narrowed)
	}
	if unauthorized := selfHostedMCPSelectedTypes([]string{hostedMCPInboxType, hostedMCPInboxManage}, false); unauthorized != nil {
		t.Fatalf("read-only request accepted inbox management: %v", unauthorized)
	}
	if unreadable := selfHostedMCPSelectedTypes([]string{"sessions", "session_tools", hostedMCPCLILogin}, false); len(unreadable) != 3 {
		t.Fatalf("a sign-in that reads sessions was refused: %v", unreadable)
	}
	if unreadable := selfHostedMCPSelectedTypes([]string{"sessions", hostedMCPCLILogin}, false); unreadable != nil {
		t.Fatalf("a sign-in that reads nothing was accepted: %v", unreadable)
	}
}

// Write access also lists sync, so the permissions say so beside the write
// options, whenever a team project can be chosen.
func TestSelfHostedMCPConsentNamesSync(t *testing.T) {
	const note = "Write permissions also let this agent ask your running Orka apps to sync its team projects."
	projects := []any{Object{"id": newID(), "name": "Eligible project"}}
	for _, tc := range []struct {
		name         string
		projects     []any
		write, shown bool
	}{
		{"write", projects, true, true},
		{"read only", projects, false, false},
		{"Only me items", nil, true, false},
	} {
		if _, markup := selfHostedMCPConsentOptions(tc.projects, hostedMCPDataTypes, true, tc.write, nil); strings.Contains(markup, note) != tc.shown {
			t.Fatalf("%s: the sync note shown %t", tc.name, !tc.shown)
		}
	}
}

func TestPageSignInsSendTheClientAddress(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	// The account service limits password attempts per client address.
	var mu sync.Mutex
	var addresses []string
	accountService := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		addresses = append(addresses, r.Header.Get("X-Orka-Client-IP"))
		mu.Unlock()
		w.WriteHeader(http.StatusBadRequest)
	}))
	t.Cleanup(accountService.Close)
	f.api.AuthURL = accountService.URL
	invite := "/join/" + text(f.call(http.MethodPost, "/v2/invites", f.alice, Object{"projectId": f.project}, 200)["token"])
	signIn := func(path string, headers map[string]string) {
		t.Helper()
		all := map[string]string{"Origin": f.origin, "Content-Type": "application/x-www-form-urlencoded"}
		for key, value := range headers {
			all[key] = value
		}
		form := url.Values{"action": {"signin"}, "email": {"carol@example.test"}, "password": {"wrong"}}
		if res := f.request(http.MethodPost, path, all, form.Encode()); res.Code != 200 || !strings.Contains(res.Body.String(), "Invalid email or password.") {
			t.Fatalf("%s sign-in -> %d: %s", path, res.Code, res.Body)
		}
	}
	signIn(invite, nil)
	signIn(hostedMCPManagePath, nil)
	// Behind the trusted proxy, it is the address the proxy forwarded.
	f.api.Settings.TrustProxy = true
	signIn(invite, map[string]string{"X-Forwarded-For": "203.0.113.7"})
	mu.Lock()
	defer mu.Unlock()
	if want := []string{"192.0.2.1", "192.0.2.1", "203.0.113.7"}; !slices.Equal(addresses, want) {
		t.Fatalf("client addresses %q, want %q", addresses, want)
	}
}

func TestPageSignInsSayWhyTheyFailed(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	status := http.StatusBadRequest
	accountService := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(status) }))
	f.api.AuthURL = accountService.URL
	client := text(f.call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", Object{
		"client_name": "Sign-in notices " + newID(), "redirect_uris": []string{f.callback}, "token_endpoint_auth_method": "none",
	}, http.StatusCreated)["client_id"])
	sum := sha256.Sum256([]byte(strings.Repeat("n", 43)))
	authorize := f.request(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+url.Values{"client_id": {client}, "redirect_uri": {f.callback},
		"response_type": {"code"}, "resource": {f.origin + hostedMCPPath}, "state": {"notices"}, "code_challenge_method": {"S256"},
		"code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])}}.Encode(), nil, "")
	consent, _ := url.Parse(authorize.Header().Get("Location"))
	forms := map[string]url.Values{
		"/join/" + text(f.call(http.MethodPost, "/v2/invites", f.alice, Object{"projectId": f.project}, 200)["token"]): {},
		hostedMCPManagePath:  {},
		hostedMCPConsentPath: {"transaction": {consent.Query().Get("transaction")}},
	}
	expect := func(notice string) {
		t.Helper()
		for path, form := range forms {
			form.Set("action", "signin")
			form.Set("email", "carol@example.test")
			form.Set("password", "secret")
			res := f.request(http.MethodPost, path, map[string]string{"Origin": f.origin, "Content-Type": "application/x-www-form-urlencoded"}, form.Encode())
			if res.Code != 200 || !strings.Contains(res.Body.String(), `role="alert">`+notice+`</`) {
				t.Fatalf("%s sign-in -> %d, want %q: %s", path, res.Code, notice, res.Body)
			}
		}
	}
	expect("Invalid email or password.")
	// The account service limits attempts from one address.
	status = http.StatusTooManyRequests
	expect("Too many sign-in attempts. Wait a minute, then try again.")
	status = http.StatusBadGateway
	expect("Couldn’t reach the account service. Try again in a moment.")
	accountService.Close()
	expect("Couldn’t reach the account service. Try again in a moment.")
}
