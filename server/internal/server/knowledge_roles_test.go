package server

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

const (
	knowledgeRoleOrigin   = "https://api.example.test"
	knowledgeRoleCallback = "https://agent.example.test/callback"
)

// knowledgeRoleFixture is the managed API with Hosted MCP turned on.
type knowledgeRoleFixture struct{ oneSpaceFixture }

func newKnowledgeRoleFixture(t *testing.T) knowledgeRoleFixture {
	t.Helper()
	f := newOneSpaceFixture(t)
	settings := f.api.Settings
	settings.PublicURL = knowledgeRoleOrigin
	hosted, err := loadHostedMCPSettings("true", "", knowledgeRoleCallback, "", settings)
	if err != nil {
		t.Fatal(err)
	}
	settings.hostedMCP = hosted
	// A full grant then includes thencee sign-in, which the frozen contract lists.
	if err := configureCLILogin(&settings, "true"); err != nil {
		t.Fatal(err)
	}
	f.api = NewAPI(f.store, settings, "")
	f.api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	return knowledgeRoleFixture{f}
}

func (f knowledgeRoleFixture) cleanup(sql string, args ...any) {
	f.t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.WithoutCancel(f.t.Context()), sql, args...); err != nil {
			f.t.Log(err)
		}
	})
}

// project creates a project the way an updated desktop does, which asks for
// knowledge roles.
func (f knowledgeRoleFixture) project(owner, name string) string {
	id := text(f.request(http.MethodPost, "/v2/projects", owner, Object{"name": name, "knowledgeRoles": 1}, 200)["id"])
	f.cleanup("delete from orka.projects where id=$1", id)
	return id
}

// legacyProject is a project created before knowledge roles.
func (f knowledgeRoleFixture) legacyProject(owner, name string, governed, rolePolicies bool) string {
	var id string
	f.run(func(q *Queries) { id, _ = f.store.createProject(q, owner, name, governed, nil, nil, rolePolicies) })
	f.cleanup("delete from orka.projects where id=$1", id)
	return id
}

func (f knowledgeRoleFixture) seat(project, user, role string, knowledgeRole any) {
	f.run(func(q *Queries) {
		q.Exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,$3,$4)", project, user, role, knowledgeRole)
	})
}

func (f knowledgeRoleFixture) projectRow(user, project string) Object {
	f.t.Helper()
	for _, row := range array(f.requestAny(http.MethodGet, "/v2/projects", user, nil, 200)) {
		if field(row, "id") == project {
			return object(row)
		}
	}
	f.t.Fatalf("%s is not listed for %s", project, user)
	return nil
}

func (f knowledgeRoleFixture) revision(user, project string) int64 {
	f.t.Helper()
	return number(f.governance(user, "catalog", Object{"projectId": project}, 200)["policyRevision"])
}

// plan inserts an accepted plan.
func (f knowledgeRoleFixture) plan(project, owner, content string) Object {
	return f.item(project, owner, "plan", content)
}

// item inserts an accepted item of a kind.
func (f knowledgeRoleFixture) item(project, owner, kind, content string) Object {
	var item Object
	f.run(func(q *Queries) {
		body := []byte(content)
		hash := f.store.putBlob(q, project, body)
		q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, hash, len(body))
		revision := q.One("update orka.projects set revision=revision+1 where id=$1 returning revision", project)["revision"]
		item = Object{"projectId": project, "resourceId": newID(), "kind": kind, "source": "codex", "logicalPath": "codex/" + newID() + ".md",
			"title": "Release " + kind, "owner": owner, "updatedBy": owner, "updatedAt": stamp(), "revision": revision, "deleted": false,
			"files": []Object{{"path": "content.md", "hash": hash, "size": len(body), "executable": false}}}
		q.Exec("insert into orka.resources values($1,$2,$3,$4)", project, item["resourceId"], revision, item)
		q.Exec("insert into orka.snapshots values($1,$2,$3,$4)", project, item["resourceId"], revision, item)
	})
	return item
}

// refusal runs fn in a transaction and returns its refusal, if any.
func (f knowledgeRoleFixture) refusal(fn func(*Queries)) *HTTPError {
	f.t.Helper()
	_, err := f.store.transaction(f.t.Context(), func(q *Queries) any { fn(q); return nil })
	var failure *HTTPError
	if err != nil && !errors.As(err, &failure) {
		f.t.Fatal(err)
	}
	return failure
}

func (f knowledgeRoleFixture) refused(failure *HTTPError, status int, code, message string) {
	f.t.Helper()
	if failure == nil || failure.Status != status || failure.Code != code || failure.Message != message {
		f.t.Fatalf("refusal = %+v, want %d %q %q", failure, status, code, message)
	}
}

// at sends a request to the API's public origin, as Hosted MCP requires.
func (f knowledgeRoleFixture) at(method, path, user, contentType, body string, status int) (*httptest.ResponseRecorder, Object) {
	f.t.Helper()
	r := httptest.NewRequestWithContext(f.t.Context(), method, knowledgeRoleOrigin+path, strings.NewReader(body))
	if user != "" {
		r.Header.Set("Authorization", "Bearer "+user)
	}
	if contentType != "" {
		r.Header.Set("Content-Type", contentType)
	}
	if strings.HasPrefix(path, dashboardBridgePrefix) {
		r.Header.Set("X-Orka-Dashboard-Key", f.api.Settings.dashboardKey)
	}
	res := httptest.NewRecorder()
	f.api.ServeHTTP(res, r)
	if res.Code != status {
		f.t.Fatalf("%s %s status %d, want %d: %s", method, path, res.Code, status, res.Body)
	}
	if res.Body.Len() == 0 || status == http.StatusSeeOther {
		return res, nil
	}
	parsed, err := decode(res.Body.Bytes())
	if err != nil {
		f.t.Fatal(err)
	}
	return res, object(parsed)
}

// connect approves a Hosted MCP connection to user's project and returns its
// access token.
func (f knowledgeRoleFixture) connect(user, project string, types ...string) string {
	f.t.Helper()
	f.run(func(q *Queries) {
		q.Exec("insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,now()-interval '1 minute') on conflict(project_id) do nothing", project)
	})
	_, registered := f.at(http.MethodPost, hostedMCPOAuthPrefix+"register", "", "application/json", string(jsonBytes(Object{
		"client_name": "Knowledge roles " + newID(), "redirect_uris": []string{knowledgeRoleCallback}, "token_endpoint_auth_method": "none",
	})), 201)
	client := text(registered["client_id"])
	f.cleanup("delete from orka.hosted_mcp_clients where id=$1", client)
	f.cleanup("delete from orka.hosted_mcp_connections where client_id=$1", client)
	verifier := strings.Repeat("k", 43)
	sum := sha256.Sum256([]byte(verifier))
	resource := knowledgeRoleOrigin + hostedMCPPath
	query := url.Values{"client_id": {client}, "redirect_uri": {knowledgeRoleCallback}, "response_type": {"code"}, "resource": {resource},
		"state": {"roles"}, "code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])}}
	redirect, _ := f.at(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), "", "", "", http.StatusSeeOther)
	location, _ := url.Parse(redirect.Header().Get("Location"))
	_, approved := f.at(http.MethodPost, dashboardBridgePrefix+hostedMCPAuthorizationPath, user, "application/json", string(jsonBytes(Object{
		"transaction": location.Query().Get("transaction"), "decision": "approve", "projectIds": []string{project}, "dataTypes": types, "personalCloud": false,
	})), 200)
	callback, _ := url.Parse(text(approved["redirectUrl"]))
	form := url.Values{"grant_type": {"authorization_code"}, "client_id": {client}, "resource": {resource},
		"code": {callback.Query().Get("code")}, "code_verifier": {verifier}, "redirect_uri": {knowledgeRoleCallback}}
	_, token := f.at(http.MethodPost, hostedMCPOAuthPrefix+"token", "", "application/x-www-form-urlencoded", form.Encode(), 200)
	return text(token["access_token"])
}

// mcp returns a JSON-RPC result, or the error of a refused request.
func (f knowledgeRoleFixture) mcp(token, method string, params Object) Object {
	f.t.Helper()
	_, response := f.at(http.MethodPost, hostedMCPPath, token, "application/json", string(jsonBytes(Object{"jsonrpc": "2.0", "id": 1, "method": method, "params": params})), 200)
	if failure := object(response["error"]); failure != nil {
		return failure
	}
	return object(response["result"])
}

func (f knowledgeRoleFixture) tool(token, name string, args Object) Object {
	f.t.Helper()
	return f.mcp(token, "tools/call", Object{"name": name, "arguments": args})
}

func TestKnowledgeRolesCapabilityNewProjectsAndWireFields(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, member := newID(), newID()
	selfHosted := NewAPI(f.store, AuthSettings{Mode: "self-hosted"}, "")
	selfHosted.Authenticate = f.api.Authenticate
	for _, edition := range []oneSpaceFixture{f.oneSpaceFixture, {f.t, f.store, selfHosted}} {
		instance := edition.request(http.MethodGet, "/v2/instance", "", nil, 200)
		capabilities := edition.request(http.MethodGet, "/v2/projects/capabilities", owner, nil, 200)
		if number(field(instance["invites"], "knowledgeRoles")) != 1 || number(capabilities["knowledgeRoles"]) != 1 {
			t.Fatalf("%s edition: instance %v, capabilities %v", edition.api.Settings.Mode, instance, capabilities)
		}
	}

	// Projects start with knowledge roles only when the client asks, so an
	// older desktop can still invite people to a project it just created.
	for _, body := range []Object{{"name": "Older desktop", "requestId": newID()}, {"name": "Governed", "governance": 1, "rolePolicies": 1, "requestId": newID()}} {
		id := text(f.request(http.MethodPost, "/v2/projects", owner, body, 200)["id"])
		f.cleanup("delete from orka.projects where id=$1", id)
		if row := f.projectRow(owner, id); row["knowledgeRoles"] != false || row["knowledgeRole"] != nil || row["rolePolicies"] == nil {
			t.Fatalf("a project created without knowledgeRoles must keep role policies: %v", row)
		}
		f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": id}, 200)
		// A retry that adds the flag returns the project as it was first
		// created, unless the flag changes the governance it asks for.
		retry := merge(body, Object{"knowledgeRoles": 1})
		if body["governance"] == nil {
			f.request(http.MethodPost, "/v2/projects", owner, retry, 409)
			continue
		}
		if replay := f.request(http.MethodPost, "/v2/projects", owner, retry, 200); replay["id"] != id || f.projectRow(owner, id)["knowledgeRoles"] != false {
			t.Fatalf("a retry changed the project: %v", replay)
		}
	}
	for _, value := range []any{true, false, 0, 2, "1"} {
		f.request(http.MethodPost, "/v2/projects", owner, Object{"name": "Invalid", "knowledgeRoles": value}, 400)
	}

	project := f.project(owner, "Converted from the start")
	// The flag asks for governance whatever governance says.
	governed := text(f.request(http.MethodPost, "/v2/projects", owner, Object{"name": "Governed", "governance": 1, "rolePolicies": 1, "knowledgeRoles": 1}, 200)["id"])
	f.cleanup("delete from orka.projects where id=$1", governed)
	stored := func(id string) Object {
		var row Object
		f.run(func(q *Queries) {
			row = q.One("select governed,policy,policy_revision,role_policies,knowledge_roles from orka.projects where id=$1", id)
		})
		return row
	}
	if row := stored(project); Canonical(row) != Canonical(stored(governed)) || Canonical(row["policy"]) != Canonical(defaultProjectRules()) {
		t.Fatalf("a project that asks for knowledge roles is not governed: %v", row)
	}
	f.seat(project, member, "member", "consumer")
	legacy := f.legacyProject(owner, "Before knowledge roles", false, true)
	f.seat(legacy, member, "member", "contributor")
	if row := f.projectRow(owner, project); row["knowledgeRoles"] != true || row["knowledgeRole"] != "contributor" || row["rolePolicies"] == nil {
		t.Fatalf("a project asked to use knowledge roles must start converted, with its Owner contributing and role policies kept: %v", row)
	}
	if row := f.projectRow(member, project); row["knowledgeRole"] != "consumer" {
		t.Fatalf("member row: %v", row)
	}
	// An older desktop cannot change the role policies of a converted project.
	const older = "This project now uses knowledge roles. Update Orka to change who can publish."
	if refused := f.governance(owner, "migration-preview", Object{"projectId": project}, 422); refused["error"] != older {
		t.Fatalf("migration preview: %v", refused)
	}
	saved := f.governance(owner, "save-role-policy", Object{"projectId": project, "expectedPolicyRevision": f.revision(owner, project), "operationId": newID(), "policies": defaultRolePolicies()}, 422)
	if saved["error"] != older {
		t.Fatalf("role policy save: %v", saved)
	}
	// A role stored before the conversion has no effect and is not shown.
	if row := f.projectRow(member, legacy); row["knowledgeRoles"] != false || row["knowledgeRole"] != nil {
		t.Fatalf("an unconverted project shows a role: %v", row)
	}

	catalog := f.governance(owner, "catalog", Object{"projectId": project}, 200)
	roles := map[string]any{}
	for _, row := range array(catalog["members"]) {
		roles[text(field(row, "id"))] = field(row, "knowledgeRole")
	}
	if catalog["knowledgeRole"] != "contributor" || catalog["knowledgeRoles"] != true || roles[owner] != "contributor" || roles[member] != "consumer" {
		t.Fatalf("catalog roles: %v %v", catalog, roles)
	}
	for _, row := range array(f.governance(owner, "catalog", Object{"projectId": legacy}, 200)["members"]) {
		if value, present := object(row)["knowledgeRole"]; !present || value != nil {
			t.Fatalf("an unconverted catalog shows a role: %v", row)
		}
	}

	reader := Reader{f.store, member, knowledgeRoleOrigin}
	permissions, err := reader.run(t.Context(), "get_permissions", Object{"projectId": project})
	if err != nil || field(permissions, "knowledgeRole") != "consumer" {
		t.Fatalf("get_permissions: %v %v", permissions, err)
	}
	listed, err := reader.run(t.Context(), "list_team_members", Object{"projectId": project})
	if err != nil || len(array(field(listed, "members"))) != 2 {
		t.Fatalf("list_team_members: %v %v", listed, err)
	}
	for _, row := range array(field(listed, "members")) {
		if field(row, "knowledgeRole") != roles[text(field(row, "id"))] {
			t.Fatalf("list_team_members role: %v", row)
		}
	}

	token := f.connect(member, project, "context")
	items := array(field(f.tool(token, "list_projects", Object{})["structuredContent"], "items"))
	if len(items) != 1 || field(items[0], "knowledgeRole") != "consumer" {
		t.Fatalf("Hosted MCP list_projects: %v", items)
	}
	members := array(field(f.tool(token, "list_team_members", Object{"projectId": project})["structuredContent"], "members"))
	for _, row := range members {
		if field(row, "knowledgeRole") != roles[text(field(row, "id"))] {
			t.Fatalf("Hosted MCP list_team_members role: %v", row)
		}
	}
	if len(members) != 2 {
		t.Fatalf("Hosted MCP list_team_members: %v", members)
	}
}

func TestKnowledgeRolesAccessMatrix(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, contributor, consumer := newID(), newID(), newID()
	project := f.project(owner, "Access matrix")
	f.seat(project, contributor, "member", "contributor")
	f.seat(project, consumer, "member", "consumer")
	modes := []string{"hidden", "read", "suggest", "publish"}
	items := map[string]string{}
	f.run(func(q *Queries) {
		for _, mode := range modes {
			items[mode] = newID()
			for _, user := range []string{contributor, consumer} {
				f.store.setRule(q, project, items[mode], user, Object{"mode": mode, "canShare": false})
			}
		}
	})
	lowest := func(a, b string) string {
		if accessRanks[a] < accessRanks[b] {
			return a
		}
		return b
	}
	check := func(user string, resource Object, mode, create string) {
		t.Helper()
		var access Object
		f.run(func(q *Queries) { access = f.store.access(q, user, project, resource) })
		if access["mode"] != mode || access["create"] != create || access["governed"] != true {
			t.Fatalf("%s on %v: %v, want %s/%s", user, resource, access, mode, create)
		}
	}
	for _, category := range policyClasses {
		kind, path := category, "knowledge/"+newID()+".md"
		if category == "instructions" {
			kind, path = "memory", "instructions/AGENTS.md"
		}
		resource := func(id string) Object {
			return Object{"resourceId": id, "kind": kind, "source": "shared", "logicalPath": path}
		}
		check(owner, resource(newID()), "publish", "publish")
		check(contributor, resource(newID()), "publish", "publish")
		check(consumer, resource(newID()), "read", "hidden")
		// A rule on an item caps the role; it never raises it.
		for _, mode := range modes {
			check(contributor, resource(items[mode]), mode, "publish")
			check(consumer, resource(items[mode]), lowest(mode, "read"), "hidden")
		}
	}
	// Sync and sharing refusals keep their messages. Only a consumer's write
	// refusal has the code.
	plan := Object{"resourceId": newID(), "kind": "plan", "source": "codex", "logicalPath": "codex/plan.md"}
	const publishing, denied = "Publishing requires permission; save a draft or submit a suggestion", "Resource access denied"
	f.refused(f.refusal(func(q *Queries) { f.store.requireAccess(q, consumer, project, plan, "publish", true) }), 403, knowledgeRoleConsumer, publishing)
	f.refused(f.refusal(func(q *Queries) { f.store.requireAccess(q, consumer, project, plan, "suggest", true) }), 403, knowledgeRoleConsumer, denied)
	f.refused(f.refusal(func(q *Queries) {
		f.store.requireAccess(q, consumer, project, Object{"resourceId": items["hidden"], "kind": "plan"}, "read", false)
	}), 403, "", denied)
	suggested := Object{"resourceId": items["suggest"], "kind": "plan", "source": "codex", "logicalPath": "codex/plan.md"}
	f.refused(f.refusal(func(q *Queries) { f.store.requireAccess(q, contributor, project, suggested, "publish", false) }), 403, "", publishing)
	if failure := f.refusal(func(q *Queries) { f.store.requireAccess(q, contributor, project, suggested, "suggest", false) }); failure != nil {
		t.Fatalf("a contributor under a rule that suggests can suggest: %v", failure)
	}
	// So do the desktop's publish and its fallback to a suggestion.
	device, body := newID(), []byte("# Consumer plan\n")
	var file Object
	f.run(func(q *Queries) {
		f.store.device(q, consumer, device, "Fixture", nil)
		hash := f.store.putBlob(q, project, body)
		q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, hash, len(body))
		q.Exec("insert into orka.blob_uploads values($1,$2,$3)", project, hash, consumer)
		file = Object{"path": "content.md", "hash": hash, "size": len(body), "executable": false}
	})
	for path, message := range map[string]string{"/v2/sync/push": publishing, "/v2/sharing/selected": denied} {
		id := newID()
		refused := f.request(http.MethodPost, path, consumer, Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": 0, "resource": Object{
			"resourceId": id, "kind": "plan", "source": "codex", "logicalPath": "codex/" + id + ".md", "title": "Consumer plan", "deleted": false, "files": []any{file},
		}}, 403)
		if refused["error"] != message || refused["code"] != knowledgeRoleConsumer {
			t.Fatalf("%s: %v", path, refused)
		}
	}

	// A project whose Owner has not converted it keeps role policies, even
	// for a seat invited with a role.
	legacy := f.legacyProject(owner, "Role policies", false, true)
	f.seat(legacy, consumer, "member", "consumer")
	var memory, planAccess Object
	f.run(func(q *Queries) {
		memory = f.store.access(q, consumer, legacy, Object{"resourceId": newID(), "kind": "memory", "source": "shared", "logicalPath": "knowledge/a.md"})
		planAccess = f.store.access(q, consumer, legacy, plan)
	})
	if memory["mode"] != "read" || planAccess["mode"] != "publish" || planAccess["create"] != "publish" {
		t.Fatalf("an unconverted project lost its role policies: %v %v", memory, planAccess)
	}
}

func TestKnowledgeRolesConversionClassifier(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner := newID()
	preview := func(project string) map[string]Object {
		t.Helper()
		seats := map[string]Object{}
		for _, seat := range array(f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 200)["seats"]) {
			seats[text(field(seat, "userId"))] = object(seat)
		}
		return seats
	}
	type expectation struct {
		name, classified, proposed string
		reasons                    Object
		gains, gainsRead           []string
		losesSuggest, deletesToday bool
		losesDelete                bool
		narrowed                   []string
	}
	expect := func(seat Object, e expectation) {
		t.Helper()
		got := expectation{
			name: e.name, classified: text(seat["classified"]), proposed: text(seat["proposed"]), reasons: object(seat["reasons"]),
			gains: stringsOf(seat["gainsPublishing"]), gainsRead: stringsOf(seat["gainsRead"]), losesSuggest: flag(seat["losesSuggest"]),
			deletesToday: flag(seat["deletesToday"]), losesDelete: flag(seat["losesDelete"]), narrowed: stringsOf(seat["narrowedItems"]),
		}
		if e.proposed == "" {
			e.proposed = e.classified
		}
		if got.classified != e.classified || got.proposed != e.proposed || Canonical(got.reasons) != Canonical(e.reasons) ||
			!slices.Equal(got.gains, e.gains) || !slices.Equal(got.gainsRead, e.gainsRead) || got.losesSuggest != e.losesSuggest || got.deletesToday != e.deletesToday || got.losesDelete != e.losesDelete ||
			!slices.Equal(got.narrowed, e.narrowed) {
			t.Fatalf("%s:\n got %+v\nwant %+v\nseat %v", e.name, got, e, seat)
		}
	}
	all := func(reason string) Object {
		return Object{"instructions": reason, "memory": reason, "skill": reason, "plan": reason, "session": reason}
	}
	categories := []string{"instructions", "memory", "skill", "plan", "session"}

	// Everyone publishes in a project without resource permissions.
	open := f.legacyProject(owner, "Ungoverned", false, false)
	member := newID()
	f.seat(open, member, "member", nil)
	expect(preview(open)[member], expectation{name: "ungoverned member", classified: "contributor", reasons: all("publish"), deletesToday: true, losesDelete: true})

	// Legacy rules: a project that reads, with member rules on top.
	legacy := f.legacyProject(owner, "Legacy rules", true, false)
	readOnly := Object{"mode": "read", "create": "hidden", "canShare": false}
	policy := Object{"env": Object{"mode": "read", "create": "suggest", "canShare": false}}
	for _, category := range categories {
		policy[category] = readOnly
	}
	reader, suggester, adder, envOnly, publisher, narrowed, contractor, removed := newID(), newID(), newID(), newID(), newID(), newID(), newID(), newID()
	item, gone := text(f.plan(legacy, owner, "# Item\n")["resourceId"]), text(f.plan(legacy, owner, "# Gone\n")["resourceId"])
	f.run(func(q *Queries) {
		q.Exec("update orka.projects set policy=$2 where id=$1", legacy, policy)
		rule := func(user, class, mode, create string) {
			q.Exec("insert into orka.member_policy values($1,$2,$3,$4)", legacy, user, class, Object{"mode": mode, "create": create, "canShare": false})
		}
		rule(suggester, "memory", "suggest", "suggest")
		rule(adder, "plan", "read", "publish")
		rule(envOnly, "env", "publish", "publish")
		rule(publisher, "skill", "publish", "publish")
		rule(contractor, "session", "hidden", "hidden")
		f.store.setRule(q, legacy, item, narrowed, Object{"mode": "publish", "canShare": false})
		q.Exec(`update orka.resources set payload=payload||'{"deleted":true}' where project_id=$1 and id=$2`, legacy, gone)
		f.store.setRule(q, legacy, gone, removed, Object{"mode": "publish", "canShare": false})
	})
	for _, user := range []string{reader, suggester, adder, envOnly, publisher, narrowed, contractor, removed} {
		f.seat(legacy, user, "member", nil)
	}
	seats := preview(legacy)
	expect(seats[reader], expectation{name: "reader", classified: "consumer", reasons: all("read"), gains: categories})
	expect(seats[suggester], expectation{name: "suggest only", classified: "consumer", reasons: merge(all("read"), Object{"memory": "suggest"}), gains: categories, losesSuggest: true})
	// Adding plans publishes the seat's own, and a rule that publishes an item
	// lets the seat delete it. Once converted, only Admins who contribute do.
	expect(seats[adder], expectation{name: "adds plans", classified: "contributor", reasons: merge(all("read"), Object{"plan": "create"}), gains: categories, deletesToday: true, losesDelete: true})
	expect(seats[envOnly], expectation{name: "ENV only", classified: "consumer", reasons: all("read"), gains: categories})
	if field(seats[envOnly]["access"], "env") != nil {
		t.Fatalf("the preview exposes retired permissions: %v", seats[envOnly])
	}
	expect(seats[publisher], expectation{name: "publishes skills", classified: "contributor", reasons: merge(all("read"), Object{"skill": "publish"}),
		gains: []string{"instructions", "memory", "plan", "session"}, deletesToday: true, losesDelete: true})
	expect(seats[narrowed], expectation{name: "publishes one item", classified: "consumer", reasons: all("read"), gains: categories, narrowed: []string{item}, deletesToday: true, losesDelete: true})
	// A deleted item can't be deleted again.
	if seat := seats[removed]; seat == nil || flag(seat["deletesToday"]) || flag(seat["losesDelete"]) {
		t.Fatalf("a rule that publishes a deleted item: %v", seat)
	}
	// Both roles read every category, so the Owner learns which ones a seat
	// was kept from.
	expect(seats[contractor], expectation{name: "sessions hidden", classified: "consumer", reasons: merge(all("read"), Object{"session": "hidden"}),
		gains: categories, gainsRead: []string{"session"}})

	// Role policies: the default Member gains memory and session publishing.
	// An Admin who deletes today can't as a consumer.
	defaults := f.legacyProject(owner, "Default role policies", false, true)
	writer := newID()
	f.seat(defaults, member, "member", nil)
	f.seat(defaults, writer, "admin", "consumer")
	seats = preview(defaults)
	expect(seats[member], expectation{name: "default Member", classified: "contributor",
		reasons: Object{"instructions": "read", "memory": "read", "skill": "publish", "plan": "publish", "session": "read"},
		gains:   []string{"instructions", "memory", "session"}})
	expect(seats[writer], expectation{name: "default Admin invited as consumer", classified: "contributor", proposed: "consumer", reasons: all("publish"), deletesToday: true, losesDelete: true})

	// Legacy rules let anyone who publishes delete. Once converted, only an
	// Admin who contributes does, whatever the seat's classification.
	publishing := f.legacyProject(owner, "Legacy rules that publish", true, false)
	contributing, consuming := newID(), newID()
	f.seat(publishing, contributing, "admin", nil)
	f.seat(publishing, consuming, "admin", "consumer")
	seats = preview(publishing)
	// deletesToday tells a client that choosing consumer here loses deletion.
	expect(seats[contributing], expectation{name: "Admin who publishes", classified: "contributor", reasons: all("publish"), deletesToday: true})
	expect(seats[consuming], expectation{name: "Admin who publishes, invited as consumer", classified: "contributor", proposed: "consumer", reasons: all("publish"), deletesToday: true, losesDelete: true})

	// Adding counts as contributing; reading does not. A role chosen when
	// the seat was invited is proposed instead of the classification.
	custom := f.legacyProject(owner, "Custom role policies", false, true)
	admin, invited := newID(), newID()
	f.run(func(q *Queries) {
		q.Exec("update orka.projects set role_policies=$2 where id=$1", custom, Object{
			"admin":  Object{"memory": "read", "session": "read", "plan": "read", "skill": "read"},
			"member": Object{"memory": "add", "session": "none", "plan": "read", "skill": "read"},
		})
	})
	f.seat(custom, member, "member", nil)
	f.seat(custom, admin, "admin", nil)
	f.seat(custom, invited, "member", "consumer")
	seats = preview(custom)
	adds := Object{"instructions": "create", "memory": "create", "skill": "read", "plan": "read", "session": "hidden"}
	// Adding reads only one's own items, so both roles newly read the rest.
	unread := []string{"instructions", "memory", "session"}
	expect(seats[member], expectation{name: "Member who adds", classified: "contributor", reasons: adds, gains: categories, gainsRead: unread})
	expect(seats[admin], expectation{name: "Admin who reads", classified: "consumer", reasons: all("read"), gains: categories})
	expect(seats[invited], expectation{name: "invited as consumer", classified: "contributor", proposed: "consumer", reasons: adds, gains: categories,
		gainsRead: unread})
}

// countingQueryer counts the statements a unit of work sends.
type countingQueryer struct {
	queryer
	statements int
}

func (c *countingQueryer) Query(ctx context.Context, sql string, args ...any) (pgx.Rows, error) {
	c.statements++
	return c.queryer.Query(ctx, sql, args...)
}

func (c *countingQueryer) Exec(ctx context.Context, sql string, args ...any) (pgconn.CommandTag, error) {
	c.statements++
	return c.queryer.Exec(ctx, sql, args...)
}

// A derived item gives every seat that can't read its source a hidden rule, so
// a project can hold thousands of rules that never let a seat delete. The
// preview must not read an item for them: its cost stays the same.
func TestKnowledgeRolesPreviewCostIgnoresRulesThatDontPublish(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, member := newID(), newID()
	project := f.legacyProject(owner, "Derived items", true, false)
	f.seat(project, member, "member", nil)
	// The Member reads, so no category lets them delete: every rule counts.
	policy := defaultProjectRules()
	for _, category := range []string{"instructions", "memory", "skill", "plan", "session"} {
		policy[category] = Object{"mode": "read", "create": "hidden", "canShare": false}
	}
	f.run(func(q *Queries) { q.Exec("update orka.projects set policy=$2 where id=$1", project, policy) })
	preview := func() (Object, int, time.Duration) {
		t.Helper()
		var seat Object
		var statements int
		var took time.Duration
		f.run(func(q *Queries) {
			counter := &countingQueryer{queryer: q.db}
			q.db = counter
			started := time.Now()
			result := f.store.knowledgeRoleAction(q, owner, project, f.store.projectAccess(q, project, owner), "knowledge-roles-preview", Object{"projectId": project})
			took, statements, seat = time.Since(started), counter.statements, object(array(field(result, "seats"))[0])
		})
		return seat, statements, took
	}
	_, before, _ := preview()
	// A third of the rules hide an item, a third read it and a third suggest.
	const rules = 3000
	f.run(func(q *Queries) {
		q.Exec(`with items as (select gen_random_uuid() as id,n from generate_series(1,$4::int) n),
			resources as (insert into orka.resources select $1,id,1,jsonb_build_object('resourceId',id,'kind','plan','source','codex',
				'logicalPath','codex/'||id||'.md','title','Derived','owner',$3::text,'deleted',false,'files','[]'::jsonb) from items)
			insert into orka.resource_access select $1,id,$2,jsonb_build_object('mode',(array['hidden','read','suggest'])[n%3+1],'canShare',false) from items`,
			project, member, owner, rules)
	})
	seat, after, took := preview()
	t.Logf("with %d rules that don't publish: %d statements in %v; without them: %d", rules, after, took, before)
	if after != before || len(stringsOf(seat["narrowedItems"])) != rules/3 || seat["deletesToday"] != false {
		t.Fatalf("%d rules that don't publish cost %d statements in %v, against %d without them: %v", rules, after, took, before, seat)
	}
}

// A Member without role policies deletes what they publish: their own plans
// when they may add plans, and an item whose rule publishes. A converted
// project lets only Admins who contribute delete, so the preview flags both.
func TestKnowledgeRolesPreviewCountsEveryDelete(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, adder, narrowed := newID(), newID(), newID()
	project := f.legacyProject(owner, "Legacy deletes", true, false)
	f.seat(project, adder, "member", nil)
	f.seat(project, narrowed, "member", nil)
	devices := map[string]string{adder: newID(), narrowed: newID()}
	policy := defaultProjectRules()
	for _, category := range []string{"instructions", "memory", "skill", "plan", "session"} {
		policy[category] = Object{"mode": "read", "create": "hidden", "canShare": false}
	}
	ownerPlans := []Object{f.plan(project, owner, "# One\n"), f.plan(project, owner, "# Two\n")}
	files := []Object{}
	f.run(func(q *Queries) {
		q.Exec("update orka.projects set policy=$2 where id=$1", project, policy)
		q.Exec("insert into orka.member_policy values($1,$2,'plan',$3)", project, adder, Object{"mode": "read", "create": "publish", "canShare": false})
		for user, device := range devices {
			f.store.device(q, user, device, "Fixture", nil)
		}
		for _, plan := range ownerPlans {
			f.store.setRule(q, project, text(plan["resourceId"]), narrowed, Object{"mode": "publish", "canShare": false})
		}
		for _, name := range []string{"a", "b"} {
			body := []byte("# Plan " + name + "\n")
			hash := f.store.putBlob(q, project, body)
			q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, hash, len(body))
			q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, hash, adder)
			files = append(files, Object{"path": "content.md", "hash": hash, "size": len(body), "executable": false})
		}
	})
	push := func(user string, resource Object, base any, status int) Object {
		t.Helper()
		return f.request(http.MethodPost, "/v2/sync/push", user, Object{"version": 2, "projectId": project, "id": newID(), "deviceId": devices[user], "baseRevision": base, "resource": resource}, status)
	}
	own := []Object{}
	for _, file := range files {
		id := newID()
		plan := Object{"resourceId": id, "kind": "plan", "source": "codex", "logicalPath": "codex/" + id + ".md", "title": "Plan", "deleted": false, "files": []any{file}}
		own = append(own, merge(plan, Object{"revision": field(field(push(adder, plan, 0, 200)["event"], "resource"), "revision")}))
	}
	deletion := func(user string, plan Object, status int) {
		t.Helper()
		push(user, merge(resourceInputOnly(plan), Object{"deleted": true, "files": []any{}}), plan["revision"], status)
	}
	deletion(adder, own[0], 200)
	deletion(narrowed, ownerPlans[0], 200)

	preview := f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 200)
	roles := []any{}
	for _, seat := range array(preview["seats"]) {
		if field(seat, "deletesToday") != true || field(seat, "losesDelete") != true {
			t.Fatalf("a Member who deletes today: %v", seat)
		}
		roles = append(roles, Object{"userId": field(seat, "userId"), "knowledgeRole": field(seat, "proposed")})
	}
	f.governance(owner, "knowledge-roles-confirm", Object{"projectId": project, "expectedPolicyRevision": preview["policyRevision"], "operationId": newID(),
		"conversionHash": preview["conversionHash"], "roles": roles}, 200)
	deletion(adder, own[1], 403)
	deletion(narrowed, ownerPlans[1], 403)
}

// Only its creator changes a session's original, so a rule that publishes a
// teammate's session doesn't let a seat delete it.
func TestKnowledgeRolesPreviewSkipsTeammateSessions(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, alice, bob := newID(), newID(), newID()
	project := f.legacyProject(owner, "Shared sessions", true, false)
	f.seat(project, alice, "member", nil)
	f.seat(project, bob, "member", nil)
	policy := defaultProjectRules()
	for _, category := range []string{"instructions", "memory", "skill", "plan", "session"} {
		policy[category] = Object{"mode": "read", "create": "hidden", "canShare": false}
	}
	session, device := f.item(project, alice, "session", "{\"turn\":1}\n"), newID()
	f.run(func(q *Queries) {
		q.Exec("update orka.projects set policy=$2 where id=$1", project, policy)
		f.store.setRule(q, project, text(session["resourceId"]), bob, Object{"mode": "publish", "canShare": false})
		f.store.device(q, bob, device, "Fixture", nil)
	})
	refused := f.request(http.MethodPost, "/v2/sync/push", bob, Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device,
		"baseRevision": session["revision"], "resource": merge(resourceInputOnly(session), Object{"deleted": true, "files": []any{}})}, 403)
	if refused["error"] != "Copy a teammate session before editing it" {
		t.Fatalf("Bob's deletion of Alice's session: %v", refused)
	}
	seats := map[any]any{}
	for _, seat := range array(f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 200)["seats"]) {
		seats[field(seat, "userId")] = seat
	}
	if seat := seats[bob]; field(seat, "deletesToday") != false || field(seat, "losesDelete") != false {
		t.Fatalf("a rule that publishes a teammate's session: %v", seat)
	}
}

func TestKnowledgeRolesPreviewAndConfirm(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, suggester, writer, joiner := newID(), newID(), newID(), newID()
	project := f.legacyProject(owner, "Reviewed project", true, false)
	f.seat(project, suggester, "member", nil)
	f.seat(project, writer, "member", nil)
	ruled := newID()
	f.run(func(q *Queries) {
		for _, category := range []string{"instructions", "memory", "skill", "session", "env"} {
			q.Exec("insert into orka.member_policy values($1,$2,$3,$4)", project, suggester, category, Object{"mode": "read", "create": "hidden", "canShare": false})
		}
		q.Exec("insert into orka.member_policy values($1,$2,'plan',$3)", project, suggester, Object{"mode": "suggest", "create": "suggest", "canShare": false})
		f.store.setRule(q, project, ruled, writer, Object{"mode": "read", "canShare": false})
	})
	invite := f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": project}, 200)
	confirm := func(user string, preview Object, roles []Object, status int) Object {
		t.Helper()
		return f.governance(user, "knowledge-roles-confirm", Object{"projectId": project, "expectedPolicyRevision": preview["policyRevision"],
			"operationId": newID(), "conversionHash": preview["conversionHash"], "roles": roles}, status)
	}
	roles := []Object{{"userId": suggester, "knowledgeRole": "consumer"}, {"userId": writer, "knowledgeRole": "contributor"}}

	f.governance(writer, "knowledge-roles-preview", Object{"projectId": project}, 403)
	preview := f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 200)
	confirm(writer, preview, roles, 403)
	// A join after the preview changes the members and the revision.
	f.request(http.MethodPost, "/v2/join", joiner, Object{"token": invite["token"]}, 200)
	confirm(owner, preview, append(slices.Clone(roles), Object{"userId": joiner, "knowledgeRole": "consumer"}), 409)
	stale := confirm(owner, merge(preview, Object{"policyRevision": f.revision(owner, project)}), roles, 409)
	if stale["error"] != "Members or permissions changed; review the conversion again" {
		t.Fatalf("a stale preview: %v", stale)
	}

	plan := f.plan(project, owner, "# Release\n")
	reader := Reader{f.store, suggester, knowledgeRoleOrigin}
	suggestion, err := reader.run(t.Context(), "update_plan", Object{"projectId": project, "requestId": newID(), "resourceId": plan["resourceId"], "expectedRevision": plan["revision"], "text": "# Release\nShip it.\n"})
	if err != nil || field(suggestion, "status") != "approval_required" {
		t.Fatalf("suggestion: %v %v", suggestion, err)
	}
	proposal := object(field(suggestion, "request"))
	access := f.governance(suggester, "request-access", Object{"projectId": project, "id": newID(), "class": "plan", "mode": "publish"}, 200)
	pending := f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": project}, 200)

	preview = f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 200)
	if len(array(preview["seats"])) != 3 || len(array(preview["pendingInvites"])) != 1 || field(array(preview["pendingInvites"])[0], "knowledgeRole") != nil ||
		len(array(preview["resourceRules"])) != 1 || field(array(preview["resourceRules"])[0], "resourceId") != ruled ||
		len(array(preview["accessRequests"])) != 1 || field(array(preview["accessRequests"])[0], "id") != access["id"] ||
		len(text(preview["conversionHash"])) != 64 || number(preview["policyRevision"]) != f.revision(owner, project) {
		t.Fatalf("preview: %v", preview)
	}
	for _, seat := range array(preview["seats"]) {
		want := map[string]string{suggester: "consumer", writer: "contributor", joiner: "contributor"}[text(field(seat, "userId"))]
		if field(seat, "proposed") != want || field(seat, "losesSuggest") != (want == "consumer") {
			t.Fatalf("seat: %v", seat)
		}
	}
	// The preview only reads, so it doesn't wait for a sync push that holds
	// the project row.
	push, err := f.store.Pool.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := push.Exec(t.Context(), "select id from orka.projects where id=$1 for update", project); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	request := httptest.NewRequestWithContext(ctx, http.MethodPost, "/v2/governance/action", strings.NewReader(string(jsonBytes(Object{
		"action": "knowledge-roles-preview", "input": Object{"projectId": project},
	}))))
	request.Header.Set("Authorization", "Bearer "+owner)
	request.Header.Set("X-Orka-Governance", "1")
	during := httptest.NewRecorder()
	f.api.ServeHTTP(during, request)
	cancel()
	if err := push.Rollback(t.Context()); err != nil {
		t.Fatal(err)
	}
	if during.Code != http.StatusOK || !strings.Contains(during.Body.String(), text(preview["conversionHash"])) {
		t.Fatalf("a preview during a sync push: %d %s", during.Code, during.Body)
	}
	for _, wrong := range [][]Object{
		roles,
		append(slices.Clone(roles), Object{"userId": joiner, "knowledgeRole": "consumer"}, Object{"userId": writer, "knowledgeRole": "consumer"}),
		append(slices.Clone(roles), Object{"userId": joiner, "knowledgeRole": "consumer"}, Object{"userId": owner, "knowledgeRole": "contributor"}),
		append(slices.Clone(roles), Object{"userId": newID(), "knowledgeRole": "consumer"}),
	} {
		if refused := confirm(owner, preview, wrong, 400); refused["error"] != "Choose a knowledge role for every current member" {
			t.Fatalf("wrong seats: %v", refused)
		}
	}

	// The Owner may choose a role other than the proposed one.
	roles = append(roles, Object{"userId": strings.ToUpper(joiner), "knowledgeRole": "consumer"})
	input := Object{"projectId": project, "expectedPolicyRevision": preview["policyRevision"], "operationId": newID(), "conversionHash": preview["conversionHash"], "roles": roles}
	converted := f.governance(owner, "knowledge-roles-confirm", input, 200)
	revision := number(preview["policyRevision"]) + 1
	if converted["knowledgeRoles"] != true || number(converted["policyRevision"]) != revision || len(array(converted["roles"])) != 3 {
		t.Fatalf("confirm: %v", converted)
	}
	if replay := f.governance(owner, "knowledge-roles-confirm", input, 200); Canonical(replay) != Canonical(converted) {
		t.Fatalf("replay: %v", replay)
	}
	f.governance(owner, "knowledge-roles-confirm", merge(input, Object{"roles": roles[:2]}), 409)
	if status := f.governance(owner, "policy-operation", Object{"projectId": project, "operationId": input["operationId"]}, 200); status["status"] != "committed" || number(status["policyRevision"]) != revision {
		t.Fatalf("reconcile: %v", status)
	}
	confirm(owner, preview, roles, 409)
	f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 409)

	for user, want := range map[string]string{owner: "contributor", suggester: "consumer", writer: "contributor", joiner: "consumer"} {
		if row := f.projectRow(user, project); row["knowledgeRole"] != want || row["knowledgeRoles"] != true || row["governed"] != true || row["rolePolicies"] == nil {
			t.Fatalf("%s after the conversion: %v", want, row)
		}
	}
	var rules []Object
	f.run(func(q *Queries) {
		rules = q.Rows("select class from orka.member_policy where project_id=$1 union all select 'item' from orka.resource_access where project_id=$1", project)
	})
	if len(rules) != 2 || !slices.ContainsFunc(rules, func(row Object) bool { return row["class"] == "env" }) {
		t.Fatalf("only ENV rules and rules on items stay: %v", rules)
	}
	if logs := array(f.governance(owner, "logs", Object{"projectId": project}, 200)["items"]); !slices.ContainsFunc(logs, func(row any) bool {
		return field(row, "action") == "permissions.knowledge_roles_converted" && field(row, "actor") == owner
	}) {
		t.Fatalf("logs: %v", logs)
	}
	// A pending role-less invite now joins as a consumer.
	if preview := f.request(http.MethodPost, "/v2/invites/preview", "", Object{"token": pending["token"]}, 200); preview["knowledgeRole"] != "consumer" {
		t.Fatalf("pending invite preview: %v", preview)
	}

	// The access request goes stale. The kept proposal can still be approved
	// by a contributor, although its author now only reads.
	listRequests := func(user string) map[any]Object {
		t.Helper()
		requests := map[any]Object{}
		for _, request := range array(f.requestAny(http.MethodPost, "/v2/governance/action", user, Object{"action": "requests", "input": Object{"projectId": project}}, 200)) {
			requests[field(request, "id")] = object(request)
		}
		return requests
	}
	if requests := listRequests(writer); requests[access["id"]] != nil || requests[proposal["id"]]["status"] != "pending" || requests[proposal["id"]]["canReview"] != true {
		t.Fatalf("writer's requests: %v", requests)
	}
	if requests := listRequests(owner); requests[access["id"]]["status"] != "stale" {
		t.Fatalf("owner's requests: %v", requests)
	}
	approved := f.governance(writer, "decide", Object{"projectId": project, "id": proposal["id"], "decision": "approve",
		"previewHash": proposal["previewHash"], "expectedPolicyRevision": revision}, 200)
	if approved["status"] != "approved" {
		t.Fatalf("approval: %v", approved)
	}
	_, err = reader.run(t.Context(), "update_plan", Object{"projectId": project, "requestId": newID(), "resourceId": plan["resourceId"], "expectedRevision": number(plan["revision"]) + 1, "text": "# Again\n"})
	var failure *HTTPError
	if !errors.As(err, &failure) || failure.Code != knowledgeRoleConsumer || failure.Message != knowledgeRoleConsumerWrite {
		t.Fatalf("a consumer suggested: %v", err)
	}
}

// Hosted MCP and the connector tell a consumer whom to ask to become a
// contributor: only the Owner changes an Admin's knowledge role. Anyone else
// keeps the older message.
func TestKnowledgeRolesConsumerWriteSaysWhomToAsk(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, admin, member := newID(), newID(), newID()
	converted, legacy := f.project(owner, "Consumers"), f.legacyProject(owner, "Readers", true, false)
	f.seat(converted, admin, "admin", "consumer")
	f.seat(converted, member, "member", "consumer")
	f.seat(legacy, member, "member", nil)
	policy := defaultProjectRules()
	policy["memory"] = Object{"mode": "read", "create": "hidden", "canShare": false}
	f.run(func(q *Queries) { q.Exec("update orka.projects set policy=$2 where id=$1", legacy, policy) })
	for _, tc := range []struct{ name, user, project, code, message string }{
		{"Admin consumer", admin, converted, knowledgeRoleConsumer, knowledgeRoleAdminConsumerWrite},
		{"Member consumer", member, converted, knowledgeRoleConsumer, knowledgeRoleConsumerWrite},
		{"Member who can't add memories", member, legacy, "", "Resource write access denied"},
	} {
		_, err := Reader{f.store, tc.user, knowledgeRoleOrigin}.run(t.Context(), "create_memory", Object{"projectId": tc.project, "requestId": newID(), "title": "Deploys", "text": "Deploy on Tuesdays."})
		var failure *HTTPError
		if !errors.As(err, &failure) || failure.Status != http.StatusForbidden || failure.Code != tc.code || failure.Message != tc.message {
			t.Errorf("%s: %v (%+v)", tc.name, err, failure)
		}
	}
}

func TestKnowledgeRoleChanges(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, admin, member, author, outsider := newID(), newID(), newID(), newID(), newID()
	project := f.project(owner, "Role changes")
	f.seat(project, admin, "admin", "contributor")
	f.seat(project, member, "member", "consumer")
	f.seat(project, author, "member", "contributor")
	change := func(user, target, role string, status int) Object {
		t.Helper()
		return f.governance(user, "knowledge-role", Object{"projectId": project, "expectedPolicyRevision": f.revision(owner, project), "userId": target, "knowledgeRole": role}, status)
	}
	legacy := f.legacyProject(owner, "Unconverted", false, true)
	f.governance(owner, "knowledge-role", Object{"projectId": legacy, "expectedPolicyRevision": f.revision(owner, legacy), "userId": owner, "knowledgeRole": "consumer"}, 409)

	before := f.revision(owner, project)
	if changed := change(admin, member, "contributor", 200); changed["knowledgeRole"] != "contributor" || number(changed["policyRevision"]) != before+1 {
		t.Fatalf("an Admin changes a Member: %v", changed)
	}
	if unchanged := change(admin, member, "contributor", 200); number(unchanged["policyRevision"]) != before+1 {
		t.Fatalf("an unchanged role bumped the revision: %v", unchanged)
	}
	if row := f.projectRow(member, project); row["knowledgeRole"] != "contributor" {
		t.Fatalf("changed seat: %v", row)
	}
	if logs := array(f.governance(member, "logs", Object{"projectId": project}, 200)["items"]); !slices.ContainsFunc(logs, func(row any) bool {
		return field(row, "action") == "permissions.knowledge_role_changed" && field(row, "actor") == admin && field(row, "subject") == member && field(row, "knowledgeRole") == "contributor"
	}) {
		t.Fatalf("logs: %v", logs)
	}
	f.governance(admin, "knowledge-role", Object{"projectId": project, "expectedPolicyRevision": before, "userId": author, "knowledgeRole": "consumer"}, 409)
	for _, refused := range []struct {
		user, target string
		status       int
		message      string
	}{
		{member, author, 403, "Only the Owner or an Admin can change knowledge roles"},
		{admin, admin, 403, "Only the Owner can change an Admin's knowledge role"},
		{admin, owner, 400, "The Owner is always a contributor"},
		{owner, owner, 400, "The Owner is always a contributor"},
		{owner, outsider, 400, "Choose a current member"},
	} {
		if result := change(refused.user, refused.target, "consumer", refused.status); result["error"] != refused.message {
			t.Fatalf("%+v: %v", refused, result)
		}
	}
	if changed := change(owner, admin, "consumer", 200); changed["knowledgeRole"] != "consumer" {
		t.Fatalf("the Owner changes an Admin: %v", changed)
	}

	// A public link needs publishing, so a new consumer's links are removed.
	plan := f.plan(project, author, "# Shared\n")
	f.run(func(q *Queries) {
		q.Exec("insert into orka.artifact_links(project_id,resource_id,revision,publisher,link_version,token_hash) values($1,$2,$3,$4,$5,$6)",
			project, plan["resourceId"], plan["revision"], author, newID(), tokenHash(newID()))
	})
	links := func() int64 {
		var count int64
		f.run(func(q *Queries) {
			count = number(q.One("select count(*) from orka.artifact_links where project_id=$1", project)["count"])
		})
		return count
	}
	if change(owner, admin, "contributor", 200); links() != 1 {
		t.Fatal("a change to another seat removed the link")
	}
	if change(owner, author, "consumer", 200); links() != 0 {
		t.Fatal("a consumer kept a public link")
	}

	// The new Owner is a contributor.
	f.governance(owner, "transfer-ownership", Object{"projectId": project, "expectedPolicyRevision": f.revision(owner, project), "userId": author}, 200)
	if row := f.projectRow(author, project); row["role"] != "owner" || row["knowledgeRole"] != "contributor" {
		t.Fatalf("new Owner: %v", row)
	}
}

func TestKnowledgeRoleInvites(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, member, newcomer := newID(), newID(), newID()
	project := f.project(owner, "Invites")
	const update = "Update Orka to choose this person's role before inviting them."
	if refused := f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": project}, 422); refused["error"] != update {
		t.Fatalf("a role-less invite: %v", refused)
	}
	f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": project, "knowledgeRole": "admin"}, 400)
	invite := f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": project, "knowledgeRole": "contributor"}, 200)
	if preview := f.request(http.MethodPost, "/v2/invites/preview", "", Object{"token": invite["token"]}, 200); preview["knowledgeRole"] != "contributor" {
		t.Fatalf("invite preview: %v", preview)
	}
	f.request(http.MethodPost, "/v2/join", member, Object{"token": invite["token"]}, 200)
	if row := f.projectRow(member, project); row["knowledgeRole"] != "contributor" {
		t.Fatalf("joined seat: %v", row)
	}

	// Sending an email invite again keeps the role chosen for that address.
	f.api.Environment = map[string]string{"SMTP_HOST": "smtp.example.test", "SMTP_FROM": "orka@example.test"}
	f.run(func(q *Queries) {
		f.api.createInvite(q, owner, project, "reader@example.test", "consumer")
		q.Exec("update orka.invitation_deliveries set created_at=now()-interval '2 minutes' where project_id=$1", project)
		f.api.createInvite(q, owner, project, "reader@example.test", "")
	})
	if refused := f.refusal(func(q *Queries) { f.api.createInvite(q, owner, project, "other@example.test", "") }); refused == nil || refused.Status != 422 || refused.Message != update {
		t.Fatalf("a role-less email invite: %v", refused)
	}
	var stored []Object
	f.run(func(q *Queries) {
		stored = q.Rows("select knowledge_role from orka.invites where project_id=$1 and email='reader@example.test'", project)
	})
	if len(stored) != 2 || stored[0]["knowledge_role"] != "consumer" || stored[1]["knowledge_role"] != "consumer" {
		t.Fatalf("resent invites: %v", stored)
	}
	pending := array(f.governance(owner, "catalog", Object{"projectId": project}, 200)["pendingInvites"])
	if len(pending) != 1 || field(pending[0], "knowledgeRole") != "consumer" {
		t.Fatalf("pending invites: %v", pending)
	}
	// An expired invite's role is not reused.
	if refused := f.refusal(func(q *Queries) {
		q.Exec("update orka.invites set expires_at=now()-interval '1 second' where project_id=$1", project)
		q.Exec("update orka.invitation_deliveries set created_at=now()-interval '2 minutes' where project_id=$1", project)
		f.api.createInvite(q, owner, project, "reader@example.test", "")
	}); refused == nil || refused.Status != 422 {
		t.Fatalf("an expired invite's role was reused: %v", refused)
	}

	// A project that has not converted invites as before. Its seats join
	// with no role, or with the role chosen for them, which applies once the
	// project converts.
	legacy := f.legacyProject(owner, "Unconverted", false, true)
	plain := f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": legacy}, 200)
	if preview := f.request(http.MethodPost, "/v2/invites/preview", "", Object{"token": plain["token"]}, 200); preview["knowledgeRole"] != nil {
		t.Fatalf("unconverted invite preview: %v", preview)
	}
	chosen := f.request(http.MethodPost, "/v2/invites", owner, Object{"projectId": legacy, "knowledgeRole": "consumer"}, 200)
	f.request(http.MethodPost, "/v2/join", member, Object{"token": plain["token"]}, 200)
	f.request(http.MethodPost, "/v2/join", newcomer, Object{"token": chosen["token"]}, 200)
	var seats []Object
	f.run(func(q *Queries) {
		seats = q.Rows("select user_id,knowledge_role from orka.members where project_id=$1 and role='member' order by knowledge_role nulls first", legacy)
	})
	if len(seats) != 2 || seats[0]["user_id"] != member || seats[0]["knowledge_role"] != nil || seats[1]["knowledge_role"] != "consumer" {
		t.Fatalf("unconverted seats: %v", seats)
	}
	preview := f.governance(owner, "knowledge-roles-preview", Object{"projectId": legacy}, 200)
	for _, seat := range array(preview["seats"]) {
		if field(seat, "userId") == newcomer && field(seat, "proposed") != "consumer" {
			t.Fatalf("the invite's role is not proposed: %v", seat)
		}
	}
}

func TestKnowledgeRolesHostedMCPAndConsumers(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, contributor, consumer := newID(), newID(), newID()
	project := f.project(owner, "Lowest of three")
	f.seat(project, contributor, "member", "contributor")
	f.seat(project, consumer, "member", "consumer")
	f.cleanup("delete from orka.private_cloud_items where owner_id=$1", consumer)
	teamTypes := slices.DeleteFunc(slices.Clone(hostedMCPDataTypes), func(kind string) bool {
		return kind == hostedMCPPrivateWritesType
	})
	writer, readOnly, reader := f.connect(contributor, project, teamTypes...), f.connect(contributor, project, "context"), f.connect(consumer, project, teamTypes...)

	// The frozen contract: a full Team grant advertises exactly its tools.
	advertised, reserved := hostedMCPContract(t)
	names := []string{}
	for _, tool := range array(f.mcp(writer, "tools/list", nil)["tools"]) {
		names = append(names, text(field(tool, "name")))
	}
	if !slices.Equal(slices.Sorted(slices.Values(names)), slices.Sorted(slices.Values(advertised))) {
		t.Fatalf("tools/list %v, contract %v", names, advertised)
	}
	for _, name := range reserved {
		if refused := f.tool(writer, name, Object{"projectId": project}); refused["message"] != "Unknown hosted tool" {
			t.Fatalf("reserved %s: %v", name, refused)
		}
	}

	memory := func(token string) Object {
		return f.tool(token, "create_memory", Object{"projectId": project, "requestId": newID(), "title": "Deploys", "text": "Deploy on Tuesdays."})
	}
	if refused := memory(reader); refused["isError"] != true || field(array(refused["content"])[0], "text") != knowledgeRoleConsumerWrite {
		t.Fatalf("a consumer's memory: %v", refused)
	}
	if refused := memory(readOnly); refused["message"] != "Tool unavailable for this Orka connection. Check the project's access and the connection's permissions." {
		t.Fatalf("a read-only connection's memory: %v", refused)
	}
	if published := memory(writer); field(published["structuredContent"], "status") != "published" {
		t.Fatalf("a contributor's memory: %v", published)
	}
	if refused := f.tool(writer, "create_memory", Object{"projectId": project, "requestId": newID(), "title": "Personal notes", "text": "A private note.", "audience": audiencePersonal}); refused["isError"] != true || field(array(refused["content"])[0], "text") != hostedMCPOnlyMeUnavailable().Error() {
		t.Fatalf("a Team-only connection attempted a personal write: %v", refused)
	}
	plan := f.plan(project, owner, "# Plan\n")
	f.run(func(q *Queries) {
		f.store.setRule(q, project, text(plan["resourceId"]), contributor, Object{"mode": "suggest", "canShare": false})
	})
	update := f.tool(writer, "update_plan", Object{"projectId": project, "requestId": newID(), "resourceId": plan["resourceId"], "expectedRevision": plan["revision"], "text": "# Plan\nReviewed.\n"})
	if field(update["structuredContent"], "status") != "approval_required" {
		t.Fatalf("a contributor under a rule that suggests: %v", update)
	}

	// Consumers keep the Inbox and their Only me items.
	message := f.request(http.MethodPost, inboxPath, consumer, Object{"id": newID(), "projectId": project, "title": "Question", "body": "Which release?"}, 200)
	f.request(http.MethodPost, inboxPath+"/"+text(message["id"])+"/replies", consumer, Object{"id": newID(), "body": "The next one."}, 200)
	sent := f.tool(reader, hostedMCPInboxSend, Object{"id": newID(), "audience": "team", "projectId": project, "title": "From an agent", "body": "Done."})
	if sent["isError"] != nil || field(sent["structuredContent"], "id") == nil {
		t.Fatalf("a consumer's Inbox message over Hosted MCP: %v", sent)
	}
	replied := f.tool(reader, hostedMCPInboxReply, Object{"messageId": field(sent["structuredContent"], "id"), "id": newID(), "body": "Confirmed."})
	if replied["isError"] != nil {
		t.Fatalf("a consumer's Inbox reply over Hosted MCP: %v", replied)
	}
	if saved := f.save(consumer, privateNote(newID(), "Consumer notes", Object{"projectId": project}), 200); !strings.EqualFold(text(saved["projectId"]), project) {
		t.Fatalf("a consumer's Only me item: %v", saved)
	}

	// A project handoff publishes to the team. Once the contributor becomes a
	// consumer, they share only unlisted handoffs, and still list project
	// handoffs and revoke their own.
	shared := func() Object { return merge(handoffTestInput(), Object{"projectId": project}) }
	earlier := f.request(http.MethodPost, handoffsPath, contributor, shared(), 201)
	f.governance(owner, "knowledge-role", Object{"projectId": project, "expectedPolicyRevision": f.revision(owner, project), "userId": contributor, "knowledgeRole": "consumer"}, 200)
	const handoffRefusal = "Only contributors can share a handoff with the project."
	for _, refused := range []Object{
		f.request(http.MethodPost, handoffsPath, contributor, shared(), 403),
		f.request(http.MethodPost, "/v2/connector/tools", contributor, Object{"name": handoffMCPCreate, "arguments": shared()}, 403),
	} {
		if refused["error"] != handoffRefusal || refused["code"] != knowledgeRoleConsumer {
			t.Fatalf("a consumer's project handoff: %v", refused)
		}
	}
	if refused := f.tool(writer, handoffMCPCreate, shared()); refused["isError"] != true || field(array(refused["content"])[0], "text") != handoffRefusal {
		t.Fatalf("a consumer's project handoff over Hosted MCP: %v", refused)
	}
	f.request(http.MethodPost, handoffsPath, contributor, handoffTestInput(), 201)
	if listed := array(field(f.tool(writer, handoffMCPList, Object{})["structuredContent"], "items")); len(listed) != 1 || field(listed[0], "id") != earlier["id"] {
		t.Fatalf("a consumer's project handoffs: %v", listed)
	}
	expectHandoffResponse(t, handoffTestRequest(f.api, http.MethodDelete, handoffsPath+"/"+text(earlier["id"]), contributor, nil), http.StatusNoContent)
}
