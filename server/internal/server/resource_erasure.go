package server

import (
	"context"
	"errors"
	"log"
	"strings"
)

// Shared files are addressed by hash within a project. An erasure removes an
// item and its versions, but a file used by another item must survive.
const resourceDocuments = `
	select payload from orka.resources where project_id=$1
	union all select snapshot from orka.deleted_resources where project_id=$1
	union all select payload from orka.snapshots where project_id=$1
	union all select payload from orka.events where project_id=$1
	union all select payload from orka.receipts where project_id=$1
	union all select payload from orka.conflicts where project_id=$1
	union all select content from orka.review_requests where project_id=$1
	union all select payload from orka.mcp_operations where project_id=$1`

func resourceHashes(q *Queries, project, id string) []string {
	rows := q.Rows(`with documents as (`+resourceDocuments+`)
		select distinct h #>> '{}' as hash from documents cross join lateral
		jsonb_path_query(payload,'$.** ? (exists(@.resourceId))') item
		cross join lateral jsonb_path_query(item,'$.files[*].hash') h
		where lower(item->>'resourceId')=lower($2::text)
		union select hash from orka.team_session_blob_intents where project_id=$1 and resource_id=$2::text::uuid`, project, id)
	hashes := make([]string, 0, len(rows))
	for _, row := range rows {
		hash := text(row["hash"])
		if validDigest(hash) {
			hashes = append(hashes, hash)
		}
	}
	return hashes
}

func hasResourceID(resource any, id string) bool {
	return strings.EqualFold(text(field(resource, "resourceId")), id)
}

func erasedResource(resource Object, revision int64, user string) Object {
	id, source := text(resource["resourceId"]), text(resource["source"])
	path := source + "/" + id
	marker := Object{"projectId": resource["projectId"], "resourceId": id, "kind": resource["kind"], "source": source,
		"title": "Deleted item", "files": []any{}, "deleted": true, "revision": revision,
		"owner": resource["owner"], "updatedBy": resource["updatedBy"], "updatedAt": resource["updatedAt"],
		"hash": Hash(Object{"files": []any{}, "deleted": true})}
	if user != "" {
		marker["updatedBy"], marker["updatedAt"] = user, stamp()
	}
	// Keep only the inputs the ordinary sync access policy needs to deliver
	// the deletion to eligible clients. Paths and titles can contain content.
	for _, k := range []string{"sourceId", "contextSources"} {
		if resource[k] != nil {
			marker[k] = resource[k]
		}
	}
	switch resource["kind"] {
	case "skill":
		path = id
	case "plan":
		path += ".md"
	case "memory":
		if source == "shared" {
			path = "instructions/" + id + "/AGENTS.md"
			if strings.HasPrefix(text(resource["logicalPath"]), "knowledge/") {
				path = "knowledge/" + id + ".md"
				marker["memory"] = Object{"topic": "Deleted item", "scope": "", "provider": "manual", "supersedes": []any{}}
			}
		}
	}
	marker["logicalPath"] = path
	return marker
}

// Preserve events about another resource when only a related snapshot in the
// event was erased. Session copy is an example of this multi-item envelope.
func scrubResourceEvent(event, marker Object, id string) Object {
	if event == nil {
		return nil
	}
	if hasResourceID(event["resource"], id) {
		event = Object{"revision": event["revision"], "resource": merge(marker, Object{"revision": field(event["resource"], "revision")}),
			"conflicts": []any{}, "activity": nil, "related": event["related"]}
	}
	if raw := event["related"]; raw != nil {
		kept := []any{}
		for _, item := range array(raw) {
			if !hasResourceID(field(item, "resource"), id) {
				kept = append(kept, item)
			}
		}
		event["related"] = kept
	} else {
		delete(event, "related")
	}
	if hasResourceID(event["activity"], id) || strings.EqualFold(text(field(event["activity"], "copyId")), id) {
		event["activity"] = nil
	}
	return event
}

func eraseResourceHistory(q *Queries, project, id string, marker Object) {
	const matches = ` and exists(select 1 from jsonb_path_query(payload,'$.**.resourceId') ref where lower(ref #>> '{}')=lower($2::text))`
	for _, row := range q.Rows("select revision,payload from orka.events where project_id=$1"+matches, project, id) {
		q.Exec("update orka.events set payload=$3 where project_id=$1 and revision=$2", project, row["revision"], scrubResourceEvent(object(row["payload"]), marker, id))
	}
	for _, row := range q.Rows("select author,id,payload from orka.receipts where project_id=$1"+matches, project, id) {
		receipt := object(row["payload"])
		event := object(receipt["event"])
		if r := object(event["resource"]); hasResourceID(r, id) && !flag(r["deleted"]) {
			receipt = Object{"resourceErased": true}
		} else {
			receipt["event"] = scrubResourceEvent(event, marker, id)
			if hasResourceID(event["resource"], id) {
				receipt = Object{"event": receipt["event"], "conflict": false}
			}
		}
		q.Exec("update orka.receipts set payload=$4 where project_id=$1 and author=$2 and id=$3", project, row["author"], row["id"], receipt)
	}
	for _, row := range q.Rows("select author,id,payload from orka.mcp_operations where project_id=$1"+matches, project, id) {
		result := object(row["payload"])
		receipt := object(result["receipt"])
		event, receiptEvent := object(result["event"]), object(receipt["event"])
		if hasResourceID(event["resource"], id) || hasResourceID(receiptEvent["resource"], id) || hasResourceID(result["request"], id) {
			result = Object{"resourceErased": true}
		} else {
			if event != nil {
				result["event"] = scrubResourceEvent(event, marker, id)
			}
			if receiptEvent != nil {
				receipt["event"] = scrubResourceEvent(receiptEvent, marker, id)
			}
		}
		q.Exec("update orka.mcp_operations set payload=$4 where project_id=$1 and author=$2 and id=$3", project, row["author"], row["id"], result)
	}
	q.Exec(`delete from orka.notification_reads n using orka.review_requests r where n.project_id=$1 and r.project_id=n.project_id and r.id=n.request_id and lower(r.payload->>'resourceId')=lower($2)`, project, id)
	q.Exec("delete from orka.review_requests where project_id=$1 and lower(payload->>'resourceId')=lower($2)", project, id)
	for _, table := range []string{"policy_migrations", "knowledge_role_conversions"} {
		q.Exec(`update orka.`+table+` m set previous=jsonb_set(previous,'{pending}',(
			select coalesce(jsonb_agg(entry order by ordinal),'[]'::jsonb)
			from jsonb_array_elements(m.previous->'pending') with ordinality as items(entry,ordinal)
			where lower(entry->'payload'->>'resourceId') is distinct from lower($2))) where project_id=$1
			and exists(select 1 from jsonb_array_elements(previous->'pending') entry
				where lower(entry->'payload'->>'resourceId')=lower($2))`, project, id)
	}
}

func queueErasedBlobs(q *Queries, project, id string, hashes []string) {
	if len(hashes) == 0 {
		return
	}
	q.Exec(`with documents as (`+resourceDocuments+`), live as (
		select h #>> '{}' as hash from documents cross join lateral jsonb_path_query(payload,'$.**.files[*].hash') h
		union select hash from orka.team_session_blob_intents where project_id=$1
		union select unnest(hashes) from orka.deleted_resources where project_id=$1
	), erased as (
		delete from orka.blobs b where b.project_id=$1 and b.hash=any($3::text[])
		and not exists(select 1 from live where live.hash=b.hash) returning b.hash,b.size
	), uploads as (
		delete from orka.blob_uploads u using erased e where u.project_id=$1 and u.hash=e.hash
	)
	insert into orka.blob_file_cleanup(project_id,hash,size,erased_resource_id)
	select $1,hash,size,$2 from erased
	on conflict(project_id,hash) do update set erased_resource_id=excluded.erased_resource_id`, project, id, hashes)
}

// The caller holds the project lock. Keep a content-free sync event and ID
// reservation, and erase all content-bearing versions in the same transaction.
func (s *Store) eraseResource(q *Queries, project, user string, current Object, projectRevision int64) {
	id, previous := text(current["resourceId"]), number(current["revision"])
	hashes := resourceHashes(q, project, id)
	for _, hash := range stringsOf(q.One("select hashes from orka.deleted_resources where project_id=$1 and resource_id=$2", project, id)["hashes"]) {
		hashes = append(hashes, hash)
	}
	revision := previous
	if !flag(current["deleted"]) {
		revision = projectRevision + 1
	}
	marker := erasedResource(current, revision, user)
	eraseResourceHistory(q, project, id, marker)
	q.Exec("delete from orka.deleted_resources where project_id=$1 and resource_id=$2", project, id)
	q.Exec("delete from orka.snapshots where project_id=$1 and resource_id=$2", project, id)
	q.Exec("delete from orka.conflicts where project_id=$1 and resource_id=$2", project, id)
	q.Exec("delete from orka.presence where project_id=$1 and resource_id=$2", project, id)
	q.Exec("delete from orka.artifact_links where project_id=$1 and resource_id=$2", project, id)
	q.Exec("delete from orka.team_session_blob_intents where project_id=$1 and resource_id=$2", project, id)
	q.Exec("update orka.resources set revision=$3,payload=$4,erased_from_revision=$5 where project_id=$1 and id=$2", project, id, revision, marker, previous)
	if revision != previous {
		event := Object{"revision": revision, "resource": marker, "conflicts": []any{}, "activity": nil}
		q.Exec("update orka.projects set revision=$2 where id=$1", project, revision)
		q.Exec("insert into orka.events values($1,$2,$3)", project, revision, event)
	}
	queueErasedBlobs(q, project, id, unique(hashes))
	action := "resource.permanently_deleted"
	if user == "" {
		action = "resource.purged"
	}
	s.logResourceLifecycle(q, project, user, action, id)
}

func (s *Store) permanentlyDeleteResource(ctx context.Context, user, project, id string, expected int64) (any, error) {
	result, err := s.transaction(ctx, func(q *Queries) any {
		locked := q.One("select revision from orka.projects where id=$1 for update", project)
		policy := s.projectAccess(q, project, user)
		row := q.One("select payload,erased_from_revision from orka.resources where project_id=$1 and id=$2", project, id)
		current := object(row["payload"])
		if !q.Require(current != nil && (restoreAnyResource(policy) || current["owner"] == user), 404, "Resource unavailable") {
			return nil
		}
		access := s.requireAccess(q, user, project, current, "publish", false)
		if !q.Require(deleteAllowed(policy, access) && sessionDeleteAllowed(policy, current, user), 403, "Resource deletion requires permission") {
			return nil
		}
		if row["erased_from_revision"] == nil {
			if !q.Require(number(current["revision"]) == expected, 409, "Resource changed; review the latest version before deleting it") {
				return nil
			}
			s.eraseResource(q, project, user, current, number(locked["revision"]))
		} else if !q.Require(number(row["erased_from_revision"]) == expected, 409, "Resource was already permanently deleted") {
			return nil
		}
		return Object{"resourceId": id, "deleted": true}
	})
	if err != nil {
		return nil, err
	}
	// Success means the content is gone from the live store, including the
	// filesystem. On interruption, the retry or minute worker resumes cleanup.
	if _, _, _, err := s.removeBlobFiles(ctx, project, id); err != nil {
		return nil, err
	}
	return result, nil
}

func (s *Store) purgeExpiredResources(ctx context.Context) (int64, error) {
	q := &Queries{ctx: ctx, db: s.Pool}
	projects := q.Rows(`select project_id from orka.deleted_resources where purge_after<=now()
		group by project_id order by min(purge_after),project_id limit 8`)
	if err := q.Err(); err != nil {
		return 0, err
	}
	var count int64
	var failures []error
	for _, project := range projects {
		id := text(project["project_id"])
		result, err := s.transaction(ctx, func(q *Queries) any {
			purged := []string{}
			locked := q.One("select revision from orka.projects where id=$1 for update skip locked", id)
			if locked == nil {
				return purged
			}
			for _, row := range q.Rows(`select r.payload from orka.deleted_resources d
				join orka.resources r on r.project_id=d.project_id and r.id=d.resource_id
				where d.project_id=$1 and d.purge_after<=clock_timestamp() and r.payload->>'deleted'='true'
				order by d.purge_after,d.resource_id limit 8`, id) {
				resource := object(row["payload"])
				s.eraseResource(q, id, "", resource, number(locked["revision"]))
				purged = append(purged, text(resource["resourceId"]))
			}
			return purged
		})
		if err != nil {
			failures = append(failures, err)
			continue
		}
		for _, resource := range result.([]string) {
			count++
			if _, _, _, err := s.removeBlobFiles(ctx, id, resource); err != nil {
				failures = append(failures, err)
			}
		}
	}
	return count, errors.Join(failures...)
}

func (s *Store) resourceRetentionTick(ctx context.Context) {
	if count, err := s.purgeExpiredResources(ctx); err != nil {
		log.Print("resource_retention_cleanup_pending")
	} else if count > 0 {
		log.Printf("resource_retention_purged count=%d", count)
	}
}
