package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestRetiredEnvironmentRoutesAreNotDispatched(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) {
			api := NewAPI(&Store{}, AuthSettings{Mode: mode}, "")
			api.Authenticate = func(context.Context, string) (string, error) {
				return newID(), nil
			}
			for _, route := range []struct{ method, path string }{
				{http.MethodGet, "/v2/env/capabilities"},
				{http.MethodPost, "/v2/env/action"},
				{http.MethodGet, "/v2/instance"},
			} {
				req := httptest.NewRequestWithContext(t.Context(), route.method, route.path, strings.NewReader("{}"))
				req.Header.Set("Authorization", "Bearer synthetic-account-token")
				got := httptest.NewRecorder()
				api.ServeHTTP(got, req)
				want := http.StatusNotFound
				if route.path == "/v2/instance" {
					want = http.StatusOK
				}
				if got.Code != want {
					t.Fatalf("%s %s: got %d, want %d", route.method, route.path, got.Code, want)
				}
			}
		})
	}
}

func TestRetiredEnvironmentRecordsStayPrivateAndPreserved(t *testing.T) {
	f := newKnowledgeRoleFixture(t)
	owner, member, set, requestID := newID(), newID(), newID(), newID()
	categoryRequest, syntheticRequest, syntheticTarget := newID(), newID(), newID()
	project := f.legacyProject(owner, "Retained records", false, false)
	f.seat(project, member, "member", nil)
	retainedRule := Object{"mode": "read", "create": "hidden", "canShare": false}
	rules := defaultProjectRules()
	rules["env"] = retainedRule
	f.run(func(q *Queries) {
		q.Exec("update orka.projects set policy=$2 where id=$1", project, rules)
		q.Exec("insert into orka.env_sets(project_id,id,revision,header,ciphertext) values($1,$2,1,$3,$4)",
			project, set, Object{"manifest": Object{"name": "Retained encrypted fixture", "creator": member}}, "synthetic-ciphertext")
		q.Exec("insert into orka.member_policy values($1,$2,'env',$3)", project, member, retainedRule)
		f.store.setRule(q, project, set, member, Object{"mode": "read", "canShare": false})
		request := Object{"id": requestID, "projectId": project, "resourceId": set, "author": member, "type": "access", "status": "pending"}
		q.Exec("insert into orka.review_requests values($1,$2,$3,$4,$5,$6)", project, requestID, member, Hash(request), request, Object{})
		byCategory := merge(request, Object{"id": categoryRequest, "resourceId": project, "requestedClass": "env"})
		q.Exec("insert into orka.review_requests values($1,$2,$3,$4,$5,$6)", project, categoryRequest, member, Hash(byCategory), byCategory, Object{})
		byOldTarget := merge(request, Object{"id": syntheticRequest, "resourceId": syntheticTarget, "type": "change"})
		oldTarget := Object{"resource": Object{"kind": "memory", "logicalPath": "env/" + syntheticTarget}}
		q.Exec("insert into orka.review_requests values($1,$2,$3,$4,$5,$6)", project, syntheticRequest, member, Hash(byOldTarget), byOldTarget, oldTarget)
		f.store.appendLog(q, project, Object{"action": "env.replaced", "actor": owner}, false, nil)
		f.store.appendLog(q, project, Object{"action": "request.created", "actor": member, "requestId": requestID}, false, nil)
	})
	stored := func() string {
		var value string
		f.run(func(q *Queries) {
			value = Hash([]any{
				q.One("select policy->'env' as rule from orka.projects where id=$1", project),
				q.One("select header,ciphertext from orka.env_sets where project_id=$1 and id=$2", project, set),
				q.One("select rule from orka.member_policy where project_id=$1 and user_id=$2 and class='env'", project, member),
				q.One("select rule from orka.resource_access where project_id=$1 and resource_id=$2 and user_id=$3", project, set, member),
				q.Rows("select payload from orka.review_requests where project_id=$1 and id in ($2,$3,$4) order by id", project, requestID, categoryRequest, syntheticRequest),
			})
		})
		return value
	}
	before := stored()
	oldInput := merge(rules, Object{"env": Object{"mode": "publish", "create": "publish", "canShare": false}})
	f.governance(owner, "activate", Object{"projectId": project, "expectedPolicyRevision": f.revision(owner, project), "rules": oldInput}, 200)
	active := newID()
	f.governance(member, "request-access", Object{"projectId": project, "id": active, "class": "plan", "mode": "read"}, 200)
	catalog := f.governance(owner, "catalog", Object{"projectId": project}, 200)
	if field(catalog["access"], "env") != nil || field(catalog["policy"], "env") != nil ||
		catalog["envSets"] != nil || len(array(catalog["memberRules"])) != 0 || len(array(catalog["resourceRules"])) != 0 {
		t.Fatalf("catalog contains retired records: %v", catalog)
	}
	requests := array(catalog["requests"])
	if len(requests) != 1 || field(requests[0], "id") != active {
		t.Fatalf("expected only the active request, got %v", requests)
	}
	for _, id := range []string{requestID, categoryRequest, syntheticRequest} {
		f.governance(owner, "request", Object{"projectId": project, "id": id}, 404)
	}
	f.governance(owner, "resource", Object{"projectId": project, "resourceId": set}, 404)
	f.governance(owner, "inherit", Object{"projectId": project, "resourceId": set, "userId": member,
		"expectedPolicyRevision": catalog["policyRevision"]}, 404)
	f.governance(owner, "replace-env", Object{"projectId": project, "setId": set, "expectedPolicyRevision": catalog["policyRevision"]}, 400)
	logs := array(f.governance(owner, "logs", Object{"projectId": project}, 200)["items"])
	for _, log := range logs {
		if field(log, "action") == "env.replaced" || field(log, "requestId") == requestID {
			t.Fatalf("management log contains a retired record: %v", log)
		}
	}
	preview := f.governance(owner, "knowledge-roles-preview", Object{"projectId": project}, 200)
	accessRequests := array(preview["accessRequests"])
	if len(array(preview["resourceRules"])) != 0 || len(accessRequests) != 1 || field(accessRequests[0], "id") != active {
		t.Fatalf("preview contains retired records: %v", preview)
	}
	f.governance(owner, "knowledge-roles-confirm", Object{
		"projectId": project, "expectedPolicyRevision": preview["policyRevision"], "operationId": newID(),
		"conversionHash": preview["conversionHash"], "roles": []Object{{"userId": member, "knowledgeRole": "consumer"}},
	}, 200)
	if after := stored(); after != before {
		t.Fatal("retired records changed")
	}
	f.governance(owner, "remove-member", Object{"projectId": project, "userId": member,
		"expectedPolicyRevision": f.revision(owner, project)}, 200)
	if after := stored(); after != before {
		t.Fatal("member removal changed retired records")
	}
}
