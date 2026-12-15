package server

import (
	"context"
	"html"
	"net/http"
	"net/http/httptest"
	"net/url"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"
)

// consentedAt returns when the connection's owner last confirmed its projects.
func (f *cliFixture) consentedAt(connection string) time.Time {
	f.t.Helper()
	var at time.Time
	if err := f.store.Pool.QueryRow(f.t.Context(), "select consented_at from orka.hosted_mcp_connections where id=$1", connection).Scan(&at); err != nil {
		f.t.Fatal(err)
	}
	return at
}

// extraProject stores a project of owner with Hosted MCP team access on or off.
func (f *cliFixture) extraProject(owner string, enabled bool) string {
	f.t.Helper()
	id := newID()
	f.exec("insert into orka.projects(id,name,created_by) values($1,'Extra project',$2)", id, owner)
	f.t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", id); err != nil {
			f.t.Log(err)
		}
	})
	f.exec("insert into orka.members values($1,$2,'owner')", id, owner)
	f.exec("insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,$2,now()-interval '1 hour')", id, enabled)
	return id
}

func TestDashboardChoosesAConnectionsProjects(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	connections := dashboardBridgePrefix + hostedMCPConnectionsPath
	update := func(user, connection string, projects any, status int) Object {
		t.Helper()
		return f.call(http.MethodPost, connections, user, Object{"action": "update_projects", "id": connection, "projectIds": projects}, status)
	}
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	credential := f.signIn(access)
	sorted := func(ids ...string) []string { return slices.Sorted(slices.Values(ids)) }
	granted := func(want ...string) {
		t.Helper()
		if grant := stringsOf(field(f.alive(credential, 200)["grant"], "projectIds")); !slices.Equal(grant, sorted(want...)) {
			t.Fatalf("thencee grant %v, want %v", grant, want)
		}
		if len(want) == 0 {
			// Without a project, the connection offers no team tools.
			return
		}
		listed := []string{}
		structured, _, _ := f.tool(access, "list_projects", Object{})
		for _, project := range array(structured["items"]) {
			listed = append(listed, text(field(project, "id")))
		}
		if !slices.Equal(sorted(listed...), sorted(want...)) {
			t.Fatalf("list_projects %v, want %v", listed, want)
		}
	}
	granted(f.project)

	// The list offers every project the account can choose.
	list := f.call(http.MethodGet, connections, f.alice, nil, 200)
	if _, err := ValidateContract("hostedMCPConnectionList", list); err != nil {
		t.Fatalf("connections list: %v", err)
	}
	offered := []string{}
	for _, project := range array(list["projects"]) {
		offered = append(offered, text(field(project, "id")))
	}
	if !slices.Equal(sorted(offered...), sorted(f.project, f.otherProject)) {
		t.Fatalf("projects offered for connections: %v", offered)
	}

	// The Dashboard sends the complete list the person confirmed. It replaces
	// the connection's projects and counts as fresh consent, and thencee and
	// the assistant see the change on their next request.
	before := f.consentedAt(connection)
	body := Object{"action": "update_projects", "id": connection, "projectIds": []string{f.otherProject, strings.ToUpper(f.project)},
		"expectedProjectIds": []string{strings.ToUpper(f.project)}}
	if _, err := ValidateContract("hostedMCPConnectionProjectsUpdate", body); err != nil {
		t.Fatalf("update request: %v", err)
	}
	if updated := f.call(http.MethodPost, connections, f.alice, body, 200); !slices.Equal(stringsOf(updated["projectIds"]), []string{f.otherProject, f.project}) {
		t.Fatalf("update response: %v", updated)
	}
	if !f.consentedAt(connection).After(before) {
		t.Fatal("choosing projects did not renew consent")
	}
	granted(f.project, f.otherProject)
	savedAt := f.consentedAt(connection)
	body["projectIds"] = []string{f.project}
	f.call(http.MethodPost, connections, f.alice, body, 409)
	granted(f.project, f.otherProject)
	if !f.consentedAt(connection).Equal(savedAt) {
		t.Fatal("a stale save renewed consent")
	}
	update(f.alice, connection, []string{f.otherProject}, 200)
	granted(f.otherProject)

	// A project its Owner turns off and on again needs fresh consent: the
	// connection regains it only once the person chooses it again.
	for _, enabled := range []bool{false, true} {
		f.call(http.MethodPost, connections, f.bob, Object{"id": f.otherProject, "action": "set_project_access", "enabled": enabled}, 200)
	}
	granted()
	update(f.alice, connection, []string{f.otherProject}, 200)
	granted(f.otherProject)

	// A connection can't gain a project its owner can't grant. A refusal
	// changes nothing.
	consented := f.consentedAt(connection)
	archived := f.extraProject(f.alice, true)
	f.exec("update orka.projects set archived_at=now() where id=$1", archived)
	for _, project := range []string{archived, f.extraProject(f.alice, false), f.extraProject(f.bob, true), newID()} {
		if refused := update(f.alice, connection, []string{f.otherProject, project}, 400); refused["error"] != "Project is unavailable for hosted MCP" {
			t.Fatalf("an unavailable project: %v", refused)
		}
	}
	for _, malformed := range []any{nil, f.project, []string{f.project, f.project}, []string{f.project, strings.ToUpper(f.project)}, []string{"project"}, []any{1}} {
		if refused := update(f.alice, connection, malformed, 400); refused["error"] != "Invalid project list" {
			t.Fatalf("project list %v: %v", malformed, refused)
		}
		if _, err := ValidateContract("hostedMCPConnectionProjectsUpdate", Object{"action": "update_projects", "id": connection, "projectIds": malformed}); err == nil {
			t.Fatalf("the update contract accepts project list %v", malformed)
		}
	}
	tooMany := make([]string, 101)
	for i := range tooMany {
		tooMany[i] = newID()
	}
	if refused := update(f.alice, connection, tooMany, 400); refused["error"] != "Choose up to 100 team projects for this connection" {
		t.Fatalf("101 projects: %v", refused)
	}
	if refused := update(f.alice, connection, []string{}, 400); refused["error"] != "Choose at least one project, or revoke the connection" {
		t.Fatalf("no projects: %v", refused)
	}
	if !f.consentedAt(connection).Equal(consented) {
		t.Fatal("a refused update renewed consent")
	}
	granted(f.otherProject)

	// Only the connection's owner changes it, and only while it lasts.
	update(f.bob, connection, []string{f.otherProject}, 404)
	update(f.alice, newID(), []string{f.project}, 404)
	_, expired := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	f.exec("update orka.hosted_mcp_connections set expires_at=now()-interval '1 minute' where id=$1", expired)
	_, revoked := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	f.call(http.MethodPost, connections, f.alice, Object{"id": revoked, "action": "revoke"}, 200)
	for _, ended := range []string{expired, revoked} {
		if refused := update(f.alice, ended, []string{f.project}, 409); refused["error"] != "This connection has ended. Connect the assistant again." {
			t.Fatalf("an ended connection: %v", refused)
		}
	}
	// A connection whose client callback the server no longer allows can't be
	// used, so it has ended too.
	allowed := f.api.Settings.hostedMCP.redirectURIs
	f.api.Settings.hostedMCP.redirectURIs = nil
	if refused := update(f.alice, connection, []string{f.project}, 409); refused["error"] != "This connection has ended. Connect the assistant again." {
		t.Fatalf("a connection with a disallowed callback: %v", refused)
	}
	f.api.Settings.hostedMCP.redirectURIs = allowed
	if !f.consentedAt(connection).Equal(consented) {
		t.Fatal("an ended connection's update renewed consent")
	}
	granted(f.otherProject)

	// A connection to the Only me items can leave every team project, unless
	// it may propose updates, which need one.
	_, personal := f.connect(f.alice, []string{"context"}, []string{f.project}, true, false)
	if updated := update(f.alice, personal, []string{}, 200); len(array(updated["projectIds"])) != 0 {
		t.Fatalf("a personal connection without projects: %v", updated)
	}
	_, writer := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, true, true)
	if refused := update(f.alice, writer, []string{}, 400); refused["error"] != "Choose at least one team project to allow updates" {
		t.Fatalf("updates without a project: %v", refused)
	}
	// Choosing projects leaves the connection's data types, write grant, Only
	// me access and expiry as they were.
	grant := func() string {
		t.Helper()
		var row string
		if err := f.store.Pool.QueryRow(t.Context(), `select concat_ws(' ',data_types::text,write_granted,write_access_hash is not null,personal_cloud,expires_at,access_expires_at)
			from orka.hosted_mcp_connections where id=$1`, writer).Scan(&row); err != nil {
			t.Fatal(err)
		}
		return row
	}
	unchanged := grant()
	update(f.alice, writer, []string{f.otherProject, f.project}, 200)
	if after := grant(); after != unchanged {
		t.Fatalf("choosing projects changed the connection: %s, was %s", after, unchanged)
	}

	// The action stays on the Dashboard bridge.
	f.call(http.MethodPost, hostedMCPConnectionsPath, f.alice, body, 404)
}

func TestConnectionsPageChoosesProjects(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	f.api.selfHostedSignIn = func(_ context.Context, email, _ string) (string, string, error) {
		if email == "bob@self.test" {
			return f.bob, email, nil
		}
		return f.alice, email, nil
	}
	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	credential := f.signIn(access)
	granted := func(want ...string) {
		t.Helper()
		if grant := stringsOf(field(f.alive(credential, 200)["grant"], "projectIds")); !slices.Equal(grant, slices.Sorted(slices.Values(want))) {
			t.Fatalf("thencee grant %v, want %v", grant, want)
		}
	}
	signIn := func(email string) *httptest.ResponseRecorder {
		t.Helper()
		res := f.request(http.MethodPost, hostedMCPManagePath, map[string]string{"Content-Type": "application/x-www-form-urlencoded", "Origin": f.origin},
			url.Values{"action": {"signin"}, "email": {email}, "password": {"secret"}}.Encode())
		if res.Code != http.StatusSeeOther {
			t.Fatalf("connections sign-in -> %d", res.Code)
		}
		return res
	}
	// manageAs is a browser signed in to the connections page.
	manageAs := func(signedIn *httptest.ResponseRecorder) func(url.Values) (int, string) {
		return func(form url.Values) (int, string) {
			t.Helper()
			method, body := http.MethodGet, ""
			if form != nil {
				method, body = http.MethodPost, form.Encode()
			}
			req := map[string]string{"Origin": f.origin, "Content-Type": "application/x-www-form-urlencoded"}
			for _, cookie := range signedIn.Result().Cookies() {
				req["Cookie"] = cookie.Name + "=" + cookie.Value
			}
			rec := f.request(method, hostedMCPManagePath, req, body)
			return rec.Code, rec.Body.String()
		}
	}
	manage := manageAs(signIn("alice@self.test"))
	choices := regexp.MustCompile(`name="id" value="` + connection + `"><input type="hidden" name="proof" value="([^"]+)"><fieldset><legend>Team projects</legend>(.*?)</fieldset>`)

	// A live connection offers the projects its owner can choose, with its
	// current ones checked. The control is named for the connection.
	f.exec("update orka.hosted_mcp_connections set created_at='2026-12-01T12:00:00Z' where id=$1", connection)
	_, page := manage(nil)
	form := choices.FindStringSubmatch(page)
	if len(form) != 3 || !strings.Contains(form[2], `value="`+f.project+`" checked>`) || !strings.Contains(form[2], `value="`+f.otherProject+`">`) ||
		!strings.Contains(page, `<summary aria-label="Choose projects for CLI agent, connected Dec 1, 2026">Choose projects</summary>`) {
		t.Fatalf("the page offers no projects for the connection: %s", page)
	}
	choose := func(proof string, projects ...string) (int, string) {
		t.Helper()
		return manage(url.Values{"action": {"update_projects"}, "id": {connection}, "proof": {proof}, "projectId": projects})
	}
	// Saving needs the page's proof, and a refused choice says why and
	// changes nothing.
	before := f.consentedAt(connection)
	for _, refused := range []struct {
		proof, notice string
		projects      []string
	}{
		{"forged", "Could not update the connection's projects.", []string{f.otherProject}},
		{form[1], "Choose at least one project, or revoke the connection.", nil},
		{form[1], "Project is unavailable for hosted MCP.", []string{f.extraProject(f.alice, false)}},
	} {
		if code, page := choose(refused.proof, refused.projects...); code != 200 || !strings.Contains(page, `<div class="err" role="alert">`+html.EscapeString(refused.notice)+`</div>`) {
			t.Fatalf("%v -> %d: %s", refused.projects, code, page)
		}
	}
	// Another account's sign-in can't use the owner's proof.
	if code, page := manageAs(signIn("bob@self.test"))(url.Values{"action": {"update_projects"}, "id": {connection}, "proof": {form[1]}, "projectId": {f.otherProject}}); code != 200 ||
		!strings.Contains(page, html.EscapeString("Could not update the connection's projects.")) {
		t.Fatalf("another account's choice -> %d: %s", code, page)
	}
	granted(f.project)
	if !f.consentedAt(connection).Equal(before) {
		t.Fatal("a refused choice renewed consent")
	}
	// Saving replaces the connection's projects, as fresh consent.
	if code, page := choose(form[1], f.otherProject, f.project); code != http.StatusSeeOther {
		t.Fatalf("choosing projects -> %d: %s", code, page)
	}
	granted(f.project, f.otherProject)
	if !f.consentedAt(connection).After(before) {
		t.Fatal("choosing projects did not renew consent")
	}
	if _, page := manage(nil); !strings.Contains(choices.FindString(page), `value="`+f.otherProject+`" checked>`) {
		t.Fatalf("the page after choosing: %s", page)
	}

	// A connection whose client callback is no longer allowed, or whose
	// assistant access has ended, offers no choice.
	// The server refuses a post for either, whatever the page shows.
	ended := "This connection has ended. Connect the assistant again."
	allowed := f.api.Settings.hostedMCP.redirectURIs
	f.api.Settings.hostedMCP.redirectURIs = nil
	if _, page := manage(nil); choices.MatchString(page) || !strings.Contains(page, "Client callback no longer allowed") {
		t.Fatalf("a connection with a disallowed callback: %s", page)
	}
	if code, page := choose(form[1], f.project); code != 200 || !strings.Contains(page, ended) {
		t.Fatalf("choosing for a connection with a disallowed callback -> %d: %s", code, page)
	}
	f.api.Settings.hostedMCP.redirectURIs = allowed
	granted(f.project, f.otherProject)
	f.exec("update orka.hosted_mcp_connections set expires_at=now()-interval '1 minute' where id=$1", connection)
	if _, page := manage(nil); choices.MatchString(page) || !strings.Contains(page, "MCP access expired") {
		t.Fatalf("an ended connection: %s", page)
	}
	if code, page := choose(form[1], f.project); code != 200 || !strings.Contains(page, ended) {
		t.Fatalf("choosing for an ended connection -> %d: %s", code, page)
	}
	granted(f.project, f.otherProject)
}
