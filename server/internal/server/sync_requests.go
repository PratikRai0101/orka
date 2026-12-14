package server

import (
	"context"
	"net/http"
	"strings"
	"unicode"
	"unicode/utf16"
)

// A Hosted MCP connection asks the account's running devices to sync, and
// each device collects its requests when it heartbeats.
const (
	syncHeartbeatPath    = "/v2/sync/heartbeat"
	syncReportPath       = "/v2/sync/report"
	syncHeartbeatSeconds = 60
	// syncCollectLimit bounds the requests one heartbeat hands out. A new
	// request replaces the device's open requests it covers, so few are open.
	syncCollectLimit = 20
	// syncErrorLimit caps a device's error, which get_sync_status shows to
	// every connection of the account.
	syncErrorLimit = 300
	// syncClientLimit is the protocol's limit on the label of the client that
	// asked. A name may be 100 characters of 2 UTF-16 units each, before any
	// "Unverified client" prefix.
	syncClientLimit = 128
)

// syncRoute serves the routes a device calls about its sync. Only the desktop
// heartbeats. The desktop and thencee report runs they finish.
func (a *API) syncRoute(w http.ResponseWriter, r *http.Request, user, path string) (any, bool, error) {
	raw, err := readJSON(w, r)
	if err != nil {
		return nil, false, err
	}
	contract, serve := "syncHeartbeatRequest", a.syncHeartbeat
	if path == syncReportPath {
		contract, serve = "syncReportRequest", a.syncReport
	}
	input, err := ValidateContract(contract, raw)
	if err != nil {
		return nil, false, err
	}
	receipts := path != syncReportPath && r.URL.Query().Get("intake") == "1"
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		answer := serve(q, user, object(input))
		// An app that pushes with ?intake=1 collects the receipts of its
		// uploads with its heartbeat.
		if receipts && answer != nil {
			heartbeat := object(input)
			answer["receipts"] = deliverReceipts(q, user, text(heartbeat["deviceId"]), stringsOf(heartbeat["receiptAcks"]))
		}
		return answer
	})
	return result, false, err
}

// syncHeartbeat records that the device is running, stores the outcomes it
// reports, and hands it the account's news: listed projects with changes,
// active projects it didn't list, and the sync requests waiting for it.
func (a *API) syncHeartbeat(q *Queries, user string, input Object) Object {
	device := text(input["deviceId"])
	syncDevice(q, user, device)
	var run any
	if lastRun := object(input["lastRun"]); lastRun != nil {
		lastRun["error"] = syncError(lastRun["error"])
		run = string(jsonBytes(lastRun))
	}
	q.Exec(`update orka.devices set heartbeat_at=now(),last_seen=now(),executor_version=coalesce(nullif($3,''),executor_version),
		last_run=coalesce($4::jsonb,last_run) where id=$1 and owner=$2`, device, user, text(input["appVersion"]), run)
	if completed := array(input["completed"]); len(completed) > 0 {
		ids, outcomes, errors := []string{}, []string{}, []string{}
		for _, raw := range completed {
			ids = append(ids, text(field(raw, "requestId")))
			outcomes = append(outcomes, text(field(raw, "outcome")))
			errors = append(errors, text(syncError(field(raw, "error"))))
		}
		// Only requests this device collected take an outcome, and only once.
		q.Exec(`update orka.sync_requests r set outcome=c.outcome,completed_at=now(),
			detail=case when c.error='' then null else jsonb_build_object('error',c.error) end
			from unnest($2::uuid[],$3::text[],$4::text[]) as c(id,outcome,error)
			where r.id=c.id and r.device_id=$1 and r.collected_at is not null and r.outcome is null`, device, ids, outcomes, errors)
	}
	listed, cursors, policies := []string{}, []int64{}, []int64{}
	for _, raw := range array(input["projects"]) {
		project := strings.ToLower(text(field(raw, "projectId")))
		if includes(listed, project) {
			continue
		}
		// The pull treats a missing policy revision as stale, so this does too.
		policy := int64(-1)
		if field(raw, "policyRevision") != nil {
			policy = number(field(raw, "policyRevision"))
		}
		listed, cursors, policies = append(listed, project), append(cursors, number(field(raw, "cursor"))), append(policies, policy)
	}
	// The pull's cursor passes events the member can't see, and its hasMore
	// compares the cursor with the project revision. The same comparison is
	// the existence probe here, so no events are read.
	changed := q.Rows(`select p.id from unnest($2::uuid[],$3::bigint[],$4::bigint[]) as l(project_id,cursor,policy_revision)
		join orka.projects p on p.id=l.project_id join orka.members m on m.project_id=p.id and m.user_id=$1
		where p.archived_at is null and p.deleted_at is null and (p.revision>l.cursor or p.governed and p.policy_revision<>l.policy_revision)
		order by p.id`, user, listed, cursors, policies)
	joined := q.Rows(`select p.id from orka.members m join orka.projects p on p.id=m.project_id
		where m.user_id=$1 and p.archived_at is null and p.deleted_at is null and not p.id=any($2::uuid[]) order by p.id`, user, listed)
	// A dropped heartbeat response can leave a request marked collected.
	// Retry after two heartbeats until it expires or the device reports an outcome.
	// The desktop deduplicates repeated notices by request ID.
	rows := q.Rows(`with picked as (update orka.sync_requests set collected_at=coalesce(collected_at,now()),last_delivered_at=now() where id in
			(select id from orka.sync_requests where device_id=$1 and outcome is null and expires_at>now()
			and (collected_at is null or coalesce(last_delivered_at,collected_at)<=now()-interval '2 minutes')
			order by coalesce(last_delivered_at,collected_at) nulls first,created_at,id limit $2 for update skip locked)
			returning id,project_ids,full_sync,created_at,connection_id)
		select r.id,r.project_ids::text[] as project_ids,r.full_sync,r.created_at,d.name as client,c.redirect_uri
		from picked r left join orka.hosted_mcp_connections c on c.id=r.connection_id left join orka.hosted_mcp_clients d on d.id=c.client_id
		order by r.created_at,r.id`, device, syncCollectLimit)
	requests := []Object{}
	for _, row := range rows {
		var client any
		if name := text(row["client"]); name != "" {
			if config := a.Settings.hostedMCP; config != nil {
				name = config.clientLabel(name, text(row["redirect_uri"]))
			}
			client = shortenUTF16(name, syncClientLimit)
		}
		requests = append(requests, Object{"id": row["id"], "projectIds": stringsOf(row["project_ids"]), "full": flag(row["full_sync"]),
			"requestedAt": row["created_at"], "client": client})
	}
	return Object{"changed": rowIDs(changed), "joined": rowIDs(joined), "requests": requests, "nextHeartbeatSeconds": syncHeartbeatSeconds}
}

// syncReport stores a run the device finished as its latest run. A thencee
// sign-in reports only projects in its grant.
func (a *API) syncReport(q *Queries, user string, input Object) Object {
	device := text(input["deviceId"])
	syncDevice(q, user, device)
	cli := q.cliCaller(user) != nil
	projects := []string{}
	for _, raw := range array(input["projects"]) {
		project := strings.ToLower(text(field(raw, "projectId")))
		if includes(projects, project) {
			continue
		}
		if cli {
			a.Store.member(q, user, project)
		}
		projects = append(projects, project)
	}
	run := Object{"finishedAt": stamp(), "outcome": input["outcome"], "trigger": "manual", "projects": len(projects), "error": syncError(input["error"])}
	q.Exec("update orka.devices set last_seen=now(),last_run=$3::jsonb where id=$1 and owner=$2", device, user, string(jsonBytes(run)))
	return Object{"ok": true}
}

// syncDevice checks that the account registered the device as the caller's
// kind. The Orka app writes only its devices' sync state and thencee only
// thencee's, so neither can mark or relabel the other's devices.
func syncDevice(q *Queries, user, device string) {
	kind := "desktop"
	if q.cliCaller(user) != nil {
		kind = "thencee"
	}
	q.Require(q.One("select 1 from orka.devices where id=$1 and owner=$2 and kind=$3", device, user, kind) != nil, 403, "Register this device first")
}

// syncError keeps a device's error as plain text: control characters become
// spaces, invisible formatting characters go, spaces collapse, and the text is
// cut to 300 UTF-16 units. An error with nothing left is none.
func syncError(value any) any {
	cleaned := strings.Join(strings.Fields(strings.Map(func(r rune) rune {
		switch {
		case unicode.IsControl(r):
			return ' '
		case unicode.Is(unicode.Cf, r):
			return -1
		}
		return r
	}, text(value))), " ")
	if cleaned == "" {
		return nil
	}
	return shortenUTF16(cleaned, syncErrorLimit)
}

// shortenUTF16 cuts text to at most limit UTF-16 code units, the length that
// JavaScript and the protocol's limits count, and ends it with "…" if cut.
func shortenUTF16(s string, limit int) string {
	units := 0
	for _, r := range s {
		units += utf16.RuneLen(r)
	}
	if units <= limit {
		return s
	}
	units = 1
	for i, r := range s {
		if units += utf16.RuneLen(r); units > limit {
			return s[:i] + "…"
		}
	}
	return s
}

func rowIDs(rows []Object) []string {
	ids := make([]string, 0, len(rows))
	for _, row := range rows {
		ids = append(ids, text(row["id"]))
	}
	return ids
}

// cleanupSyncRequests ends requests no device collected in time, and those a
// device collected but didn't report on within an hour, and removes requests
// older than a week.
func (s *Store) cleanupSyncRequests(ctx context.Context) error {
	_, err := s.transaction(ctx, func(q *Queries) any {
		q.Exec(`update orka.sync_requests set outcome='expired',completed_at=now() where id in
			(select id from orka.sync_requests where collected_at is null and outcome is null and expires_at<=now()
			order by expires_at limit 500 for update skip locked)`)
		q.Exec(`update orka.sync_requests set outcome='timed_out',completed_at=now() where id in
			(select id from orka.sync_requests where collected_at<=now()-interval '1 hour' and outcome is null
			order by collected_at limit 500 for update skip locked)`)
		q.Exec(`delete from orka.sync_requests where id in
			(select id from orka.sync_requests where created_at<=now()-interval '7 days' order by created_at limit 500 for update skip locked)`)
		return nil
	})
	return err
}
