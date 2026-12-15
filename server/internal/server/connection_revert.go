package server

import (
	"net/http"
	"strings"
)

const (
	connectionRevertPath       = "/v2/connections/revert"
	connectionRevertCapability = "connectionReverts"
	connectionRevertLimit      = 100
)

func (s *Store) recordConnectionWrite(q *Queries, user, project string, previous, resource Object) {
	via := uploadVia(q, user, "")
	kind := policyClass(resource)
	if via.id == "" || (via.kind != "mcp" && via.kind != "cli") || !includes(intakeKinds, kind) {
		return
	}
	q.Exec(`insert into orka.connection_writes(project_id,resource_id,revision,previous_revision,author,kind,via_id,via_parent,via_client)
		values($1,$2,$3,$4,$5,$6,$7,nullif($8,'')::uuid,nullif($9,''))`, project, resource["resourceId"], resource["revision"],
		number(previous["revision"]), user, kind, via.id, via.parent, shortenUTF16(via.client, syncClientLimit))
}

func (a *API) connectionRevertRoute(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	if r.Method != http.MethodPost {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	raw, err := readJSON(w, r)
	if err != nil {
		return nil, err
	}
	item := Field{Kind: "object", Shape: map[string]Field{
		"resourceId": uuidField(), "expectedRevision": intField(1),
	}}
	input, err := parseObject(raw, scopeShape(map[string]Field{
		"connectionId": optional(uuidField()), "action": enumField("list", "preview", "apply"),
		"kind": optional(enumField(intakeKinds...)), "afterResourceId": optional(uuidField()),
		"afterConnectionId": optional(uuidField()),
		"requestId":         optional(uuidField()), "items": optional(listField(item, 1, connectionRevertLimit)),
	}))
	if err != nil {
		return nil, err
	}
	applying := input["action"] == "apply"
	listing := input["action"] == "list"
	if applying != (input["requestId"] != nil) || applying != (input["items"] != nil) ||
		listing == (input["connectionId"] != nil) || (!listing && input["afterConnectionId"] != nil) ||
		(input["action"] != "preview" && input["afterResourceId"] != nil) {
		return nil, bad("Invalid connection revert request")
	}
	seen := make(map[string]bool)
	for _, selected := range array(input["items"]) {
		id := strings.ToLower(text(field(selected, "resourceId")))
		if seen[id] {
			return nil, bad("Select each resource only once")
		}
		seen[id] = true
	}
	return a.Store.transaction(r.Context(), func(q *Queries) any {
		return a.Store.connectionRevert(q, strings.ToLower(user), input)
	})
}

// connectionRevert is an explicit account action. The project lock pairs
// membership and resource checks with normal publishing, retention and ACL changes.
func (s *Store) connectionRevert(q *Queries, user string, input Object) Object {
	project := text(input["projectId"])
	lock := " for share"
	if input["action"] == "apply" {
		lock = " for update"
	}
	locked := q.One("select revision from orka.projects where id=$1"+lock, project)
	policy := s.projectAccess(q, project, user)
	if q.err != nil {
		return nil
	}
	scope := connectionRevertScope{project: project, user: user, connection: text(input["connectionId"]),
		kind: text(input["kind"]), teamAdmin: restoreAnyResource(policy)}
	switch input["action"] {
	case "list":
		return s.listConnectionReverts(q, scope, text(input["afterConnectionId"]))
	case "preview":
		return s.previewConnectionRevert(q, scope, policy, text(input["afterResourceId"]))
	default:
		return s.applyConnectionRevert(q, scope, policy, number(locked["revision"]), input)
	}
}

type connectionRevertScope struct {
	project, user, connection, kind string
	teamAdmin                       bool
}

// The scope covers an exact sign-in or the CLI sign-ins issued through the
// selected Hosted MCP connection. The actor always needs current item ACLs.
const connectionRevertWhere = `project_id=$1 and (via_id=$2 or via_parent=$2)
	and ($3 or author=$4) and ($5='' or kind=$5)`

func (s *Store) listConnectionReverts(q *Queries, scope connectionRevertScope, after string) Object {
	const candidates = `from orka.connection_writes where project_id=$1
		and ($2 or author=$3) and ($4='' or kind=$4)`
	rows := q.Rows(`select distinct coalesce(via_parent,via_id) as connection_id `+candidates+`
		and (nullif($5,'')::uuid is null or coalesce(via_parent,via_id)>nullif($5,'')::uuid)
		order by connection_id limit $6`, scope.project, scope.teamAdmin, scope.user, scope.kind, after, connectionRevertLimit+1)
	var next any
	if len(rows) > connectionRevertLimit {
		rows = rows[:connectionRevertLimit]
		next = rows[len(rows)-1]["connection_id"]
	}
	q.pullPermissions = newPermissionCache(scope.user, scope.project)
	connections := []any{}
	for _, row := range rows {
		id := text(row["connection_id"])
		targets := q.Rows(`select distinct on (resource_id) resource_id,author,via_client `+candidates+`
			and coalesce(via_parent,via_id)=$5 order by resource_id,revision desc`, scope.project, scope.teamAdmin, scope.user, scope.kind, id)
		for _, target := range targets {
			current := s.resource(q, scope.project, text(target["resource_id"]))
			if current == nil || accessRanks[text(s.access(q, scope.user, scope.project, current)["mode"])] < accessRanks["read"] {
				continue
			}
			client := q.One(`select m.name,c.revoked_at from orka.hosted_mcp_connections c
				join orka.hosted_mcp_clients m on c.client_id=m.id where c.id=$1 and c.user_id=$2`, id, target["author"])
			connection := Object{"connectionId": id, "authorId": target["author"], "revoked": client == nil || client["revoked_at"] != nil}
			if name := text(client["name"]); name != "" {
				connection["client"] = name
			} else if name := text(target["via_client"]); name != "" {
				connection["client"] = name
			}
			connections = append(connections, connection)
			break
		}
	}
	return Object{"connections": connections, "nextAfterConnectionId": next}
}

func (s *Store) previewConnectionRevert(q *Queries, scope connectionRevertScope, policy Object, after string) Object {
	writes := q.Rows(`select distinct on (resource_id) resource_id,revision,kind
		from orka.connection_writes where `+connectionRevertWhere+`
		and (nullif($6,'')::uuid is null or resource_id>nullif($6,'')::uuid)
		order by resource_id,revision desc limit $7`, scope.project, scope.connection, scope.teamAdmin, scope.user, scope.kind, after, connectionRevertLimit+1)
	var next any
	if len(writes) > connectionRevertLimit {
		writes = writes[:connectionRevertLimit]
		next = writes[len(writes)-1]["resource_id"]
	}
	items := []any{}
	for _, write := range writes {
		item, _ := s.connectionRevertItem(q, scope, policy, text(write["resource_id"]), write, 0)
		if item["reason"] != "unavailable" {
			items = append(items, item)
		}
	}
	return Object{"items": items, "nextAfterResourceId": next}
}

func (s *Store) applyConnectionRevert(q *Queries, scope connectionRevertScope, policy Object, revision int64, input Object) Object {
	request, hash := input["requestId"], Hash(input)
	prior := q.One(`select request_hash,payload from orka.connection_revert_receipts
		where project_id=$1 and actor=$2 and id=$3`, scope.project, scope.user, request)
	if prior != nil {
		if !q.Require(prior["request_hash"] == hash, http.StatusConflict, "Retry ID reused with different content") {
			return nil
		}
		return object(prior["payload"])
	}
	items := []any{}
	for _, selected := range array(input["items"]) {
		id := text(field(selected, "resourceId"))
		write := q.One(`select resource_id,revision,kind from orka.connection_writes where `+connectionRevertWhere+`
			and resource_id=$6 order by revision desc limit 1`, scope.project, scope.connection, scope.teamAdmin, scope.user, scope.kind, id)
		item, previous := s.connectionRevertItem(q, scope, policy, id, write, number(field(selected, "expectedRevision")))
		if item["status"] == "eligible" {
			if s.publishConnectionRevert(q, scope, item, previous, revision+1) {
				revision++
				item["status"], item["revision"] = "reverted", revision
				s.appendLog(q, scope.project, Object{"action": "resource.connection_reverted", "actor": scope.user,
					"resourceId": id, "revision": revision, "connectionId": scope.connection}, false, nil)
			} else {
				item["status"], item["reason"] = "skipped", "policy_changed"
			}
		}
		delete(item, "title") // Exact apply replay never discloses stored content.
		items = append(items, item)
	}
	result := Object{"items": items}
	q.Exec("insert into orka.connection_revert_receipts(project_id,actor,id,request_hash,payload) values($1,$2,$3,$4,$5)",
		scope.project, scope.user, request, hash, result)
	return result
}

func (s *Store) connectionRevertItem(q *Queries, scope connectionRevertScope, policy Object, id string, write Object, expected int64) (Object, Object) {
	item := Object{"resourceId": id, "status": "skipped", "reason": "unavailable"}
	if write == nil {
		return item, nil
	}
	current := s.resource(q, scope.project, id)
	if current == nil {
		return item, nil
	}
	access := s.access(q, scope.user, scope.project, current)
	if accessRanks[text(access["mode"])] < accessRanks["read"] {
		return item, nil
	}
	currentRevision := number(current["revision"])
	item["kind"], item["expectedRevision"], item["title"] = write["kind"], currentRevision, current["title"]
	if currentRevision != number(write["revision"]) || (expected != 0 && expected != currentRevision) {
		item["reason"] = "edited_since"
		return item, nil
	}
	item["reason"] = "policy_changed"
	if access["mode"] != "publish" || policyClass(current) != write["kind"] {
		return item, nil
	}
	if source := current["sourceId"]; source != nil && q.One(`select 1 from orka.project_sources
		where project_id=$1 and id=$2 and removed_at is null`, scope.project, source) == nil {
		return item, nil
	}
	if len(s.conflicts(q, scope.project, id)) > 0 || s.hasMemoryHold(q, scope.project, id) {
		item["reason"] = "open_conflict"
		return item, nil
	}

	// Walk through the consecutive revisions from this source, stopping at
	// the first other publisher. Its edit is the version we want to keep.
	prior := q.One(`with recursive lineage as (
		select revision,previous_revision from orka.connection_writes where `+connectionRevertWhere+` and resource_id=$6 and revision=$7
		union all
		select w.revision,w.previous_revision from lineage l join orka.connection_writes w
			on w.project_id=$1 and w.resource_id=$6 and w.revision=l.previous_revision
			and (w.via_id=$2 or w.via_parent=$2) and ($3 or w.author=$4) and ($5='' or w.kind=$5)
	) select previous_revision from lineage order by revision limit 1`,
		scope.project, scope.connection, scope.teamAdmin, scope.user, scope.kind, id, currentRevision)
	item["reason"] = "history_unavailable"
	if prior["previous_revision"] == nil {
		return item, nil
	}
	before := number(prior["previous_revision"])
	item["targetRevision"] = before
	deleted := flag(current["deleted"])
	if before == 0 {
		if deleted {
			item["reason"] = "already_reverted"
			return item, nil
		}
		if !deleteAllowed(policy, access) || !sessionDeleteAllowed(policy, current, scope.user) {
			item["reason"] = "policy_changed"
			return item, nil
		}
		item["operation"] = "remove_creation"
		item["status"] = "eligible"
		delete(item, "reason")
		return item, merge(resourceInputOnly(current), Object{"deleted": true, "files": []any{}})
	}

	var previous Object
	if deleted {
		previous = object(q.One(`select snapshot from orka.deleted_resources where project_id=$1 and resource_id=$2
			and purge_after>clock_timestamp()`, scope.project, id)["snapshot"])
		if !scope.teamAdmin && current["owner"] != scope.user {
			item["reason"] = "policy_changed"
			return item, nil
		}
		if previous != nil && number(previous["revision"]) != before {
			previous = s.connectionRevertSnapshot(q, scope.project, id, before)
		}
		item["operation"] = "restore_deletion"
	} else {
		previous = s.connectionRevertSnapshot(q, scope.project, id, before)
		item["operation"] = "restore_revision"
	}
	if previous == nil || flag(previous["deleted"]) || number(previous["revision"]) != before || !s.revertSnapshotAvailable(q, scope, previous, deleted) {
		return item, nil
	}
	item["status"] = "eligible"
	delete(item, "reason")
	return item, previous
}

func (s *Store) connectionRevertSnapshot(q *Queries, project, id string, revision int64) Object {
	return object(q.One(`select payload from orka.snapshots where project_id=$1 and resource_id=$2 and revision=$3`,
		project, id, revision)["payload"])
}

func (s *Store) revertSnapshotAvailable(q *Queries, scope connectionRevertScope, snapshot Object, retained bool) bool {
	reader := Reader{Store: s, User: scope.user}
	if !reader.historicalReadable(q, snapshot) {
		return false
	}
	for _, raw := range array(snapshot["files"]) {
		file := object(raw)
		row := q.One("select size from orka.blobs where project_id=$1 and hash=$2", scope.project, file["hash"])
		if row == nil || number(row["size"]) != number(file["size"]) || (!retained && !s.blobReadable(q, scope.user, scope.project, text(file["hash"]))) {
			return false
		}
	}
	return q.err == nil
}

func (s *Store) publishConnectionRevert(q *Queries, scope connectionRevertScope, item, previous Object, revision int64) bool {
	if q.err != nil {
		return false
	}
	q.Exec("savepoint connection_revert")
	attempt := &Queries{ctx: q.ctx, db: q.db}
	if item["operation"] == "restore_deletion" {
		s.refuseCredentials(attempt, scope.project, previous)
		id := text(item["resourceId"])
		current := s.resource(attempt, scope.project, id)
		s.publishRestoredResource(attempt, scope.user, scope.project, id, revision, current, previous)
	} else {
		input := Object{"projectId": scope.project, "resource": resourceInputOnly(previous), "baseRevision": item["expectedRevision"]}
		result := s.changeAtRevision(attempt, scope.user, input, ChangeOptions{Exact: true}, revision, nil)
		attempt.Require(number(field(result["event"], "revision")) == revision, http.StatusConflict, "Revert did not publish the selected revision")
	}
	if attempt.err != nil {
		q.Exec("rollback to savepoint connection_revert")
		q.Exec("release savepoint connection_revert")
		if failure, ok := attempt.err.(*HTTPError); !ok || failure.Status >= 500 {
			q.Check(attempt.err)
		}
		return false
	}
	q.Exec("release savepoint connection_revert")
	q.productSignals = append(q.productSignals, attempt.productSignals...)
	q.memoryChanges = append(q.memoryChanges, attempt.memoryChanges...)
	return q.err == nil
}
