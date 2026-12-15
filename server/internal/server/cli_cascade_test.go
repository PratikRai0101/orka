package server

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"
)

func (f *cliFixture) alive(credential string, status int) Object {
	f.t.Helper()
	return f.call(http.MethodGet, cliCredentialPath, credential, nil, status)
}

func (f *cliFixture) cleanup() {
	f.t.Helper()
	if err := f.store.cleanupHostedMCP(f.t.Context()); err != nil {
		f.t.Fatal(err)
	}
}

func (f *cliFixture) form(path string, values url.Values) int {
	f.t.Helper()
	return f.request(http.MethodPost, path, map[string]string{"Content-Type": "application/x-www-form-urlencoded"}, values.Encode()).Code
}

func TestHostedMCPCLICascade(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	connections := dashboardBridgePrefix + hostedMCPConnectionsPath
	types := []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}
	connect := func(projects ...string) (string, string, string) {
		t.Helper()
		access, connection := f.connect(f.alice, types, projects, false, true)
		var client string
		if err := f.store.Pool.QueryRow(t.Context(), "select client_id::text from orka.hosted_mcp_connections where id=$1", connection).Scan(&client); err != nil {
			t.Fatal(err)
		}
		return access, connection, client
	}
	if instance := f.call(http.MethodGet, "/v2/instance", "", nil, 200); number(instance["cliLogin"]) != 1 || number(instance["hostedMcp"]) != 1 {
		t.Fatalf("instance: %v", instance)
	}

	// Every way of revoking the connection ends its sign-ins.
	access, connection, client := connect(f.project)
	credential := f.signIn(access)
	f.call(http.MethodPost, connections, f.alice, Object{"id": connection, "action": "revoke"}, 200)
	f.alive(credential, 401)

	access, _, client = connect(f.project)
	credential = f.signIn(access)
	if code := f.form(hostedMCPOAuthPrefix+"revoke", url.Values{"client_id": {client}, "token": {access}}); code != 200 {
		t.Fatalf("OAuth revocation -> %d", code)
	}
	f.alive(credential, 401)

	for _, expired := range []bool{false, true} {
		access, connection, client = connect(f.project)
		credential = f.signIn(access)
		current, replayed := hostedMCPNewTokens()
		f.exec("insert into orka.hosted_mcp_refresh_history values($1,$2)", hostedMCPCredentialHash(replayed, false), connection)
		refresh := url.Values{"grant_type": {"refresh_token"}, "client_id": {client}, "resource": {f.origin + hostedMCPPath}}
		if expired {
			f.exec(`update orka.hosted_mcp_connections set expires_at=now()-interval '1 minute',
				access_expires_at=now()-interval '1 minute',refresh_hash=$2 where id=$1`,
				connection, hostedMCPCredentialHash(current, false))
			refresh.Set("refresh_token", current)
			if code := f.form(hostedMCPOAuthPrefix+"token", refresh); code != 400 {
				t.Fatalf("expired connection accepted its current refresh token: %d", code)
			}
			f.alive(credential, 200)
		}
		refresh.Set("refresh_token", replayed)
		if code := f.form(hostedMCPOAuthPrefix+"token", refresh); code != 400 {
			t.Fatalf("replayed refresh token with expired=%t -> %d", expired, code)
		}
		f.alive(credential, 401)
	}

	// listing returns the connections list, checked against the protocol, and
	// the current connection in it.
	listing := func() (Object, Object) {
		t.Helper()
		list := f.call(http.MethodGet, connections, f.alice, nil, 200)
		if _, err := ValidateContract("cliConnectionList", list); err != nil {
			t.Fatalf("connections list: %v", err)
		}
		for _, row := range array(list["items"]) {
			if field(row, "id") == connection {
				return list, object(row)
			}
		}
		return list, nil
	}

	// A new sign-in is listed as never used until thencee first uses it.
	access, connection, _ = connect(f.project)
	credential = f.signIn(access)
	if list, listed := listing(); list["cliLoginAvailable"] != true || len(array(listed["cliLogins"])) != 1 ||
		field(array(listed["cliLogins"])[0], "lastUsedAt") != nil {
		t.Fatalf("a new sign-in is listed as used, or sign-in as unavailable: %v", list)
	}
	credentialID := text(f.alive(credential, 200)["credentialId"])

	// When the connection's own 30 days end, its sign-ins keep their own expiry.
	f.exec("update orka.hosted_mcp_connections set expires_at=now()-interval '1 minute',access_expires_at=now()-interval '1 minute' where id=$1", connection)
	f.alive(credential, 200)
	f.call(http.MethodPost, hostedMCPPath, access, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 401)
	_, listed := listing()
	logins := array(listed["cliLogins"])
	if listed == nil || !flag(listed["mcpExpired"]) || len(logins) != 1 || field(logins[0], "id") != credentialID || field(logins[0], "write") != true ||
		field(logins[0], "lastUsedAt") == nil {
		t.Fatalf("the expired connection is not listed with its used sign-in: %v", listed)
	}
	f.cleanup()
	if f.count("select count(*) from orka.hosted_mcp_connections where id=$1", connection) != 1 {
		t.Fatal("cleanup removed a connection with a live sign-in")
	}
	f.exec("update orka.cli_credentials set expires_at=now() where id=$1", credentialID)
	f.alive(credential, 401)
	f.cleanup()
	if f.count("select count(*) from orka.hosted_mcp_connections where id=$1", connection) != 0 {
		t.Fatal("cleanup kept an expired connection without live sign-ins")
	}

	// Signing out, and revoking one sign-in from the Dashboard.
	access, connection, _ = connect(f.project, f.otherProject)
	credential = f.signIn(access)
	if result := f.call(http.MethodDelete, cliCredentialPath, credential, nil, 200); result["revoked"] != true {
		t.Fatalf("logout: %v", result)
	}
	f.alive(credential, 401)
	credential = f.signIn(access)
	credentialID = text(f.alive(credential, 200)["credentialId"])
	f.call(http.MethodPost, connections, f.bob, Object{"id": credentialID, "action": "revoke_cli_login"}, 404)
	f.alive(credential, 200)
	f.call(http.MethodPost, connections, f.alice, Object{"id": credentialID, "action": "revoke_cli_login"}, 200)
	f.alive(credential, 401)
	f.call(http.MethodPost, connections, f.alice, Object{"id": credentialID, "action": "revoke_cli_login"}, 404)

	// Losing a project shrinks the grant on the next request.
	credential = f.signIn(access)
	if projects := array(field(f.alive(credential, 200)["grant"], "projectIds")); len(projects) != 2 {
		t.Fatalf("grant before leaving: %v", projects)
	}
	f.exec("delete from orka.members where project_id=$1 and user_id=$2", f.otherProject, f.alice)
	if projects := stringsOf(field(f.alive(credential, 200)["grant"], "projectIds")); len(projects) != 1 || projects[0] != f.project {
		t.Fatalf("grant after leaving: %v", projects)
	}
	if refused := f.call(http.MethodGet, "/v2/sync/pull?projectId="+f.otherProject, credential, nil, 403); refused["code"] != string(deniedNotMember) {
		t.Fatalf("pull after leaving: %v", refused)
	}

	// Ten live sign-ins per connection. A refused exchange leaves the ticket unused.
	f.exec(`insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,expires_at)
		select gen_random_uuid(),$1,$2,md5(random()::text),false,now()+interval '1 day' from generate_series(1,9)`, connection, f.alice)
	ticket := f.ticket(access, nil)
	expectCLIError(t, f.login(ticket, http.StatusTooManyRequests), "signInLimit")
	f.exec("update orka.cli_credentials set revoked_at=now() where connection_id=$1 and token_hash<>$2", connection, cliCredentialHash(credential))
	second := text(f.login(ticket, http.StatusCreated)["credentialId"])

	// Revoked and expired sign-ins and tickets go a day later.
	f.exec("update orka.cli_credentials set revoked_at=now()-interval '2 days' where connection_id=$1 and revoked_at is not null", connection)
	f.exec("update orka.cli_tickets set expires_at=now()-interval '2 days' where connection_id=$1", connection)
	f.cleanup()
	if left := f.count("select count(*) from orka.cli_credentials where connection_id=$1", connection); left != 2 {
		t.Fatalf("cleanup left %d sign-ins, want the 2 live ones", left)
	}
	if f.count("select count(*) from orka.cli_tickets where connection_id=$1", connection) != 0 {
		t.Fatal("cleanup kept old tickets")
	}

	// Turning CLI sign-in off stops sign-ins and exchanges at once. A live
	// sign-in learns why; any other credential still learns nothing.
	revoked := f.signIn(access)
	f.call(http.MethodDelete, cliCredentialPath, revoked, nil, 200)
	f.api.Settings.hostedMCP.cliLogin = false
	expectCLIError(t, f.alive(credential, 403), "cliLoginUnavailable")
	for _, invalid := range []string{revoked, cliCredentialPrefix + strings.Repeat("A", 43)} {
		expectCLIError(t, f.alive(invalid, 401), "credentialInvalid")
	}
	f.login(cliTicketPrefix+strings.Repeat("A", 43), 404)
	if instance := f.call(http.MethodGet, "/v2/instance", "", nil, 200); instance["cliLogin"] != nil {
		t.Fatalf("instance advertises CLI sign-in while it is off: %v", instance)
	}
	// The list says the sign-ins can't be used, and still lists them so they
	// can be signed out.
	if list, listed := listing(); list["cliLoginAvailable"] != false || len(array(listed["cliLogins"])) != 2 {
		t.Fatalf("the list while sign-in is off: %v", list)
	}
	f.call(http.MethodPost, connections, f.alice, Object{"id": second, "action": "revoke_cli_login"}, 200)
	if _, listed := listing(); len(array(listed["cliLogins"])) != 1 {
		t.Fatalf("signing out while sign-in is off: %v", listed)
	}
	f.api.Settings.hostedMCP.cliLogin = true
	f.alive(credential, 200)

	// Account deletion can end every connection and sign-in at once.
	if _, err := f.store.transaction(context.Background(), func(q *Queries) any { revokeAccountCredentials(q, f.alice); return nil }); err != nil {
		t.Fatal(err)
	}
	f.alive(credential, 401)
	if f.count("select count(*) from orka.hosted_mcp_connections where user_id=$1 and revoked_at is null", f.alice) != 0 ||
		f.count("select count(*) from orka.cli_credentials where user_id=$1 and revoked_at is null", f.alice) != 0 {
		t.Fatal("account revocation left a credential")
	}
}

func TestSelfHostedMCPCLICascade(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	f.api.selfHostedSignIn = func(_ context.Context, email, _ string) (string, string, error) { return f.alice, email, nil }
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	credential := text(f.call(http.MethodPost, cliLoginPath, "", Object{"ticket": f.ticket(access, nil), "label": "build box"}, http.StatusCreated)["credential"])
	credentialID := text(f.alive(credential, 200)["credentialId"])
	other := f.signIn(access)

	signIn := f.request(http.MethodPost, hostedMCPManagePath, map[string]string{"Content-Type": "application/x-www-form-urlencoded", "Origin": f.origin},
		url.Values{"action": {"signin"}, "email": {"alice@self.test"}, "password": {"secret"}}.Encode())
	if signIn.Code != http.StatusSeeOther {
		t.Fatalf("connections sign-in -> %d", signIn.Code)
	}
	manage := func(form url.Values) (int, string) {
		t.Helper()
		method, body := http.MethodGet, ""
		if form != nil {
			method, body = http.MethodPost, form.Encode()
		}
		req := map[string]string{"Origin": f.origin, "Content-Type": "application/x-www-form-urlencoded"}
		for _, cookie := range signIn.Result().Cookies() {
			req["Cookie"] = cookie.Name + "=" + cookie.Value
		}
		rec := f.request(method, hostedMCPManagePath, req, body)
		return rec.Code, rec.Body.String()
	}
	_, page := manage(nil)
	proof := regexp.MustCompile(`name="id" value="` + credentialID + `"><input type="hidden" name="proof" value="([^"]+)"><button type="submit" name="action" value="revoke_cli_login"`).FindStringSubmatch(page)
	// Each sign-in shows its label, or the platform it signed in from, and its dates.
	listed := func(name, token string) string {
		t.Helper()
		var since, until time.Time
		if err := f.store.Pool.QueryRow(t.Context(), "select created_at,expires_at from orka.cli_credentials where token_hash=$1",
			cliCredentialHash(token)).Scan(&since, &until); err != nil {
			t.Fatal(err)
		}
		return name + ", signed in " + since.UTC().Format("Jan 2, 2006, 3:04 PM") + " UTC, until " + until.UTC().Format("Jan 2, 2006")
	}
	if !strings.Contains(page, "thencee CLI sign-ins") || !strings.Contains(page, listed("build box", credential)) ||
		!strings.Contains(page, listed("thencee on Linux", other)) || !strings.Contains(page, "Sign in the thencee CLI") || len(proof) != 2 {
		t.Fatalf("connections page does not list the sign-in: %s", page)
	}
	// While sign-in is off, the page says the sign-ins it lists can't be used
	// and still offers to sign them out.
	off := "thencee sign-in is turned off on this server. Existing sign-ins can't be used, but you can still sign them out."
	if strings.Contains(page, off) {
		t.Fatalf("the page says sign-in is off while it is on: %s", page)
	}
	f.api.Settings.hostedMCP.cliLogin = false
	if _, page := manage(nil); !strings.Contains(page, off) || !strings.Contains(page, listed("build box", credential)) ||
		!strings.Contains(page, `name="proof" value="`+proof[1]+`"><button type="submit" name="action" value="revoke_cli_login"`) {
		t.Fatalf("the page while sign-in is off: %s", page)
	}
	if code, _ := manage(url.Values{"action": {"revoke_cli_login"}, "id": {credentialID}, "proof": {"forged"}}); code != 200 {
		t.Fatalf("forged proof -> %d", code)
	}
	expectCLIError(t, f.alive(credential, 403), "cliLoginUnavailable")
	if code, _ := manage(url.Values{"action": {"revoke_cli_login"}, "id": {credentialID}, "proof": {proof[1]}}); code != http.StatusSeeOther {
		t.Fatalf("sign out -> %d", code)
	}
	expectCLIError(t, f.alive(credential, 401), "credentialInvalid")
	f.api.Settings.hostedMCP.cliLogin = true
	f.alive(credential, 401)
	f.alive(other, 200)

	// The parent's expiry keeps the page entry; revoking the parent ends the rest.
	f.exec("update orka.hosted_mcp_connections set expires_at=now()-interval '1 minute' where id=$1", connection)
	_, page = manage(nil)
	parent := regexp.MustCompile(`name="id" value="` + connection + `"><input type="hidden" name="proof" value="([^"]+)"><button type="submit" name="action" value="revoke"`).FindStringSubmatch(page)
	if !strings.Contains(page, "MCP access expired. Its thencee sign-ins last") || len(parent) != 2 {
		t.Fatalf("expired connection with a live sign-in is not listed: %s", page)
	}
	if code, _ := manage(url.Values{"action": {"revoke"}, "id": {connection}, "proof": {parent[1]}}); code != http.StatusSeeOther {
		t.Fatalf("revoke -> %d", code)
	}
	f.alive(other, 401)
	f.cleanup()
	if f.count("select count(*) from orka.hosted_mcp_connections where id=$1", connection) != 0 {
		t.Fatal("cleanup kept the revoked, expired connection")
	}

	// With no sign-in left to list, the page doesn't mention it.
	f.api.Settings.hostedMCP.cliLogin = false
	if _, page := manage(nil); strings.Contains(page, off) {
		t.Fatalf("the page says sign-in is off with no sign-ins listed: %s", page)
	}
}

// Exchanges that race, outlive their ticket, lose their client or pass the
// account limit.
func TestHostedMCPCLIExchangeEdges(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	types := []string{"context", hostedMCPCLILogin}
	access, connection := f.connect(f.alice, types, []string{f.project}, false, false)

	// Two exchanges of one ticket at once. Exactly one signs in; the other is
	// a replay, which signs out what the first got and says so. The first may
	// answer 401 when that sign-out lands before its reply.
	ticket := f.ticket(access, nil)
	replies := make(chan *httptest.ResponseRecorder, 2)
	for range 2 {
		go func() {
			replies <- f.request(http.MethodPost, cliLoginPath, nil, string(jsonBytes(Object{"ticket": ticket})))
		}()
	}
	raced := []*httptest.ResponseRecorder{<-replies, <-replies}
	slices.SortFunc(raced, func(a, b *httptest.ResponseRecorder) int { return a.Code - b.Code })
	if raced[0].Code != http.StatusCreated && raced[0].Code != http.StatusUnauthorized || raced[1].Code != http.StatusBadRequest {
		t.Fatalf("concurrent exchanges -> %d and %d", raced[0].Code, raced[1].Code)
	}
	var replayed Object
	if err := json.Unmarshal(raced[1].Body.Bytes(), &replayed); err != nil {
		t.Fatal(err)
	}
	expectCLIError(t, replayed, "replayedTicket")
	if f.count("select count(*) from orka.cli_credentials where connection_id=$1", connection) != 1 ||
		f.count("select count(*) from orka.cli_credentials where connection_id=$1 and revoked_reason='ticket_replay'", connection) != 1 {
		t.Fatal("a raced ticket must produce one credential, revoked by the replay")
	}

	// Once cleanup removes a used ticket, a replay is refused like an unknown
	// ticket and no longer revokes the credential.
	ticket = f.ticket(access, nil)
	credential := text(f.login(ticket, http.StatusCreated)["credential"])
	f.exec("update orka.cli_tickets set expires_at=now()-interval '2 days' where ticket_hash=$1", cliTicketHash(ticket))
	f.cleanup()
	if f.count("select count(*) from orka.cli_tickets where ticket_hash=$1", cliTicketHash(ticket)) != 0 {
		t.Fatal("cleanup kept a used ticket a day after it expired")
	}
	expectCLIError(t, f.login(ticket, http.StatusBadRequest), "invalidTicket")
	f.alive(credential, 200)

	// Taking the client's callback off the allowlist stops its sign-ins and tickets.
	ticket = f.ticket(access, nil)
	allowed := f.api.Settings.hostedMCP.redirectURIs
	f.api.Settings.hostedMCP.redirectURIs = nil
	expectCLIError(t, f.alive(credential, 401), "credentialInvalid")
	expectCLIError(t, f.login(ticket, http.StatusBadRequest), "invalidTicket")
	f.api.Settings.hostedMCP.redirectURIs = allowed
	f.alive(credential, 200)
	second := text(f.login(ticket, http.StatusCreated)["credential"])

	// An account holds 100 live sign-ins across its connections.
	_, other := f.connect(f.alice, types, []string{f.project}, false, false)
	live := f.count("select count(*) from orka.cli_credentials where user_id=$1 and revoked_at is null and expires_at>now()", f.alice)
	f.exec(`insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,expires_at)
		select gen_random_uuid(),$1,$2,md5(random()::text),false,now()+interval '1 day' from generate_series(1,$3::int)`, other, f.alice, cliAccountLimit-live)
	ticket = f.ticket(access, nil)
	if refused := f.login(ticket, http.StatusTooManyRequests); refused["code"] != "sign_in_limit" ||
		refused["error"] != "You have 100 thencee sign-ins. Sign one out, then run the same command again before the ticket expires." {
		t.Fatalf("over the account limit: %v", refused)
	}
	f.call(http.MethodDelete, cliCredentialPath, second, nil, 200)
	f.login(ticket, http.StatusCreated)
}

// A connection whose MCP access ended stays while a ticket it issued can still
// be exchanged, and goes once that ticket is used and signed out.
func TestHostedMCPCLICleanupKeepsUnusedTickets(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	ticket := f.ticket(access, nil)
	f.exec("update orka.hosted_mcp_connections set expires_at=now()-interval '1 minute',access_expires_at=now()-interval '1 minute' where id=$1", connection)
	f.cleanup()
	if f.count("select count(*) from orka.hosted_mcp_connections where id=$1", connection) != 1 {
		t.Fatal("cleanup removed a connection whose ticket can still be exchanged")
	}
	credential := text(f.login(ticket, http.StatusCreated)["credential"])
	f.alive(credential, 200)
	f.call(http.MethodDelete, cliCredentialPath, credential, nil, 200)
	f.cleanup()
	if f.count("select count(*) from orka.hosted_mcp_connections where id=$1", connection) != 0 {
		t.Fatal("cleanup kept an expired connection without sign-ins or unused tickets")
	}
}

// The connections page names each Sign out after its sign-in, the
// connection's client and the minute signed in, as Dashboard does. Sign-ins
// whose names still match are numbered from the oldest, skipping a number a
// label already uses. The heading, Choose projects and Revoke add the day each
// connection was made, and number a client's connections made the same day
// from the oldest.
func TestSelfHostedMCPCLISignInNames(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	f.api.selfHostedSignIn = func(_ context.Context, email, _ string) (string, string, error) { return f.alice, email, nil }
	types := []string{"context", hostedMCPCLILogin}
	older, olderConnection := f.connect(f.alice, types, []string{f.project}, false, false)
	newer, newerConnection := f.connect(f.alice, types, []string{f.project}, false, false)
	latest, latestConnection := f.connect(f.alice, types, []string{f.project}, false, false)
	f.exec("update orka.hosted_mcp_connections set created_at=$2 where id=$1", olderConnection, "2026-12-08T09:00:00Z")
	f.exec("update orka.hosted_mcp_connections set created_at=$2 where id=$1", newerConnection, "2026-12-09T09:00:00Z")
	f.exec("update orka.hosted_mcp_connections set created_at=$2 where id=$1", latestConnection, "2026-12-09T20:00:00Z")
	signIn := func(access, label, at string) string {
		t.Helper()
		body := Object{"ticket": f.ticket(access, nil), "platform": "linux"}
		if label != "" {
			body["label"] = label
		}
		id := text(f.call(http.MethodPost, cliLoginPath, "", body, http.StatusCreated)["credentialId"])
		f.exec("update orka.cli_credentials set created_at=$2 where id=$1", id, at)
		return id
	}
	// Unlabelled sign-ins in one minute through two connections of a client,
	// a label that reads like one of their numbered names, and one a minute later.
	first := signIn(newer, "", "2026-12-09T18:33:01Z")
	second := signIn(newer, "", "2026-12-09T18:33:02Z")
	labelled := signIn(newer, "thencee on Linux (1)", "2026-12-09T18:33:03Z")
	elsewhere := signIn(older, "", "2026-12-09T18:33:04Z")
	later := signIn(newer, "", "2026-12-09T18:34:00Z")
	signIn(latest, "build box", "2026-12-09T20:01:00Z")

	signedIn := f.request(http.MethodPost, hostedMCPManagePath, map[string]string{"Content-Type": "application/x-www-form-urlencoded", "Origin": f.origin},
		url.Values{"action": {"signin"}, "email": {"alice@self.test"}, "password": {"secret"}}.Encode())
	headers := map[string]string{"Origin": f.origin}
	for _, cookie := range signedIn.Result().Cookies() {
		headers["Cookie"] = cookie.Name + "=" + cookie.Value
	}
	page := f.request(http.MethodGet, hostedMCPManagePath, headers, "").Body.String()
	for id, name := range map[string]string{first: "thencee on Linux (2)", second: "thencee on Linux (3)", labelled: "thencee on Linux (1)",
		elsewhere: "thencee on Linux (4)", later: "thencee on Linux"} {
		minute := "Dec 9, 2026, 6:33 PM UTC"
		if id == later {
			minute = "Dec 9, 2026, 6:34 PM UTC"
		}
		button := regexp.MustCompile(`value="` + id + `"><input type="hidden" name="proof" value="[^"]+"><button type="submit" name="action" value="revoke_cli_login" aria-label="` +
			regexp.QuoteMeta("Sign out "+name+" for CLI agent, signed in "+minute) + `">`)
		if !strings.Contains(page, "<li>"+name+", signed in "+minute+", until ") || !button.MatchString(page) {
			t.Fatalf("%s isn't listed as %s: %s", id, name, page)
		}
	}
	for connection, name := range map[string]string{olderConnection: "CLI agent, connected Dec 8, 2026",
		newerConnection: "CLI agent, connected Dec 9, 2026 (1)", latestConnection: "CLI agent, connected Dec 9, 2026 (2)"} {
		revoke := regexp.MustCompile(`value="` + connection + `"><input type="hidden" name="proof" value="[^"]+"><button type="submit" name="action" value="revoke" aria-label="` + regexp.QuoteMeta("Revoke "+name) + `">`)
		choose := regexp.MustCompile(`<summary aria-label="` + regexp.QuoteMeta("Choose projects for "+name) + `">Choose projects</summary><form method="post" action="[^"]+"><input type="hidden" name="id" value="` + connection + `">`)
		if !strings.Contains(page, "thencee CLI sign-ins for "+name+":") || !revoke.MatchString(page) || !choose.MatchString(page) {
			t.Fatalf("the connection %s isn't listed as %s: %s", connection, name, page)
		}
	}
}

func TestHostedMCPCLISwitchedOff(t *testing.T) {
	testCLISwitchedOff(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPCLISwitchedOff(t *testing.T) {
	testCLISwitchedOff(t, newCLIFixture(t, "self-hosted"))
}

// While sign-in is off, every route tells a live sign-in why it is refused and
// tells an expired, revoked or unknown credential nothing. thencee can't sign
// itself out either, so the sign-in lasts until the connections list signs it
// out or sign-in comes back on.
func testCLISwitchedOff(t *testing.T, f *cliFixture) {
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, false, true)
	live, revoked, expired := f.signIn(access), f.signIn(access), f.signIn(access)
	f.call(http.MethodDelete, cliCredentialPath, revoked, nil, 200)
	f.exec("update orka.cli_credentials set expires_at=now() where token_hash=$1", cliCredentialHash(expired))
	f.api.Settings.hostedMCP.cliLogin = false
	for _, route := range [][2]string{{http.MethodGet, "/v2/projects"}, {http.MethodGet, "/v2/sync/pull?projectId=" + f.project},
		{http.MethodPost, "/v2/sync/push"}, {http.MethodPost, "/v2/governance/action"}, {http.MethodGet, cliCredentialPath}, {http.MethodDelete, cliCredentialPath}} {
		expectCLIError(t, f.call(route[0], route[1], live, nil, 403), "cliLoginUnavailable")
		for _, invalid := range []string{revoked, expired, cliCredentialPrefix + strings.Repeat("A", 43)} {
			expectCLIError(t, f.call(route[0], route[1], invalid, nil, 401), "credentialInvalid")
		}
	}
	f.api.Settings.hostedMCP.cliLogin = true
	f.alive(live, 200)
}
