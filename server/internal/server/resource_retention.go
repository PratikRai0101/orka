package server

import (
	"context"
	"net/http"
	"strconv"
)

const deletedResourcesPath = "/v2/resources/deleted"
const restoreResourcePath = "/v2/resources/restore"
const eraseResourcePath = "/v2/resources/permanent-delete"
const deletedResourcesPage = 100

// A connection can identify an agent. A normal account credential represents
// the account and does not establish whether a person or automation used it.
type resourceAgentKey struct{}
type resourceApproverKey struct{}

func (s *Store) logResourceLifecycle(q *Queries, project, user, action, id string) {
	event := Object{"action": action, "actor": user, "resourceId": id, "actorType": "account"}
	if user == "" {
		delete(event, "actor")
		event["actorType"] = "system"
	} else {
		principal := user
		approver, _ := q.ctx.Value(resourceApproverKey{}).(string)
		if approver != "" {
			principal = approver
			event["approvedBy"] = approver
		}
		agent, _ := q.ctx.Value(resourceAgentKey{}).(string)
		if agent == "" && q.cliCaller(principal) != nil {
			agent = "thencee"
		}
		if agent != "" && principal == user {
			event["actorType"], event["sourceAgent"] = "agent", agent
		} else if agent != "" {
			event["approvalSourceAgent"] = agent
		}
	}
	s.appendLog(q, project, event, false, nil)
}

func resourceRetentionDays(q *Queries) int64 {
	days := number(q.One(`select coalesce(nullif(current_setting('orka.resource_retention_days',true),'')::int,30) as days`)["days"])
	q.Require(days > 0, 500, "Resource retention window must be positive")
	return days
}

func allowDeletedResourceChange(q *Queries, project, id string, deleting bool) bool {
	return q.Require(q.One(`select 1 from orka.resources r where r.project_id=$1 and r.id=$2
		and (r.erased_from_revision is not null or (not $3::boolean and exists(
			select 1 from orka.deleted_resources d where d.project_id=r.project_id and d.resource_id=r.id)))`,
		project, id, deleting) == nil, 409, "Resource is deleted; refresh the deleted items")
}

func (s *Store) retainResource(q *Queries, project, user string, resource Object) {
	id := text(resource["resourceId"])
	days := resourceRetentionDays(q)
	hashes := resourceHashes(q, project, id)
	q.Exec(`insert into orka.deleted_resources(project_id,resource_id,snapshot,hashes,deleted_at,purge_after)
		values($1,$2,$3,$4,now(),now()+$5*interval '24 hours') on conflict do nothing`, project, id, resource, hashes, days)
	q.Exec("delete from orka.presence where project_id=$1 and resource_id=$2", project, id)
	s.logResourceLifecycle(q, project, user, "resource.deleted", id)
}

func restoreAnyResource(policy Object) bool {
	return policy["role"] == "owner" || policy["role"] == "admin"
}

func (s *Store) deletedResources(q *Queries, user, project string, before int64) any {
	// Membership, list authorization and the returned state use the same lock
	// as updates to membership and retained resources.
	q.One("select id from orka.projects where id=$1 for share", project)
	policy := s.projectAccess(q, project, user)
	items := q.Rows(`select r.id as "resourceId",r.revision,d.snapshot->>'kind' as kind,
		d.snapshot->>'title' as title,d.snapshot->>'owner' as owner,d.deleted_at as "deletedAt",d.purge_after as "purgeAfter"
		from orka.deleted_resources d join orka.resources r on r.project_id=d.project_id and r.id=d.resource_id
		where d.project_id=$1 and d.purge_after>now() and r.payload->>'deleted'='true'
		and ($2 or d.snapshot->>'owner'=$3) and ($4::bigint=0 or r.revision<$4)
		order by r.revision desc limit $5`, project, restoreAnyResource(policy), user, before, deletedResourcesPage+1)
	var next any
	if len(items) > deletedResourcesPage {
		items = items[:deletedResourcesPage]
		next = items[len(items)-1]["revision"]
	}
	return Object{"items": items, "nextBeforeRevision": next}
}

func (s *Store) restoreResource(q *Queries, user, project, id string, expected int64) any {
	locked := q.One("select revision from orka.projects where id=$1 for update", project)
	policy := s.projectAccess(q, project, user)
	row := q.One(`select snapshot from orka.deleted_resources where project_id=$1 and resource_id=$2
		and purge_after>clock_timestamp()`, project, id)
	snapshot := object(row["snapshot"])
	if !q.Require(snapshot != nil && (restoreAnyResource(policy) || snapshot["owner"] == user), 404, "Deleted resource unavailable") {
		return nil
	}
	current := s.resource(q, project, id)
	if !q.Require(flag(current["deleted"]) && number(current["revision"]) == expected, 409, "Resource changed; refresh the deleted items") ||
		!s.requireActiveSource(q, project, snapshot["sourceId"]) {
		return nil
	}
	revision := number(locked["revision"]) + 1
	return s.publishRestoredResource(q, user, project, id, revision, current, snapshot)
}

// publishRestoredResource consumes retention and publishes the authorized
// restore while its caller holds the project lock.
func (s *Store) publishRestoredResource(q *Queries, user, project, id string, revision int64, current, snapshot Object) Object {
	restored := merge(snapshot, Object{"revision": revision, "updatedAt": stamp(), "updatedBy": user})
	q.Exec("delete from orka.deleted_resources where project_id=$1 and resource_id=$2", project, id)
	s.saveChange(q, user, Object{"projectId": project}, revision, current, restored, s.conflicts(q, project, id), nil, nil)
	s.logResourceLifecycle(q, project, user, "resource.restored", id)
	return Object{"resourceId": id, "revision": revision}
}

func (a *API) resourceRetentionRoute(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	s := a.Store
	path := r.URL.Path
	if path == deletedResourcesPath && r.Method == http.MethodGet {
		project := r.URL.Query().Get("projectId")
		var before int64
		if raw := r.URL.Query().Get("beforeRevision"); raw != "" {
			var err error
			before, err = strconv.ParseInt(raw, 10, 64)
			if err != nil || before <= 0 || before > 9007199254740991 {
				return nil, bad("Invalid beforeRevision")
			}
		}
		if !validUUID(project) {
			return nil, bad("Invalid projectId")
		}
		return s.transaction(r.Context(), func(q *Queries) any { return s.deletedResources(q, user, project, before) })
	}
	if (path != restoreResourcePath && path != eraseResourcePath) || r.Method != http.MethodPost {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	raw, err := readJSON(w, r)
	if err != nil {
		return nil, err
	}
	input, err := parseObject(raw, scopeShape(map[string]Field{"resourceId": uuidField(), "expectedRevision": intField(1)}))
	if err != nil {
		return nil, err
	}
	project, id, expected := text(input["projectId"]), text(input["resourceId"]), number(input["expectedRevision"])
	if path == eraseResourcePath {
		return s.permanentlyDeleteResource(r.Context(), user, project, id, expected)
	}
	return s.transaction(r.Context(), func(q *Queries) any { return s.restoreResource(q, user, project, id, expected) })
}

func resourceAgentContext(ctx context.Context, agent string) context.Context {
	return context.WithValue(ctx, resourceAgentKey{}, agent)
}
