package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"net/url"
	"reflect"
	"regexp"
	"strings"
	"testing"
)

// invite creates an invite to project with an optional knowledge role and
// returns its token.
func (f knowledgeRoleFixture) invite(owner, project, role string) string {
	f.t.Helper()
	body := Object{"projectId": project}
	if role != "" {
		body["knowledgeRole"] = role
	}
	return text(f.request(http.MethodPost, "/v2/invites", owner, body, 200)["token"])
}

// joined redeems token for user and checks the response against the
// protocol and want.
func (f oneSpaceFixture) joined(path, user, token string, want Object) {
	f.t.Helper()
	got := f.request(http.MethodPost, path, user, Object{"token": token}, 200)
	if _, err := ValidateContract("projectJoinResponse", got); err != nil {
		f.t.Fatalf("join response %v: %v", got, err)
	}
	if !reflect.DeepEqual(got, want) {
		f.t.Fatalf("join = %v, want %v", got, want)
	}
}

func TestJoinDescribesTheJoinedProject(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, contributor, consumer, member, reader := newID(), newID(), newID(), newID(), newID()
	project := f.project(owner, "Browser join")
	f.joined("/v2/join", contributor, f.invite(owner, project, "contributor"),
		Object{"id": project, "name": "Browser join", "knowledgeRole": "contributor", "hostedMcpEnabled": true})

	// After the Owner turns assistant access off, a join says so.
	f.request(http.MethodPost, dashboardBridgePrefix+hostedMCPConnectionsPath, owner, Object{"id": project, "action": "set_project_access", "enabled": false}, 200)
	f.joined("/v2/join", consumer, f.invite(owner, project, "consumer"),
		Object{"id": project, "name": "Browser join", "knowledgeRole": "consumer", "hostedMcpEnabled": false})

	// A member who redeems another invite keeps their own role and leaves the
	// invite unused.
	spare := f.invite(owner, project, "contributor")
	f.joined("/v2/join", consumer, spare, Object{"id": project, "name": "Browser join", "knowledgeRole": "consumer", "hostedMcpEnabled": false})
	f.request(http.MethodPost, "/v2/invites/preview", "", Object{"token": spare}, 200)

	// A project that has not converted to knowledge roles gives no role yet.
	legacy := f.legacyProject(owner, "Unconverted", false, true)
	f.joined("/v2/join", member, f.invite(owner, legacy, ""), Object{"id": legacy, "name": "Unconverted", "knowledgeRole": nil, "hostedMcpEnabled": true})

	// Without Hosted MCP on the server, no project is reachable by assistants.
	plain := NewAPI(f.store, AuthSettings{Mode: "self-hosted"}, "")
	plain.Authenticate = f.api.Authenticate
	oneSpaceFixture{t, f.store, plain}.joined("/v2/join", reader, f.invite(owner, legacy, ""),
		Object{"id": legacy, "name": "Unconverted", "knowledgeRole": nil, "hostedMcpEnabled": false})
}

// emailInvite stores an invite sent to email and returns its token.
func (f knowledgeRoleFixture) emailInvite(owner, project, email, role string) string {
	f.t.Helper()
	f.api.Environment = map[string]string{"SMTP_HOST": "smtp.example.test", "SMTP_FROM": "orka@example.test"}
	var token string
	f.run(func(q *Queries) { token = text(field(f.api.createInvite(q, owner, project, email, role), "token")) })
	return token
}

// verifiedEmails stands in for the account service, which confirms each
// account's email for invites sent to one.
func (f knowledgeRoleFixture) verifiedEmails(emails map[string]string) {
	f.t.Helper()
	accounts := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		user := strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer ")
		_, _ = w.Write(jsonBytes(Object{"id": user, "email": emails[user], "email_confirmed_at": "2026-12-01T00:00:00Z"}))
	}))
	f.t.Cleanup(accounts.Close)
	f.api.AuthURL = accounts.URL
}

func TestDashboardJoinsThroughTheBridge(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, reader, other := newID(), newID(), newID()
	f.verifiedEmails(map[string]string{reader: "reader@example.test", other: "other@example.test"})
	// Knowledge roles turn on resource permissions, so the project is governed.
	project := f.project(owner, "Bridge join")
	bridge := dashboardBridgePrefix + "/v2/join"
	joinedAs := func(role string) Object {
		return Object{"id": project, "name": "Bridge join", "knowledgeRole": role, "hostedMcpEnabled": true}
	}

	if instance := f.request(http.MethodGet, dashboardBridgePrefix+"/v2/instance", "", nil, 200); number(instance["browserJoin"]) != 1 {
		t.Fatalf("the bridge does not advertise browser join: %v", instance)
	}
	for _, api := range []*API{NewAPI(f.store, AuthSettings{Mode: "self-hosted"}, ""), NewAPI(f.store, AuthSettings{Mode: "cloud"}, "")} {
		if instance := (oneSpaceFixture{t, f.store, api}).request(http.MethodGet, "/v2/instance", "", nil, 200); instance["browserJoin"] != nil {
			t.Fatalf("%s without the Dashboard or a sign-in page advertises browser join: %v", api.Settings.Mode, instance)
		}
	}

	// The bridge forwards the governance header. Without it a governed
	// project refuses the join, as it does for an older desktop.
	token := f.emailInvite(owner, project, "reader@example.test", "consumer")
	body := string(jsonBytes(Object{"token": token}))
	if _, refused := f.at(http.MethodPost, bridge, reader, "application/json", body, 409); refused["error"] != "Update Orka to join a project with resource permissions" {
		t.Fatalf("a join without the governance header: %v", refused)
	}
	// An invite sent to an email address needs that account's verified email.
	if refused := f.request(http.MethodPost, bridge, other, Object{"token": token}, 403); refused["error"] != "This invite was sent to reader@example.test. Sign in with that verified email address to join." {
		t.Fatalf("another account's join: %v", refused)
	}
	f.joined(bridge, reader, token, joinedAs("consumer"))
	if refused := f.request(http.MethodPost, bridge, other, Object{"token": token}, 400); refused["error"] != inviteUsed {
		t.Fatalf("a used invite: %v", refused)
	}

	// A member who opens another invite learns their own role, and the invite
	// stays usable.
	spare := f.invite(owner, project, "contributor")
	f.joined(bridge, reader, spare, joinedAs("consumer"))
	f.joined(bridge, other, spare, joinedAs("contributor"))

	expired := f.invite(owner, project, "consumer")
	f.run(func(q *Queries) {
		q.Exec("update orka.invites set expires_at=now()-interval '1 second' where token_hash=$1", bytesHash([]byte(expired)))
	})
	if refused := f.request(http.MethodPost, bridge, newID(), Object{"token": expired}, 400); refused["error"] != inviteExpired {
		t.Fatalf("an expired invite: %v", refused)
	}

	// Only the Dashboard's key opens the bridge, and only for POST.
	f.at(http.MethodGet, bridge, reader, "", "", 404)
	req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, bridge, strings.NewReader(string(jsonBytes(Object{"token": f.invite(owner, project, "consumer")}))))
	req.Header.Set("Authorization", "Bearer "+newID())
	req.Header.Set("X-Orka-Governance", "1")
	res := httptest.NewRecorder()
	f.api.ServeHTTP(res, req)
	if res.Code != 404 {
		t.Fatalf("a bridge join without the Dashboard key -> %d", res.Code)
	}
}

// invitePage is a browser on one invite's page of a server without the
// Dashboard. It keeps the page's sign-in cookie and sends the page's origin.
type invitePage struct {
	f      *cliFixture
	path   string
	cookie *http.Cookie
}

func (p *invitePage) send(method string, form url.Values, headers map[string]string) *httptest.ResponseRecorder {
	p.f.t.Helper()
	all, body := map[string]string{"Origin": p.f.origin}, ""
	if form != nil {
		all["Content-Type"], body = "application/x-www-form-urlencoded", form.Encode()
	}
	if p.cookie != nil {
		all["Cookie"] = p.cookie.Name + "=" + p.cookie.Value
	}
	for key, value := range headers {
		all[key] = value
	}
	res := p.f.request(method, p.path, all, body)
	for _, cookie := range res.Result().Cookies() {
		if cookie.Name == inviteSessionCookie {
			p.cookie = cookie
			if cookie.MaxAge < 0 {
				p.cookie = nil
			}
		}
	}
	return res
}

// page checks a response's status and returns its HTML.
func (p *invitePage) page(res *httptest.ResponseRecorder, status int) string {
	p.f.t.Helper()
	if res.Code != status {
		p.f.t.Fatalf("%s -> %d, want %d: %s", p.path, res.Code, status, res.Body)
	}
	return res.Body.String()
}

func (p *invitePage) signIn(email string) {
	p.f.t.Helper()
	res := p.send(http.MethodPost, url.Values{"action": {"signin"}, "email": {email}, "password": {"secret"}}, nil)
	if res.Code != http.StatusSeeOther || res.Header().Get("Location") != p.path || p.cookie == nil {
		p.f.t.Fatalf("sign-in -> %d %q: %s", res.Code, res.Header().Get("Location"), res.Body)
	}
}

// join presses Join on the signed-in page and returns the response.
func (p *invitePage) join() *httptest.ResponseRecorder {
	p.f.t.Helper()
	proof := regexp.MustCompile(`name="proof" value="([^"]+)"`).FindStringSubmatch(p.page(p.send(http.MethodGet, nil, nil), 200))
	if len(proof) != 2 {
		p.f.t.Fatal("the signed-in page has no join form")
	}
	return p.send(http.MethodPost, url.Values{"action": {"join"}, "proof": {proof[1]}}, nil)
}

func (f *cliFixture) member(project, user string) bool {
	f.t.Helper()
	return f.count("select count(*) from orka.members where project_id=$1 and user_id=$2", project, user) == 1
}

func TestInvitePageJoinsInTheBrowser(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	carol, dana := newID(), newID()
	accounts := map[string]string{"alice@example.test": f.alice, "carol@example.test": carol}
	f.api.selfHostedSignIn = func(_ context.Context, email, password string) (string, string, error) {
		if id := accounts[email]; id != "" && password == "secret" {
			return id, email, nil
		}
		return "", "", &HTTPError{Status: 401, Message: "Invalid email or password"}
	}
	if instance := f.call(http.MethodGet, "/v2/instance", "", nil, 200); number(instance["browserJoin"]) != 1 {
		t.Fatalf("the invite page's browser join is not advertised: %v", instance)
	}
	// A project with knowledge roles has resource permissions. The page shows
	// the role, so it joins one as an updated desktop would.
	project := text(f.call(http.MethodPost, "/v2/projects", f.bob, Object{"name": `Roadmap & <notes>`, "knowledgeRoles": 1}, 200)["id"])
	t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", project); err != nil {
			t.Log(err)
		}
	})
	token := text(f.call(http.MethodPost, "/v2/invites", f.bob, Object{"projectId": project, "knowledgeRole": "consumer"}, 200)["token"])
	p := &invitePage{f: f, path: "/join/" + token}

	res := p.send(http.MethodGet, nil, nil)
	html := p.page(res, 200)
	if !strings.Contains(html, `name="action" value="signin"`) || !strings.Contains(html, "orka://join/"+token) ||
		!strings.Contains(html, "Join Roadmap &amp; &lt;notes&gt;") || strings.Contains(html, "<notes>") {
		t.Fatalf("signed-out page: %s", html)
	}
	// The forms post to the page, so it keeps its Origin header and sends
	// only the origin as a referrer, never the invite link.
	if res.Header().Get("Referrer-Policy") != "strict-origin" || !strings.Contains(html, `content="strict-origin"`) ||
		!strings.Contains(res.Header().Get("Content-Security-Policy"), "form-action 'self';") {
		t.Fatalf("page headers: %v", res.Header())
	}
	if res := p.send(http.MethodPut, nil, nil); res.Code != 405 || res.Header().Get("Allow") != "GET, HEAD, POST" {
		t.Fatalf("PUT -> %d %v", res.Code, res.Header())
	}
	p.page(p.send(http.MethodPost, nil, nil), 400)
	p.page(p.send(http.MethodPost, url.Values{"action": {"signin"}, "email": {"carol@example.test"}, "password": {"secret"}}, map[string]string{"Origin": "https://attacker.example"}), 403)
	if html := p.page(p.send(http.MethodPost, url.Values{"action": {"signin"}, "email": {"carol@example.test"}, "password": {"wrong"}}, nil), 200); !strings.Contains(html, "Invalid email or password.") || p.cookie != nil {
		t.Fatalf("a wrong password: %s", html)
	}

	p.signIn("carol@example.test")
	if p.cookie.Path != p.path || !p.cookie.HttpOnly || !p.cookie.Secure || p.cookie.SameSite != http.SameSiteLaxMode || p.cookie.MaxAge != 600 {
		t.Fatalf("sign-in cookie: %+v", p.cookie)
	}
	// The sign-in works only on this invite's page, and only for ten minutes.
	elsewhere := &invitePage{f: f, path: "/join/" + text(f.call(http.MethodPost, "/v2/invites", f.bob, Object{"projectId": project, "knowledgeRole": "consumer"}, 200)["token"]), cookie: p.cookie}
	stale := &invitePage{f: f, path: p.path, cookie: &http.Cookie{Name: inviteSessionCookie,
		Value: f.api.signSelfHostedToken("join:"+token, strings.Join([]string{carol, "carol@example.test", "verified", project, "1"}, "\t"))}}
	for _, other := range []*invitePage{elsewhere, stale} {
		if html := other.page(other.send(http.MethodGet, nil, nil), 200); !strings.Contains(html, `value="signin"`) || strings.Contains(html, "carol@example.test") {
			t.Fatalf("%s accepted another sign-in: %s", other.path, html)
		}
	}
	// Until they join, the app stays a choice.
	if html := p.page(p.send(http.MethodGet, nil, nil), 200); !strings.Contains(html, "Signed in as carol@example.test") || !strings.Contains(html, "join as a consumer") ||
		!strings.Contains(html, "orka://join/"+token) || !strings.Contains(html, `<textarea id="invite"`) {
		t.Fatalf("signed-in page: %s", html)
	}
	// A join needs the page's proof for the signed-in account.
	if html := p.page(p.send(http.MethodPost, url.Values{"action": {"join"}, "proof": {"forged"}}, nil), 403); !strings.Contains(html, "Sign in again to join.") || f.member(project, carol) {
		t.Fatalf("a forged proof: %s", html)
	}
	p.signIn("carol@example.test")
	// Nor does another account's proof, with this account's sign-in.
	proof := regexp.MustCompile(`name="proof" value="([^"]+)"`).FindStringSubmatch(p.page(p.send(http.MethodGet, nil, nil), 200))[1]
	alice := &invitePage{f: f, path: p.path}
	alice.signIn("alice@example.test")
	if html := alice.page(alice.send(http.MethodPost, url.Values{"action": {"join"}, "proof": {proof}}, nil), 403); !strings.Contains(html, "Sign in again to join.") || f.member(project, f.alice) || f.member(project, carol) {
		t.Fatalf("another account's proof: %s", html)
	}
	if res := p.join(); res.Code != http.StatusSeeOther || res.Header().Get("Location") != p.path || !f.member(project, carol) {
		t.Fatalf("join -> %d: %s", res.Code, res.Body)
	}
	html = p.page(p.send(http.MethodGet, nil, nil), 200)
	if !strings.Contains(html, "You’re a member of Roadmap &amp; &lt;notes&gt;") || !strings.Contains(html, "You’re a consumer") ||
		!strings.Contains(html, "Assistants can reach this project") || !strings.Contains(html, `href="/hosted-mcp/connections"`) || !strings.Contains(html, project) ||
		strings.Contains(html, "orka://join/") {
		t.Fatalf("joined page: %s", html)
	}
	if html := p.page(p.send(http.MethodPost, url.Values{"action": {"signout"}}, nil), http.StatusSeeOther); p.cookie != nil {
		t.Fatalf("sign out: %s", html)
	}
	if html := p.page(p.send(http.MethodGet, nil, nil), 410); !strings.Contains(html, inviteUsed) || strings.Contains(html, `value="signin"`) {
		t.Fatalf("a used invite: %s", html)
	}
	if html := p.page(p.send(http.MethodPost, url.Values{"action": {"signin"}, "email": {"carol@example.test"}, "password": {"secret"}}, nil), 410); p.cookie != nil {
		t.Fatalf("signing in on a used invite: %s", html)
	}

	// After the Owner turns assistant access off, the page says whom to ask.
	f.exec("update orka.hosted_mcp_project_access set enabled=false,changed_at=now() where project_id=$1", project)
	member := &invitePage{f: f, path: "/join/" + text(f.call(http.MethodPost, "/v2/invites", f.bob, Object{"projectId": project, "knowledgeRole": "contributor"}, 200)["token"])}
	member.signIn("carol@example.test")
	// A member sees the project without joining again, and the invite stays usable.
	if html := member.page(member.send(http.MethodGet, nil, nil), 200); !strings.Contains(html, "You’re a consumer") || !strings.Contains(html, "Ask the project’s Owner to turn on assistant access") {
		t.Fatalf("a member's page: %s", html)
	}
	member.cookie = nil
	member.page(member.send(http.MethodGet, nil, nil), 200)

	// An invite sent to an email address needs that account's verified email.
	f.api.Environment = map[string]string{"SMTP_HOST": "smtp.example.test", "SMTP_FROM": "orka@example.test"}
	var bound string
	if _, err := f.store.transaction(t.Context(), func(q *Queries) any {
		bound = text(field(f.api.createInvite(q, f.bob, project, "dana@example.test", "consumer"), "token"))
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	other := &invitePage{f: f, path: "/join/" + bound}
	other.signIn("alice@example.test")
	if html := other.page(other.join(), 403); !strings.Contains(html, "This invite was sent to dana@example.test. Sign in with that verified email address to join.") || f.member(project, f.alice) {
		t.Fatalf("another account's join: %s", html)
	}
	// Signing in through the account service, an unverified email can't
	// accept it and a verified one can.
	verified, returned := false, true
	accountService := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/token" || r.URL.Query().Get("grant_type") != "password" {
			http.NotFound(w, r)
			return
		}
		user := Object{"id": dana, "email": "dana@example.test", "email_confirmed_at": nil}
		if verified {
			user["email_confirmed_at"] = "2026-12-01T00:00:00Z"
		}
		if !returned {
			delete(user, "email")
		}
		_, _ = w.Write(jsonBytes(Object{"user": user}))
	}))
	t.Cleanup(accountService.Close)
	f.api.selfHostedSignIn, f.api.AuthURL = nil, accountService.URL
	recipient := &invitePage{f: f, path: other.path}
	recipient.signIn("dana@example.test")
	recipient.page(recipient.join(), 403)
	if f.member(project, dana) {
		t.Fatal("an unverified email accepted an invite sent to it")
	}
	// Only the email the service returns is verified, never the one typed.
	verified, returned = true, false
	recipient.signIn("dana@example.test")
	recipient.page(recipient.join(), 403)
	if f.member(project, dana) {
		t.Fatal("a typed email accepted an invite sent to it")
	}
	returned = true
	recipient.signIn("dana@example.test")
	if res := recipient.join(); res.Code != http.StatusSeeOther || !f.member(project, dana) {
		t.Fatalf("a verified email's join -> %d: %s", res.Code, res.Body)
	}

	// Once the project is archived, a member's page no longer shows it.
	archived := &invitePage{f: f, path: "/join/" + text(f.call(http.MethodPost, "/v2/invites", f.bob, Object{"projectId": project, "knowledgeRole": "consumer"}, 200)["token"])}
	archived.signIn("dana@example.test")
	archived.page(archived.send(http.MethodGet, nil, nil), 200)
	f.exec("update orka.projects set archived_at=now() where id=$1", project)
	if html := archived.page(archived.send(http.MethodGet, nil, nil), 410); !strings.Contains(html, "This project is archived") || strings.Contains(html, "You’re a member") {
		t.Fatalf("an archived project's page: %s", html)
	}
}
