package server

import (
	"context"
	"log"
)

func (s *Store) appendLog(q *Queries, project string, event Object, wide bool, key any) {
	ids := []string{}
	for _, k := range []string{"actor", "subject"} {
		if id := text(event[k]); id != "" {
			ids = append(ids, id)
		}
	}
	ids = unique(ids)
	var profiles []Object
	if len(ids) > 0 {
		profiles = q.Rows(`select id as user_id,name as label from orka.agent_seats where id=any($1::uuid[]) and project_id=$2
			union all select user_id,label from orka.env_profiles where user_id=any($1::uuid[])`, ids, project)
	}
	name := func(id string) string {
		for _, p := range profiles {
			if text(p["user_id"]) == id {
				return text(p["label"])
			}
		}
		if len(id) > 8 {
			id = id[:8]
		}
		return "Member " + id
	}
	payload := merge(event, Object{"at": stamp(), "actorName": "Orka"})
	if actor := text(event["actor"]); actor != "" {
		payload["actorName"] = name(actor)
	}
	if subject := text(event["subject"]); subject != "" {
		payload["subjectName"] = name(subject)
	}
	q.Exec("insert into orka.management_logs(project_id,actor,subject,project_wide,dedupe_key,payload) values($1,$2,$3,$4,$5,$6) on conflict(project_id,dedupe_key) do nothing", project, event["actor"], event["subject"], wide, key, payload)
}
func (s *Store) device(q *Queries, user, id, privateName string, hardware any) {
	s.namedDevice(q, user, id, "Mac", privateName, hardware, "desktop")
}

// namedDevice registers a device under a generic public name that teammates
// see in presence: "Mac", or the platform of a thencee device. kind says
// whether the Orka app or thencee registered it, and a device keeps it: neither
// takes over or renames the other's devices. An older API recorded thencee's
// devices as apps, so thencee takes back one that never heartbeated and that
// only thencee registers: Linux, Windows, or a Mac with thencee's own name.
func (s *Store) namedDevice(q *Queries, user, id, publicName, privateName string, hardware any, kind string) {
	row := q.One(`insert into orka.devices(id,owner,name,private_name,last_seen,hardware_family,kind) values($1,$2,$5,nullif($3,''),now(),$4,$6)
		on conflict(id) do update set private_name=coalesce(excluded.private_name,orka.devices.private_name),last_seen=now(),
		hardware_family=coalesce(nullif(excluded.hardware_family,'generic'),orka.devices.hardware_family,excluded.hardware_family),kind=excluded.kind
		where orka.devices.owner=excluded.owner and (orka.devices.kind=excluded.kind or excluded.kind='thencee' and orka.devices.heartbeat_at is null
			and (orka.devices.name in ('Linux','Windows') or orka.devices.name='Mac' and orka.devices.private_name='thencee on macOS'))
		returning id`, id, user, privateName, hardware, publicName, kind)
	if row != nil || q.err != nil {
		return
	}
	message := "Device belongs to another account"
	if existing := q.One("select kind from orka.devices where id=$1 and owner=$2", id, user); existing != nil {
		message = map[string]string{"desktop": deviceOfTheApp, "thencee": "Device belongs to thencee"}[text(existing["kind"])]
	}
	q.Require(false, 403, message)
}

// deviceOfTheApp refuses thencee a device the Orka app or its plugin uses.
const deviceOfTheApp = "Device belongs to the Orka app"

func (s *Store) createProject(q *Queries, user, name string, governed bool, remoteKey, requestID any, roles bool) (string, bool) {
	id := newID()
	input := Object{"name": name, "governed": governed, "remoteKey": remoteKey}
	legacyHash := Hash(input)
	if roles {
		input["roles"] = true
	}
	requestedHash := Hash(input)
	if requestID != nil {
		q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "project-create:"+user+":"+text(requestID))
		prior := q.One("select project_id,request_hash from orka.project_create_receipts where user_id=$1 and request_id=$2", user, requestID)
		if prior != nil {
			q.Require(text(prior["request_hash"]) == requestedHash || (roles && text(prior["request_hash"]) == legacyHash), 409, "This project creation was already submitted with different choices")
			return text(prior["project_id"]), false
		}
	}
	q.Exec("insert into orka.projects(id,name,created_by,source_model,remote_key) values($1,$2,$3,1,$4)", id, name, user, remoteKey)
	q.Exec("insert into orka.members values($1,$2,'owner')", id, user)
	// New projects offer Hosted MCP access. The Owner can turn it off.
	q.Exec("insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,clock_timestamp())", id)
	s.appendLog(q, id, Object{"action": "project.created", "actor": user}, true, nil)
	if governed {
		q.Exec("update orka.projects set governed=true,policy=$2,policy_revision=1 where id=$1", id, defaultProjectRules())
	}
	if roles {
		q.Exec("update orka.projects set governed=true,role_policies=$2,policy_revision=1 where id=$1", id, defaultRolePolicies())
	}
	if requestID != nil {
		q.Exec("insert into orka.project_create_receipts values($1,$2,$3,$4)", user, requestID, requestedHash, id)
	}
	return id, true
}
func (s *Store) listProjects(q *Queries, user string, archived bool) []Object {
	return q.Rows(`select p.id,p.name,p.revision,m.role,p.remote_key as "remoteKey",p.last_sync_at as "lastSyncAt",p.archived_at as "archivedAt",p.deleted_at as "deletedAt",p.purge_after as "purgeAfter",p.lifecycle_revision as "lifecycleRevision",p.governed,p.policy_revision as "policyRevision",p.role_policies as "rolePolicies",p.knowledge_roles as "knowledgeRoles",`+knowledgeRoleColumn+` as "knowledgeRole",p.source_model as "sourceModel",p.private_saving as "privateSaving",coalesce((select jsonb_agg(jsonb_build_object('id',s.id,'name',s.name) || case when s.remote_key is not null then jsonb_build_object('remoteKey',s.remote_key) else '{}'::jsonb end || case when s.removed_at is not null then jsonb_build_object('removedAt',s.removed_at) else '{}'::jsonb end || case when s.merged_into_source_id is not null then jsonb_build_object('mergedIntoSourceId',s.merged_into_source_id) else '{}'::jsonb end || case when r.project_id is not null then jsonb_build_object('repository',case when r.repository ? 'id' then r.repository || jsonb_build_object('revision',r.revision) else null end,'repositoryRevision',r.revision) else '{}'::jsonb end order by s.name,s.id) from orka.project_sources s left join orka.source_repositories r on r.project_id=s.project_id and r.source_id=s.id where s.project_id=p.id),'[]'::jsonb) as sources from orka.projects p join orka.members m on m.project_id=p.id where m.user_id=$1 and ($2 or p.archived_at is null) and (p.deleted_at is null or $2) order by p.name`, user, archived)
}

func (s *Store) projectCatalog(q *Queries, user string, archived, lifecycle bool) []Object {
	projects := s.listProjects(q, user, archived)
	// Existing desktops also request archived projects, but understand only full
	// project rows. Keep their folder mappings and archive gate intact unless a
	// client explicitly opts into reduced entries and tombstones.
	if !archived || !lifecycle {
		return projects
	}
	for i, project := range projects {
		if project["deletedAt"] != nil && text(project["role"]) != "owner" {
			projects[i] = restoreWindowEntry(project)
		}
	}
	// A purged project has no row to report, so the trash view also carries the
	// member's unexpired tombstones. Clients recognise them by purged and stop
	// syncing the project instead of treating the entry as a live one.
	return append(projects, s.projectTombstones(q, user)...)
}

// restoreWindowEntry is the part of a deleted project's catalog row that a member
// who is not the owner may see: enough to show that the owner deleted the project
// and until when it can be restored, without exposing its sources or policies.
// The caller's role and lifecycle revision keep ownership changes and out-of-order
// catalog responses from reviving stale client state. Access to the project itself
// stays refused with project_deleted, and only the owner can restore or purge it.
func restoreWindowEntry(project Object) Object {
	return Object{"id": project["id"], "name": project["name"], "role": project["role"], "lifecycleRevision": project["lifecycleRevision"], "deletedAt": project["deletedAt"], "purgeAfter": project["purgeAfter"]}
}
func (s *Store) projectTombstones(q *Queries, user string) []Object {
	rows := q.Rows(`select project_id as id,deleted_at as "deletedAt" from orka.project_tombstones where user_id=$1 and expires_at>now() order by deleted_at desc`, user)
	for _, row := range rows {
		row["purged"] = true
	}
	return rows
}

func projectRestoreWindowDays(q *Queries) int64 {
	days := number(q.One("select coalesce(nullif(current_setting('orka.project_restore_window_days',true),'')::int,7) as days")["days"])
	q.Require(days > 0, 500, "Project restore window must be positive")
	return days
}

const projectBlobCleanupBatch = 64

func (s *Store) cleanupBlobs(ctx context.Context) {
	// Page through the queue without a transaction so no row lock is held
	// while project files are removed from disk. A failed removal stays queued
	// and the keyset cursor moves past it, so it is retried on the next run.
	q := &Queries{ctx: ctx, db: s.Pool}
	after := ""
	for {
		rows := q.Rows("select project_id::text as project_id from orka.project_blob_cleanup where project_id::text>$1 order by project_id::text limit $2", after, projectBlobCleanupBatch)
		if q.err != nil {
			log.Print("project_blob_cleanup_pending")
			return
		}
		for _, row := range rows {
			project := text(row["project_id"])
			after = project
			if err := s.Blobs.RemoveProject(project); err != nil {
				log.Print("project_blob_cleanup_pending")
				continue
			}
			q.Exec("delete from orka.project_blob_cleanup where project_id=$1", project)
		}
		if len(rows) < projectBlobCleanupBatch {
			return
		}
	}
}
func (s *Store) mutateProject(q *Queries, user string, input Object) any {
	project := text(input["projectId"])
	action := text(input["action"])
	if action == "set-remote" {
		p := q.One("select id,remote_key,archived_at from orka.projects where id=$1 for update", project)
		owner := q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='owner'", project, user)
		if !q.Require(p != nil && owner != nil, 403, "Only project owners can set the remote key") || !q.Require(p["archived_at"] == nil, 409, "Restore the project before setting its remote key") || !q.Require(p["remote_key"] == nil, 409, "Project remote key is already set") {
			return nil
		}
		q.Exec("update orka.projects set remote_key=$2 where id=$1", project, input["remoteKey"])
		s.appendLog(q, project, Object{"action": "project.remote_set", "actor": user}, true, nil)
		return Object{"ok": true}
	}
	if action == "set-source-remote" || action == "reset-source-remote" {
		return s.sourceRemote(q, user, action, input)
	}
	q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "project:"+user+":"+text(input["requestId"]))
	prior := q.One("select request_hash,payload from orka.project_receipts where author=$1 and id=$2", user, input["requestId"])
	if prior != nil {
		q.Require(text(prior["request_hash"]) == Hash(input), 409, "Retry ID reused with different content")
		return prior["payload"]
	}
	p := q.One("select * from orka.projects where id=$1 for update", project)
	owner := q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='owner'", project, user)
	if !q.Require(p != nil && owner != nil, 403, "Only project owners can change the project lifecycle") || !q.Require(number(p["lifecycle_revision"]) == number(input["expectedRevision"]), 409, "Project changed; refresh and review it again") {
		return nil
	}
	if (action == "delete" || action == "purge") && !q.Require(input["confirmation"] == p["name"], 400, "Type the project name to confirm deletion") {
		return nil
	}
	switch action {
	case "rename":
		if !q.Require(p["archived_at"] == nil, 409, "Restore the project before renaming it") {
			return nil
		}
		q.Exec("update orka.projects set name=$2,lifecycle_revision=lifecycle_revision+1 where id=$1", project, input["name"])
	case "delete":
		if !q.Require(p["deleted_at"] == nil, 409, "Project is already deleted") {
			return nil
		}
		days := projectRestoreWindowDays(q)
		q.Exec(`with deletion as (select clock_timestamp() as at)
			update orka.projects set deleted_at=deletion.at,archived_at=deletion.at,
			purge_after=deletion.at+interval '24 hours'*$2,
			lifecycle_revision=lifecycle_revision+1 from deletion where id=$1`, project, days)
	case "purge":
		s.purgeProjects(q, []string{project}, projectTombstoneTTL)
	case "archive":
		if !q.Require(p["archived_at"] == nil, 409, "Project changed; refresh and review it again") {
			return nil
		}
		q.Exec("update orka.projects set archived_at=now(),lifecycle_revision=lifecycle_revision+1 where id=$1", project)
	case "restore":
		if !q.Require(p["archived_at"] != nil, 409, "Project changed; refresh and review it again") {
			return nil
		}
		updated := q.Exec(`update orka.projects set archived_at=null,deleted_at=null,purge_after=null,lifecycle_revision=lifecycle_revision+1
			where id=$1 and (purge_after is null or purge_after>clock_timestamp())`, project)
		if !q.Require(updated == 1, 409, "The project restore window has expired") {
			return nil
		}
	}
	if action == "archive" || action == "delete" {
		q.Exec("delete from orka.invites where project_id=$1", project)
		q.Exec("delete from orka.artifact_links where project_id=$1", project)
	}
	receipt := Object{"projectId": project, "action": action, "lifecycleRevision": number(input["expectedRevision"]) + 1}
	if action != "purge" {
		state := q.One(`select archived_at as "archivedAt",deleted_at as "deletedAt",purge_after as "purgeAfter" from orka.projects where id=$1`, project)
		for _, key := range []string{"archivedAt", "deletedAt", "purgeAfter"} {
			receipt[key] = state[key]
		}
	}
	if action == "rename" {
		receipt["name"] = input["name"]
	}
	q.Exec("insert into orka.project_receipts values($1,$2,$3,$4)", user, input["requestId"], Hash(input), receipt)
	return receipt
}
func (s *Store) addSources(q *Queries, user string, input Object) any {
	project := text(input["projectId"])
	row := q.One("select id,source_model from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	if !q.Require(number(row["source_model"]) == 1, 409, "Run the project-source migration before adding folders to this project") {
		return nil
	}
	if !q.Require(q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='owner'", project, user) != nil, 403, "Only project owners can add source folders") {
		return nil
	}
	ids := []string{}
	sources := array(input["sources"])
	for _, source := range sources {
		ids = append(ids, text(field(source, "id")))
	}
	count := number(q.One("select count(*)::int as count from orka.project_sources where project_id=$1 and removed_at is null and merged_into_source_id is null and id<>all($2::uuid[])", project, ids)["count"])
	if !q.Require(count+int64(len(sources)) <= 100, 400, "A project can contain at most 100 source folders") {
		return nil
	}
	for _, raw := range sources {
		source := object(raw)
		prior := q.One("select name,removed_at,merged_into_source_id from orka.project_sources where project_id=$1 and id=$2", project, source["id"])
		if !q.Require(prior == nil || prior["removed_at"] == nil, 409, "This source folder was removed; add it with a new source ID") {
			return nil
		}
		if !q.Require(prior["merged_into_source_id"] == nil, 409, "This source was merged into another source") {
			return nil
		}
		if !q.Require(prior == nil || prior["name"] == source["name"], 409, "Source ID already belongs to another folder") {
			return nil
		}
		q.Exec("insert into orka.project_sources(project_id,id,name) values($1,$2,$3) on conflict do nothing", project, source["id"], source["name"])
	}
	return Object{"sources": values(q.Rows("select id,name from orka.project_sources where project_id=$1 and removed_at is null and merged_into_source_id is null order by name,id", project))}
}

// sourceRemote pins a source to the hashed Git remote of the first folder any
// member connects to it, so other Macs cannot attach a different repository.
// Setting is first-writer-wins and idempotent; only an owner can clear the pin,
// for example after the repository moved. Older desktops never call this, so
// unpinned sources keep their previous behaviour.
func (s *Store) sourceRemote(q *Queries, user, action string, input Object) any {
	project, source := text(input["projectId"]), text(input["sourceId"])
	q.One("select id from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	if q.err != nil || !s.requireActiveSource(q, project, source) {
		return nil
	}
	current := q.One("select remote_key,merged_into_source_id from orka.project_sources where project_id=$1 and id=$2", project, source)
	if action == "reset-source-remote" {
		if !q.Require(q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='owner'", project, user) != nil, 403, "Only project owners can reset a source's repository") {
			return nil
		}
		if !q.Require(current["merged_into_source_id"] == nil, 409, "This source was merged into another source") {
			return nil
		}
		q.Exec("update orka.project_sources set remote_key=null where project_id=$1 and id=$2", project, source)
		s.appendLog(q, project, Object{"action": "project.source_remote_reset", "actor": user, "sourceId": source}, true, nil)
		return Object{"sourceId": source, "remoteKey": nil}
	}
	if current["remote_key"] != nil {
		return Object{"sourceId": source, "remoteKey": current["remote_key"]}
	}
	if !q.Require(current["merged_into_source_id"] == nil, 409, "This source was merged into another source") {
		return nil
	}
	binding := q.One("select repository from orka.source_repositories where project_id=$1 and source_id=$2", project, source)
	repo := object(binding["repository"])
	if text(repo["cloneUrl"]) != "" && !q.Require(githubRepositoryMatchesRemoteKey(repo, text(input["remoteKey"])), 409, "This Git repository does not match the source's GitHub link. Refresh the project and choose the linked repository's checkout.") {
		return nil
	}
	current = q.One("update orka.project_sources set remote_key=$3 where project_id=$1 and id=$2 and remote_key is null returning remote_key", project, source, input["remoteKey"])
	if current != nil {
		s.appendLog(q, project, Object{"action": "project.source_remote_set", "actor": user, "sourceId": source}, true, nil)
	}
	return Object{"sourceId": source, "remoteKey": current["remote_key"]}
}

func (s *Store) requireActiveSource(q *Queries, project string, source any) bool {
	if source == nil {
		return true
	}
	row := q.One("select removed_at from orka.project_sources where project_id=$1 and id=$2", project, source)
	return q.Require(row != nil, 400, "Source folder does not belong to this project") && q.Require(row["removed_at"] == nil, 409, "Source folder was removed from this project")
}

func (s *Store) removeSource(q *Queries, user string, input Object) any {
	project, source := text(input["projectId"]), text(input["sourceId"])
	q.One("select id from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	if !q.Require(q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='owner'", project, user) != nil, 403, "Only project owners can remove source folders") {
		return nil
	}
	row := q.One("select removed_at,merged_into_source_id from orka.project_sources where project_id=$1 and id=$2", project, source)
	if !q.Require(row != nil, 404, "Source folder does not belong to this project") {
		return nil
	}
	if !q.Require(row["merged_into_source_id"] == nil, 409, "This source was merged into another source") {
		return nil
	}
	if row["removed_at"] == nil {
		row = q.One("update orka.project_sources set removed_at=now() where project_id=$1 and id=$2 returning removed_at", project, source)
		q.Exec("update orka.source_repositories set repository='{}'::jsonb,revision=revision+1 where project_id=$1 and source_id=$2", project, source)
		q.Exec("update orka.repository_access_requests set status='canceled',revision=revision+1,updated_at=now(),note='Source folder removed from project' where project_id=$1 and source_id=$2 and status=any($3::text[])", project, source, githubActive)
		s.appendLog(q, project, Object{"action": "project.source_removed", "actor": user, "sourceId": source}, true, nil)
	}
	return Object{"sourceId": source, "removedAt": row["removed_at"]}
}
