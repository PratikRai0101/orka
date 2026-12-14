package server

import (
	"context"
	"encoding/base64"
	"sort"
	"strings"
	"unicode/utf8"
)

var operationNames = []string{"search_resources", "get_resource_history", "compare_revisions", "list_skills", "create_memory", "update_plan", hostedMCPUpdateMemoryTool, "get_permissions", "update_permissions", "list_requests", "review_request", "resolve_conflict"}

func (r Reader) operation(ctx context.Context, name string, input Object) (any, error) {
	if name == "search_resources" || name == "list_skills" {
		return r.Store.transaction(ctx, func(q *Queries) any { return r.catalog(q, name, input) })
	}
	project := text(input["projectId"])
	result, err := r.Store.transaction(ctx, func(q *Queries) any {
		q.One("select id from orka.projects where id=$1 for update", project)
		r.Store.member(q, r.User, project)
		if q.err != nil {
			return nil
		}
		switch name {
		case "get_resource_history":
			resource := r.accepted(q, project, text(input["resourceId"]))
			if !q.Require(text(resource["kind"]) != "session", 409, "Session revision history is unavailable; only the latest complete snapshot is retained") {
				return nil
			}
			limit := pageLimit(input)
			before := number(input["beforeRevision"])
			rows := q.Rows("select payload from orka.snapshots where project_id=$1 and resource_id=$2 and ($3::bigint=0 or revision<$3::bigint) order by revision desc limit $4", project, input["resourceId"], before, limit+1)
			items := []Object{}
			for _, row := range rows[:min(limit, len(rows))] {
				snapshot := object(row["payload"])
				if r.historicalReadable(q, snapshot) {
					items = append(items, merge(r.source(snapshot), Object{"deleted": snapshot["deleted"], "files": snapshot["files"]}))
				}
			}
			var next any
			if len(rows) > limit {
				next = field(rows[limit-1]["payload"], "revision")
			}
			return Object{"items": items, "nextBeforeRevision": next}
		case "compare_revisions":
			return r.compare(q, project, input)
		case "create_memory", "update_plan", hostedMCPUpdateMemoryTool:
			if !q.agentSeatMayWrite(r.User, project) {
				return nil
			}
			return r.writeText(q, name, input)
		case "get_permissions":
			return r.permissions(q, input)
		case "update_permissions":
			return r.updatePermissions(q, input)
		case "list_requests":
			return r.listRequests(q, project, input, nil)
		case "review_request":
			request := object(q.One("select payload from orka.review_requests where project_id=$1 and id=$2", project, input["requestId"])["payload"])
			if !q.Require(request != nil, 404, "Request unavailable") {
				return nil
			}
			args := Object{"projectId": project, "id": input["requestId"]}
			action := "request"
			if input["decision"] != nil {
				action = "decide"
				args["decision"] = input["decision"]
				args["previewHash"] = input["previewHash"]
				args["expectedPolicyRevision"] = input["expectedPolicyRevision"]
			}
			result := r.Store.governance(q, r.User, action, args)
			if action == "request" && q.err == nil {
				if !q.Require((number(input["offset"]) == 0 || input["previewHash"] != nil) && (input["previewHash"] == nil || input["previewHash"] == request["previewHash"]), 409, "Proposal changed or previewHash missing; restart inspection") {
					return nil
				}
				return r.requestPreview(q, object(result), number(input["offset"]))
			}
			return result
		case "resolve_conflict":
			if input["action"] != "inspect" {
				if !q.Require(input["requestId"] != nil && input["expectedRevision"] != nil && input["conflictId"] != nil && input["selected"] != nil, 400, "Choose a conflict, version, expectedRevision and requestId") {
					return nil
				}
				if prior := r.priorOperation(q, input, name); prior != nil || q.err != nil {
					return prior
				}
			}
			current := r.accepted(q, project, text(input["resourceId"]))
			if !q.Require(text(current["kind"]) == "session", 400, "Choose a session conflict") {
				return nil
			}
			offset := number(input["offset"])
			if input["action"] == "inspect" && !q.Require((offset == 0 || input["expectedRevision"] != nil) && (input["expectedRevision"] == nil || number(input["expectedRevision"]) == number(current["revision"])), 409, "Conflict changed or revision missing; restart inspection") {
				return nil
			}
			conflicts := []any{}
			for _, raw := range r.Store.conflicts(q, project, text(input["resourceId"])) {
				candidate := object(field(raw, "candidate"))
				if r.historicalReadable(q, candidate) {
					preview := r.source(candidate)
					if input["action"] == "inspect" {
						preview = r.conflictText(q, candidate, offset)
					}
					conflicts = append(conflicts, merge(object(raw), Object{"candidate": preview}))
				}
			}
			if input["action"] == "inspect" {
				return Object{"current": r.conflictText(q, current, offset), "conflicts": conflicts}
			}
			if !q.Require(input["requestId"] != nil && input["expectedRevision"] != nil && input["conflictId"] != nil && input["selected"] != nil, 400, "Choose a conflict, version, expectedRevision and requestId") {
				return nil
			}
			visible := false
			for _, c := range conflicts {
				visible = visible || field(c, "id") == input["conflictId"]
			}
			if !q.Require(visible, 404, "Conflict unavailable") {
				return nil
			}
			device := r.operationDevice(q)
			receipt := r.Store.resolve(q, r.User, Object{"version": 2, "projectId": project, "resourceId": input["resourceId"], "id": input["requestId"], "deviceId": device, "conflictId": input["conflictId"], "expectedRevision": input["expectedRevision"], "action": input["action"], "selected": input["selected"]})
			return r.saveOperation(q, input, name, receipt)
		}
		q.Check(bad("Unknown Orka operation"))
		return nil
	})
	if err != nil && (name == "create_memory" || name == "update_plan" || name == hostedMCPUpdateMemoryTool) {
		r.Store.recordRefusal(ctx, r.User, operationUpload(r.User, name, input), err)
	}
	return result, err
}
func matchesTerms(query string, texts ...string) bool {
	terms := strings.Fields(strings.ToLower(query))
	if len(terms) == 0 {
		return true
	}
	haystack := strings.ToLower(strings.Join(texts, "\n"))
	for _, term := range terms {
		if !strings.Contains(haystack, term) {
			return false
		}
	}
	return true
}

func matchesCatalogQuery(name, query, title, content string) bool {
	if name == "list_skills" {
		query = strings.ToLower(query)
		return strings.Contains(strings.ToLower(title), query) || strings.Contains(strings.ToLower(content), query)
	}
	return matchesTerms(query, title, content)
}

func pageLimit(input Object) int {
	limit := int(number(input["limit"]))
	if limit == 0 {
		return 20
	}
	return limit
}
func (r Reader) accepted(q *Queries, project, id string) Object {
	resource := r.readable(q, project, id)
	if !q.Require(resource != nil, 404, "Resource unavailable") {
		return nil
	}
	return resource
}

// readable returns a resource the reader may read, or nil without failing
// the transaction, so a listing can pass over the rest.
func (r Reader) readable(q *Queries, project, id string) Object {
	resource := r.Store.resource(q, project, id)
	if resource == nil || flag(resource["deleted"]) || !includes([]string{"memory", "plan", "skill", "session"}, text(resource["kind"])) ||
		strings.HasPrefix(text(resource["logicalPath"]), "env/") || !r.Store.canRead(q, r.User, project, id) {
		return nil
	}
	return resource
}
func (r Reader) historicalReadable(q *Queries, snapshot Object) bool {
	if snapshot == nil {
		return false
	}
	for _, id := range stringsOf(snapshot["contextSources"]) {
		if !r.Store.canRead(q, r.User, text(snapshot["projectId"]), id) {
			return false
		}
	}
	return true
}

// fileBytes reads a file of a resource as stored, or nothing when it is over
// 1,000,000 bytes.
func (r Reader) fileBytes(q *Queries, resource, file Object) []byte {
	if number(file["size"]) > 1_000_000 {
		return nil
	}
	data := r.Store.readBlob(q, text(resource["projectId"]), text(file["hash"]))
	if !q.Require(number(file["size"]) == int64(len(data)), 422, "Resource size changed") {
		return nil
	}
	return data
}

func (r Reader) fileText(q *Queries, resource Object, path string) string {
	if resource == nil || flag(resource["deleted"]) {
		return ""
	}
	if text(resource["kind"]) == "session" {
		return r.content(q, resource)
	}
	if path == "" {
		path = "content.md"
		if resource["kind"] == "skill" {
			path = "SKILL.md"
		}
	}
	for _, raw := range array(resource["files"]) {
		file := object(raw)
		if file["path"] != path {
			continue
		}
		data := r.fileBytes(q, resource, file)
		if !utf8.Valid(data) || strings.ContainsRune(string(data), 0) {
			return ""
		}
		return strings.TrimPrefix(string(data), "\ufeff")
	}
	return ""
}

// Stored timestamps use milliseconds. Reserve a suffix beyond nanosecond
// precision so a captured continuation keeps the catalog's ISO timestamp shape
// and the full original sort key. The tier survives changes to the last row.
const (
	lookalikeCatalogSuffix = "0000000001Z"
	capturedCatalogSuffix  = "0000000002Z"
)

// catalogCursor is where a catalog page resumes: the row's sort key. An Only
// me row's updatedAt has microseconds, where a team row's has milliseconds, so
// the two never tie.
func catalogCursor(row Object) Object {
	updated := text(row["sort_at"])
	tier := number(row["tier"])
	if tier != ordinaryContext {
		updated = strings.TrimSuffix(updated, "Z")
		if !strings.Contains(updated, ".") {
			updated += "."
		}
		if tier == rolloutLookalike {
			updated += lookalikeCatalogSuffix
		} else {
			updated += capturedCatalogSuffix
		}
	}
	return Object{"updatedAt": updated, "projectId": row["project_key"], "resourceId": row["resource_key"]}
}

func (r Reader) catalog(q *Queries, name string, input Object) Object {
	return r.catalogPage(q, name, input, nil)
}

// catalogPage lists the team's items, the caller's Only me items, or both in
// one order: tier, then updatedAt, newest first. only is nil for team items.
func (r Reader) catalogPage(q *Queries, name string, input Object, only *onlyMeList) Object {
	project, source := text(input["projectId"]), text(input["sourceId"])
	if !q.Require(source == "" || project != "", 400, "Choose projectId when filtering sourceId") {
		return nil
	}
	if project != "" {
		q.One("select id from orka.projects where id=$1 for share", project)
		r.Store.member(q, r.User, project)
		r.sourceFilter(q, project, source, "")
	}
	cursor := object(input["cursor"])
	updated := text(cursor["updatedAt"])
	tiers, afterTier := "array[0]", ordinaryContext
	kinds := stringsOf(input["kinds"])
	if name == "search_resources" && (len(kinds) == 0 || includes(kinds, "memory")) {
		tiers = contextTiers("r.payload")
		if saved, ok := strings.CutSuffix(updated, lookalikeCatalogSuffix); ok {
			afterTier, updated = rolloutLookalike, strings.TrimSuffix(saved, ".")+"Z"
		} else if saved, ok := strings.CutSuffix(updated, capturedCatalogSuffix); ok {
			afterTier, updated = capturedContext, strings.TrimSuffix(saved, ".")+"Z"
		}
	}
	team, personal, personalKinds, scope := only == nil || only.team, only != nil, []string{}, ""
	if personal {
		personalKinds, scope = only.kinds, only.scope
	}
	// Both halves compare their keys byte by byte. An Only me item has no
	// repository, so a sourceId filter leaves it out.
	rows := q.Rows(`select audience, payload, tier, sort_at, project_key, resource_key from (
		select '`+audienceTeam+`' as audience, r.payload, tier, r.payload->>'updatedAt' collate "C" as sort_at,
			r.project_id::text collate "C" as project_key, r.id::text collate "C" as resource_key
		from orka.resources r join orka.members m on m.project_id=r.project_id join orka.projects p on p.id=r.project_id
		cross join lateral unnest(`+tiers+`) as ranks(tier)
		where $8::boolean and m.user_id=$1 and p.archived_at is null and r.payload->>'deleted'='false'
		and ($2='' or r.project_id::text=$2) and ($3='' or r.payload->>'sourceId'=$3)
		union all
		select '`+audiencePersonal+`', jsonb_build_object('resourceId',item.id,'projectId',item.project_id), 0,
			to_char(item.updated_at at time zone 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') collate "C",
			'`+onlyMeSortProject+`' collate "C", item.id::text collate "C"
		from orka.private_cloud_items item`+onlyMeFiled+`
		where $9::boolean and $3='' and `+onlyMeVisible+` and item.kind=any($10::text[]) and `+onlyMeScope("$11")+`
	) ranked where $4='' or tier>$7 or (tier=$7 and (sort_at,project_key,resource_key)<($4,$5,$6))
	order by tier, sort_at desc, project_key desc, resource_key desc limit 101`, r.User, project, source, updated,
		text(cursor["projectId"]), text(cursor["resourceId"]), afterTier, team, personal, personalKinds, scope)
	// Match scoped reader/blob authorization: lock projects in a stable order,
	// then re-read resources and membership rather than exposing pre-lock bytes.
	projects := []string{}
	for _, row := range rows {
		if row["audience"] == audienceTeam {
			projects = append(projects, text(field(row["payload"], "projectId")))
		}
	}
	projects = unique(projects)
	sort.Strings(projects)
	accessible := map[string]bool{}
	for _, id := range projects {
		q.One("select id from orka.projects where id=$1 for share", id)
		accessible[id] = q.One("select 1 from orka.members m join orka.projects p on p.id=m.project_id where m.project_id=$1 and m.user_id=$2 and p.archived_at is null", id, r.User) != nil
	}

	items := []Object{}
	scanned := 0
	var lastMatch Object
	limit := pageLimit(input)
	query := text(input["query"])
	for i, row := range rows {
		if i == 100 || len(items) == limit {
			break
		}
		scanned++
		scannedResource := object(row["payload"])
		if row["audience"] == audiencePersonal {
			if item := r.onlyMeCatalogItem(q, name, query, scannedResource); item != nil {
				items = append(items, item)
				lastMatch = row
			}
			continue
		}
		projectId := text(scannedResource["projectId"])
		if !accessible[projectId] {
			continue
		}
		resource := r.Store.resource(q, projectId, text(scannedResource["resourceId"]))
		if resource == nil || flag(resource["deleted"]) {
			continue
		}
		kind := policyClass(resource)
		if name == "list_skills" && kind != "skill" || name == "search_resources" && len(kinds) > 0 && !includes(kinds, kind) {
			continue
		}
		if !includes([]string{"memory", "instructions", "plan", "session", "skill"}, kind) || !r.Store.canRead(q, r.User, text(resource["projectId"]), text(resource["resourceId"])) {
			continue
		}
		content := ""
		contentAvailable := true
		if resource["kind"] == "session" {
			total := int64(0)
			for _, file := range array(resource["files"]) {
				total += number(field(file, "size"))
			}
			contentAvailable = total <= 32_000_000
		}
		title := text(resource["title"])
		tier := number(row["tier"])
		titleMatch := matchesCatalogQuery(name, query, title, "")
		readContent := tier != ordinaryContext || !titleMatch
		if readContent && contentAvailable {
			content, contentAvailable = r.catalogText(q, resource)
		}
		if !matchesContextTier(tier, content) || (!titleMatch && (!contentAvailable || !matchesCatalogQuery(name, query, title, content))) {
			continue
		}
		if lastMatch != nil && number(lastMatch["tier"]) < capturedContext && tier == capturedContext {
			// Start a new page when a captured match would follow curated matches.
			scanned--
			break
		}
		item := merge(r.source(resource), Object{"category": kind, "audience": audienceTeam})
		if name == "list_skills" {
			item["snapshotHash"] = skillSnapshotHash(resource["files"])
			item["logicalPath"] = resource["logicalPath"]
			files := []Object{}
			for _, file := range array(resource["files"]) {
				files = append(files, object(file))
			}
			describeSkill(item, files, r.teamSkillFrontmatter(q, resource), text(resource["projectId"]), text(resource["resourceId"]))
		} else {
			if !readContent && resource["kind"] != "session" {
				content, contentAvailable = r.catalogText(q, resource)
			}
			item["excerpt"] = jsSlice(content, 0, 1000)
			item["truncated"] = jsLength(content) > 1000
			if !contentAvailable {
				item["contentUnavailable"] = true
				item["note"] = "Content search is unavailable for this snapshot. Open it in Orka."
			}
		}
		items = append(items, item)
		lastMatch = row
	}
	var next any
	if scanned < len(rows) && scanned > 0 {
		next = catalogCursor(rows[scanned-1])
	}
	scopeNote := "accepted shared resources"
	if personal {
		scopeNote = "accepted shared resources and your Only me items"
	}
	return Object{"items": items, "nextCursor": next, "scope": scopeNote}
}

// teamSkillFrontmatter reads a team skill's frontmatter from its SKILL.md,
// through the cache, so a listing reads each version of the file once. It
// parses the bytes as stored, as onlyMeSkillFrontmatter does, so the entry
// the two share for the same bytes doesn't depend on which reads it first.
func (r Reader) teamSkillFrontmatter(q *Queries, resource Object) skillFrontmatter {
	for _, file := range array(resource["files"]) {
		if field(file, "path") == "SKILL.md" {
			return cachedSkillFrontmatter(text(field(file, "hash")), func() ([]byte, bool) {
				// As in catalogText, a file that can't be read mustn't fail
				// the listing.
				contentQuery := &Queries{ctx: q.ctx, db: q.db}
				data := r.fileBytes(contentQuery, resource, object(file))
				return data, contentQuery.err == nil
			})
		}
	}
	return skillFrontmatter{}
}

func (r Reader) catalogText(q *Queries, resource Object) (string, bool) {
	// An incomplete or oversized session must not abort a cross-project catalog.
	// These readers only inspect blobs; their per-source errors are isolated.
	contentQuery := &Queries{ctx: q.ctx, db: q.db}
	content := r.fileText(contentQuery, resource, "")
	return content, contentQuery.err == nil
}

func (r Reader) compare(q *Queries, project string, input Object) Object {
	resource := r.accepted(q, project, text(input["resourceId"]))
	if !q.Require(text(resource["kind"]) != "session", 409, "Session revision history is unavailable; only the latest complete snapshot is retained") {
		return nil
	}
	snapshots := []Object{}
	for _, key := range []string{"fromRevision", "toRevision"} {
		snapshot := object(q.One("select payload from orka.snapshots where project_id=$1 and resource_id=$2 and revision=$3", project, input["resourceId"], input[key])["payload"])
		if !q.Require(snapshot != nil && r.historicalReadable(q, snapshot), 404, "Revision unavailable") {
			return nil
		}
		snapshots = append(snapshots, snapshot)
	}
	before, after := snapshots[0], snapshots[1]
	files := []Object{}
	paths := []string{}
	b, a := fileMap(before), fileMap(after)
	for path := range b {
		paths = append(paths, path)
	}
	for path := range a {
		paths = append(paths, path)
	}
	paths = unique(paths)
	sort.Strings(paths)
	for _, path := range paths {
		if Canonical(b[path]) != Canonical(a[path]) {
			status := "modified"
			if b[path] == nil {
				status = "added"
			}
			if a[path] == nil {
				status = "removed"
			}
			files = append(files, Object{"path": path, "status": status, "before": b[path], "after": a[path]})
		}
	}
	path := text(input["file"])
	left, right := r.fileText(q, before, path), r.fileText(q, after, path)
	offset := number(input["offset"])
	total := max(jsLength(left), jsLength(right))
	if !q.Require(offset <= int64(total), 400, "Offset exceeds comparison text") {
		return nil
	}
	end := min(offset+20000, int64(total))
	var next any
	if end < int64(total) {
		next = end
	}
	return Object{"from": r.source(before), "to": r.source(after), "changedFiles": files, "metadataChanged": Canonical(merge(resourceInputOnly(before), Object{"files": []any{}})) != Canonical(merge(resourceInputOnly(after), Object{"files": []any{}})), "beforeMetadata": merge(resourceInputOnly(before), Object{"files": []any{}}), "afterMetadata": merge(resourceInputOnly(after), Object{"files": []any{}}), "before": jsSlice(left, offset, min(end, int64(jsLength(left)))), "after": jsSlice(right, offset, min(end, int64(jsLength(right)))), "offset": offset, "nextOffset": next, "note": "Before and after text is paginated for the selected file. Binary files are represented by their manifests. Session text excludes tools, setup and analysis."}
}

// operationDeviceID is the device the Orka plugin's operations run as for user.
func operationDeviceID(user string) string {
	hash := tokenHash("orka-mcp-device:" + user)
	return hash[:8] + "-" + hash[8:12] + "-5" + hash[13:16] + "-a" + hash[17:20] + "-" + hash[20:32]
}

func (r Reader) operationDevice(q *Queries) string {
	id := operationDeviceID(r.User)
	r.Store.device(q, r.User, id, "Orka plugin", nil)
	return id
}
func (r Reader) priorOperation(q *Queries, input Object, name string) any {
	row := q.One("select request_hash,payload from orka.mcp_operations where project_id=$1 and author=$2 and id=$3", input["projectId"], r.User, input["requestId"])
	if row == nil {
		return nil
	}
	if !q.Require(text(row["request_hash"]) == Hash(Object{"name": name, "input": input}), 409, "Retry ID reused with different content") {
		return nil
	}
	result := object(row["payload"])
	if !q.Require(!flag(result["resourceErased"]), 409, "Resource was permanently deleted") {
		return nil
	}
	project := text(input["projectId"])
	if receipt := object(result["receipt"]); receipt["event"] != nil {
		event := r.Store.visibleEvent(q, r.User, project, object(receipt["event"]))
		if !q.Require(event != nil, 403, "Receipt access denied") {
			return nil
		}
		receipt["event"] = event
	}
	if (result["status"] == "approval_required" || result["status"] == "held") && result["request"] != nil {
		request := object(result["request"])
		row := q.One("select payload,content from orka.review_requests where project_id=$1 and id=$2", input["projectId"], request["id"])
		content := object(row["content"])
		if passiveMemory(object(row["payload"])) {
			result = merge(result, Object{"status": "held", "request": heldSummary(object(row["payload"]))})
		}
		if !q.Require(r.Store.requestReadable(q, r.User, text(input["projectId"]), request, content), 403, "Request access denied") {
			return nil
		}
	}
	if event := object(result["event"]); event != nil {
		visible := r.Store.visibleEvent(q, r.User, project, event)
		if !q.Require(visible != nil, 403, "Receipt access denied") {
			return nil
		}
		result["event"] = visible
	}
	return result
}
func (r Reader) saveOperation(q *Queries, input Object, name string, result any) any {
	if q.err == nil {
		q.Exec("insert into orka.mcp_operations values($1,$2,$3,$4,$5)", input["projectId"], r.User, input["requestId"], Hash(Object{"name": name, "input": input}), result)
	}
	return result
}
func (r Reader) writeText(q *Queries, name string, input Object) any {
	project := text(input["projectId"])
	id := text(input["requestId"])
	creating := name == "create_memory"
	var current Object
	incoming := Object{}
	if !creating {
		current = r.accepted(q, project, text(input["resourceId"]))
		kind, unavailable := "memory", "Memory unavailable"
		if name == "update_plan" {
			kind, unavailable = "plan", "Plan unavailable"
		}
		if !q.Require(policyClass(current) == kind, 404, unavailable) {
			return nil
		}
		incoming = resourceInputOnly(current)
	} else {
		incoming = Object{"resourceId": id, "source": "shared", "kind": "memory", "title": input["title"], "logicalPath": "knowledge/" + id + ".md", "deleted": false, "memory": Object{"topic": input["title"], "scope": text(input["scope"]), "provider": "manual", "supersedes": []any{}}}
		if input["sourceId"] != nil {
			incoming["sourceId"] = input["sourceId"]
		}
		if input["mirrorOf"] != nil {
			object(incoming["memory"])["mirrorOf"] = input["mirrorOf"]
		}
		if input["contextSources"] != nil {
			incoming["contextSources"] = input["contextSources"]
		}
	}
	access := r.Store.access(q, r.User, project, incoming)
	mode := text(access["mode"])
	if creating {
		mode = text(access["create"])
	}
	if accessRanks[mode] < accessRanks["suggest"] {
		code, message := r.Store.writeRefusal(q, r.User, project)
		if code == "" {
			message = "Resource write access denied"
		}
		q.RequireCode(false, 403, code, message)
		return nil
	}
	if prior := r.priorOperation(q, input, name); prior != nil || q.err != nil {
		if prior == nil {
			return nil
		}
		return latestIntake(q, r.User, project, id, object(prior))
	}
	if creating && !q.Require(r.Store.resource(q, project, id) == nil, 409, "Resource ID already exists; use a fresh requestId") {
		return nil
	}
	if !creating && number(current["revision"]) != number(input["expectedRevision"]) {
		if name == "update_plan" {
			q.Require(false, 409, "Plan changed; refresh before updating")
		} else {
			q.RequireCode(false, 409, "memory_changed", "Memory changed; refresh before updating")
		}
		return nil
	}
	bytes := []byte(text(input["text"]))
	if !q.Require(len(bytes) <= 1_000_000 && !strings.ContainsRune(string(bytes), 0), 413, "Text exceeds resource limit") {
		return nil
	}
	// Check before storing, so a credential never reaches blob storage.
	if kind := credentialKind(string(bytes)); kind != "" {
		q.Check(credentialRefusal(kind))
		return nil
	}
	hash := r.Store.putBlob(q, project, bytes)
	q.Exec(`insert into orka.blobs(project_id,hash,size,secret_kind) values($1,$2,$3,'')
		on conflict(project_id,hash) do update set secret_kind='' where orka.blobs.secret_kind is null`, project, hash, len(bytes))
	q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, hash, r.User)
	incoming["files"] = []any{Object{"path": "content.md", "hash": hash, "size": len(bytes), "executable": false}}
	if input["title"] != nil {
		incoming["title"] = input["title"]
	}
	incoming = object(q.Contract("resourceInput", incoming))
	device := r.operationDevice(q)
	change := Object{"version": 2, "id": id, "projectId": project, "deviceId": device, "baseRevision": number(input["expectedRevision"]), "resource": incoming}
	if mode == "suggest" {
		request := r.Store.governance(q, r.User, "submit", Object{"projectId": project, "change": change})
		if creating && r.Store.analytics != nil {
			q.productSignals = append(q.productSignals, committedSignal{r.User, "memory_candidate_submitted"})
		}
		status := "approval_required"
		if flag(field(request, "retained")) {
			status = "held"
		}
		return r.saveOperation(q, input, name, latestIntake(q, r.User, project, id, Object{"status": status, "request": request}))
	}
	receipt := r.Store.change(q, r.User, change, ChangeOptions{})
	if summary := r.Store.recordChange(q, r.User, change, receipt, false); summary != nil {
		receipt = merge(receipt, summary)
	}
	if heldMemoryReceipt(receipt) {
		return r.saveOperation(q, input, name, Object{"status": "held", "receipt": receipt})
	}
	if name == "update_plan" && r.Store.analytics != nil && !flag(field(receipt, "conflict")) {
		q.productSignals = append(q.productSignals, committedSignal{r.User, "plan_updated"})
	}
	return r.saveOperation(q, input, name, Object{"status": "published", "receipt": receipt})
}

// operationUpload describes a memory or plan write as an upload
// from the Orka plugin's device. A Hosted MCP call names its connection.
func operationUpload(user, name string, input Object) intakeUpload {
	upload := intakeUpload{id: text(input["requestId"]), project: text(input["projectId"]), audience: audienceTeam, resource: text(input["requestId"]),
		kind: "memory", hash: Hash(Object{"name": name, "input": input}), base: number(input["expectedRevision"]), device: operationDeviceID(user)}
	if name != "create_memory" {
		upload.resource = text(input["resourceId"])
	}
	if name == "update_plan" {
		upload.kind = "plan"
	}
	return upload
}
func (r Reader) permissions(q *Queries, input Object) any {
	project, member := text(input["projectId"]), text(input["memberId"])
	own := r.Store.projectAccess(q, project, r.User)
	if member == "" {
		member = r.User
	}
	if !q.Require(member == r.User || flag(own["owner"]), 403, "Only the Owner may inspect another member's permissions") {
		return nil
	}
	p := r.Store.projectAccess(q, project, member)
	if input["resourceId"] != nil {
		resource := r.accepted(q, project, text(input["resourceId"]))
		return Object{"memberId": member, "resource": r.source(resource), "access": r.Store.access(q, member, project, resource), "policyRevision": p["policyRevision"]}
	}
	access := Object{}
	for _, category := range policyClasses {
		kind, path := category, ""
		if category == "instructions" {
			kind = "memory"
			path = "instructions/AGENTS.md"
		}
		access[category] = r.Store.access(q, member, project, Object{"resourceId": project, "kind": kind, "source": "shared", "logicalPath": path})
	}
	return Object{"memberId": member, "role": p["role"], "knowledgeRole": p["knowledgeRole"], "governed": p["governed"], "policyRevision": p["policyRevision"], "access": access, "rolePolicies": p["rolePolicies"]}
}
func (r Reader) updatePermissions(q *Queries, input Object) any {
	project := text(input["projectId"])
	p := r.Store.projectAccess(q, project, r.User)
	if !q.Require(flag(p["owner"]), 403, "Only the Owner can change sharing permissions") {
		return nil
	}
	if prior := r.priorOperation(q, input, "update_permissions"); prior != nil || q.err != nil {
		return prior
	}
	action := text(input["action"])
	args := Object{"projectId": project, "expectedPolicyRevision": input["expectedPolicyRevision"]}
	if input["memberId"] != nil {
		args["userId"] = input["memberId"]
	}
	switch action {
	case "policy":
		if !q.Require(input["category"] != nil && input["rule"] != nil, 400, "Choose category and rule") {
			return nil
		}
		args["class"] = input["category"]
		args["rule"] = input["rule"]
	case "access":
		if !q.Require(input["resourceId"] != nil && input["memberId"] != nil && input["access"] != nil, 400, "Choose resourceId, memberId and access") {
			return nil
		}
		r.accepted(q, project, text(input["resourceId"]))
		args["resourceId"] = input["resourceId"]
		args["rule"] = input["access"]
	case "inherit":
		if !q.Require(input["memberId"] != nil && (input["resourceId"] != nil) != (input["category"] != nil), 400, "Choose memberId and one resource or category") {
			return nil
		}
		if input["resourceId"] != nil {
			r.accepted(q, project, text(input["resourceId"]))
			args["resourceId"] = input["resourceId"]
		} else {
			args["class"] = input["category"]
		}
	case "member-role":
		if !q.Require(input["memberId"] != nil && input["role"] != nil, 400, "Choose memberId and role") {
			return nil
		}
		args["role"] = input["role"]
	case "save-role-policy":
		if !q.Require(input["policies"] != nil && p["rolePolicies"] != nil, 409, "Use Orka Settings to review migration before saving role policies") {
			return nil
		}
		args["policies"] = input["policies"]
		args["operationId"] = input["requestId"]
	}
	result := r.Store.governance(q, r.User, action, args)
	return r.saveOperation(q, input, "update_permissions", result)
}
func (r Reader) requestClass(q *Queries, request Object) string {
	if class := text(request["requestedClass"]); class != "" {
		return class
	}
	content := object(q.One("select content from orka.review_requests where project_id=$1 and id=$2", request["projectId"], request["id"])["content"])
	if resource := object(content["resource"]); resource != nil {
		return policyClass(resource)
	}
	if target := r.Store.resource(q, text(request["projectId"]), text(request["resourceId"])); target != nil {
		return policyClass(target)
	}
	return ""
}
func (r Reader) listRequests(q *Queries, project string, input Object, kinds []string) Object {
	requests := r.Store.requestRows(q, r.User, project)
	items := []any{}
	for _, raw := range requests {
		request := object(raw)
		if input["status"] != nil && request["status"] != input["status"] {
			continue
		}
		if kinds != nil && !includes(kinds, r.requestClass(q, request)) {
			continue
		}
		items = append(items, request)
	}
	offset := min(int(number(input["offset"])), len(items))
	end := min(offset+pageLimit(input), len(items))
	var next any
	if end < len(items) {
		next = end
	}
	return Object{"items": items[offset:end], "nextOffset": next}
}
func (r Reader) requestPreview(q *Queries, result Object, offset int64) Object {
	// Include bounded file contents so an agent can actually inspect the immutable
	// proposal before sending its preview hash back to Orka's decision workflow.
	content := object(result["content"])
	resource := object(content["resource"])
	if resource == nil {
		return result
	}
	project := text(field(result["request"], "projectId"))
	if resource["kind"] == "session" {
		return merge(result, Object{"proposedConversation": r.conflictText(q, merge(resource, Object{"projectId": project}), offset)})
	}
	files := []Object{}
	total := int64(0)
	for _, raw := range array(resource["files"]) {
		file := object(raw)
		total += number(file["size"])
		if total > 4_000_000 {
			q.Require(false, 413, "Review package exceeds size limit")
			return nil
		}
		data := r.Store.readBlob(q, text(field(result["request"], "projectId")), text(file["hash"]))
		files = append(files, merge(file, Object{"contentBase64": base64.StdEncoding.EncodeToString(data)}))
	}
	return merge(result, Object{"proposedFiles": files})
}

func skillSnapshotHash(files any) string {
	// Go escapes Unicode line separators even with HTML escaping disabled. Native
	// manifests use their literal UTF-8 form; paths cannot contain backslashes.
	value := strings.ReplaceAll(strings.ReplaceAll(string(jsonBytes(files)), `\u2028`, " "), `\u2029`, " ")
	return bytesHash([]byte(value))
}
func (r Reader) conflictText(q *Queries, resource Object, offset int64) Object {
	text := ""
	if !flag(resource["deleted"]) {
		text = r.content(q, resource)
	}
	total := int64(jsLength(text))
	end := min(offset+20000, total)
	start := min(offset, total)
	var next any
	if end < total {
		next = end
	}
	return merge(r.source(resource), Object{"text": jsSlice(text, start, end), "offset": offset, "totalCharacters": total, "nextOffset": next, "truncated": end < total, "representation": "readable conversation; setup, analysis, tool records and nontext content excluded"})
}
