package server

import (
	"context"
	"regexp"
	"strconv"
	"strings"

	"github.com/jackc/pgx/v5"
)

// Retired variable sets still reserve their IDs while their ciphertext and
// access records exist. An ordinary resource must never acquire those rules.
func retainedResourceID(q *Queries, project, id string) bool {
	return validUUID(id) && q.One("select 1 from orka.env_sets where project_id=$1 and id=$2", project, id) != nil
}

// Keep permissions attached to retained records out of the live catalogue.
const liveResourceRule = `not exists(select 1 from orka.env_sets retained where retained.project_id=resource_access.project_id and retained.id=resource_access.resource_id)`

// The request table keeps historical records for the retired category.
// A per-item request stored the set's ID without a category.
const liveReviewRequest = `r.payload->>'requestedClass' is distinct from 'env'
	and r.content->'resource'->>'kind' is distinct from 'env'
	and not (coalesce(pg_input_is_valid(r.payload->>'resourceId','uuid'),false)
		and r.content->'resource'->>'logicalPath' is not distinct from ('env/' || (r.payload->>'resourceId')))
	and not (r.payload->>'requestedClass' is null and r.payload->>'type' is not distinct from 'access'
		and exists(select 1 from orka.env_sets retained where retained.project_id=r.project_id
			and retained.id=case when pg_input_is_valid(r.payload->>'resourceId','uuid') then (r.payload->>'resourceId')::uuid end))`

func publicPolicy(raw any) Object {
	out := clone(object(raw))
	delete(out, "env")
	return out
}

func retiredRequest(q *Queries, project string, request, content Object) bool {
	resource, id := object(content["resource"]), text(request["resourceId"])
	if request["requestedClass"] == "env" || resource["kind"] == "env" ||
		(validUUID(id) && resource["logicalPath"] == "env/"+id) {
		return true
	}
	return request["requestedClass"] == nil && request["type"] == "access" && retainedResourceID(q, project, id)
}

func (s *Store) target(q *Queries, project, id string) Object {
	var r Object
	if validUUID(id) {
		r = s.resource(q, project, id)
	}
	q.Require(r != nil && !flag(r["deleted"]), 404, "Resource unavailable")
	return r
}

func (s *Store) reviewer(q *Queries, user string, request, content Object) bool {
	project := text(request["projectId"])
	if request["decisionKind"] == memoryConflict {
		return flag(s.projectAccess(q, project, user)["owner"]) && s.canReview(q, user, project, object(content["resource"]))
	}
	if text(request["type"]) == "change" {
		return s.canReview(q, user, project, object(content["resource"]))
	}
	if request["requestedClass"] == nil {
		s.target(q, project, text(request["resourceId"]))
	}
	return flag(s.projectAccess(q, project, user)["owner"])
}

// requestClass is the kind a request is about. An unavailable resource has none.
func (s *Store) requestClass(q *Queries, project string, request, content Object) string {
	if class := text(request["requestedClass"]); class != "" {
		return class
	}
	if resource := object(content["resource"]); resource != nil {
		return policyClass(resource)
	}
	return policyClass(s.resource(q, project, text(request["resourceId"])))
}
func (s *Store) requestRows(q *Queries, user, project string) []any {
	result := []any{}
	policy := s.projectAccess(q, project, user)
	cli := q.cliCaller(user)
	for _, row := range q.Rows(`select r.payload,r.content,nr.preview_hash from orka.review_requests r
		left join orka.notification_reads nr on nr.project_id=r.project_id and nr.user_id=$4 and nr.request_id=r.id
		where r.project_id=$1 and ($2 or r.payload->>'decisionKind'=$3) and `+liveReviewRequest+`
		and not exists(select 1 from orka.resources target where target.project_id=r.project_id
			and target.id=case when pg_input_is_valid(r.payload->>'resourceId','uuid') then (r.payload->>'resourceId')::uuid end
			and target.payload->>'deleted'='true') order by r.payload->>'createdAt' desc`, project, policy["governed"], memoryConflict, user) {
		request, content := object(row["payload"]), object(row["content"])
		if cli != nil && !cli.reads(s.requestClass(q, project, request, content)) {
			continue
		}
		if passiveMemory(request) {
			if user == request["author"] && s.requestReadable(q, user, project, request, content) {
				result = append(result, heldSummary(request))
			}
			continue
		}
		canReview := s.reviewer(q, user, request, content)
		if user != text(request["author"]) && !canReview {
			continue
		}
		var existing Object
		if request["requestedClass"] == nil {
			existing = s.resource(q, project, text(request["resourceId"]))
		}
		hidden := existing != nil && !s.canRead(q, user, project, text(request["resourceId"]))
		if hidden && user != text(request["author"]) {
			continue
		}
		stale := text(request["status"]) == "pending" && (number(request["policyRevision"]) != number(policy["policyRevision"]) || (text(request["type"]) == "change" && number(existing["revision"]) != number(request["baseRevision"])) || hidden)
		status := text(request["status"])
		if stale {
			status = "stale"
		}
		seen := row["preview_hash"]
		title := request["title"]
		if hidden {
			title = "Resource access changed"
		}
		result = append(result, merge(request, Object{"title": title, "status": status, "canReview": canReview && !stale, "unread": seen != text(request["previewHash"])+":"+status}))
	}
	return result
}
func (s *Store) setAccess(q *Queries, user, project, id, recipient string, rule Object) {
	p := s.projectAccess(q, project, user)
	r := s.target(q, project, id)
	if !q.Require(flag(p["owner"]), 403, "Only project owners can manage sharing") {
		return
	}
	member := q.One("select role from orka.members where project_id=$1 and user_id=$2", project, recipient)
	if !q.Require(member != nil && text(member["role"]) != "owner", 400, "Choose a current non-owner member") {
		return
	}
	if text(rule["mode"]) != "hidden" {
		for _, source := range stringsOf(r["contextSources"]) {
			if !q.Require(s.canRead(q, recipient, project, source), 403, "Grant access to the source context first") {
				return
			}
		}
	}
	s.setRule(q, project, id, recipient, rule)
	q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
	s.pruneArtifactLinks(q, project)
}
func (q *Queries) Contract(name string, v any) any {
	if q.err != nil {
		return nil
	}
	value, err := ValidateContract(name, v)
	q.Check(err)
	return value
}
func resourceInputOnly(r Object) Object {
	out := Object{}
	for key := range object(contractDocs["resourceInput"]["properties"]) {
		if value, ok := r[key]; ok {
			out[key] = value
		}
	}
	return out
}

// governanceAction runs a governance action in its own transaction. The
// knowledge roles preview only reads, and confirm rechecks its hash and
// revision, so it reads one snapshot without holding the project row that
// sync waits for.
func (s *Store) governanceAction(ctx context.Context, user, action string, input Object) (any, error) {
	run := func(q *Queries) any { return s.governance(q, user, action, input) }
	if action == "knowledge-roles-preview" {
		return s.transactionWithOptions(ctx, pgx.TxOptions{IsoLevel: pgx.RepeatableRead, AccessMode: pgx.ReadOnly}, run)
	}
	return s.transaction(ctx, run)
}

func (s *Store) governance(q *Queries, user, action string, input Object) any {
	project := text(input["projectId"])
	if action != "knowledge-roles-preview" {
		q.Exec("select id from orka.projects where id=$1 for update", project)
	}
	p := s.projectAccess(q, project, user)
	if q.err != nil {
		return nil
	}
	switch action {
	case "activate", "policy", "inherit", "save-role-policy", "member-role", "transfer-ownership", "knowledge-roles-confirm", "knowledge-role":
		defer s.pruneArtifactLinks(q, project)
	}
	if includes([]string{"role-policy", "save-role-policy", "policy-operation", "migration-preview", "member-role", "transfer-ownership", "leave-project"}, action) {
		return s.rolePolicyAction(q, user, action, input)
	}
	if includes([]string{"knowledge-roles-preview", "knowledge-roles-confirm", "knowledge-role"}, action) {
		return s.knowledgeRoleAction(q, user, project, p, action, input)
	}
	if p["rolePolicies"] != nil && includes([]string{"activate", "policy", "inherit", "access", "sharing-lock", "request-access"}, action) {
		q.Require(false, 409, "This project uses role policies. Review Permissions in Settings.")
		return nil
	}
	owner := func() bool {
		return q.Require(flag(p["owner"]), 403, "Only project owners can change project permissions")
	}
	current := func(expected any) bool {
		return q.Require(expected != nil && number(expected) == number(p["policyRevision"]), 409, "Permissions changed; refresh and review again")
	}
	switch action {
	case "logs":
		v := clone(input)
		if _, exists := v["limit"]; !exists {
			v["limit"] = 25
		}
		limitField := intField(1)
		limitField.Max = 100
		v = q.Parse(v, scopeShape(map[string]Field{"before": optional(strField(0, 0)), "limit": limitField}))
		if v["before"] != nil && !q.Require(regexp.MustCompile(`^\d+$`).MatchString(text(v["before"])), 400, "Invalid request") {
			return nil
		}
		limit := int(number(v["limit"]))
		rows := q.Rows(`select id::text,payload from orka.management_logs l
			where project_id=$1 and ($2 or project_wide or actor=$3 or subject=$3) and ($4::bigint is null or id<$4::bigint)
			and payload->>'category' is distinct from 'env' and payload->>'action' is distinct from 'env.replaced'
			and not exists(select 1 from orka.review_requests r where r.project_id=l.project_id
				and r.id=case when pg_input_is_valid(l.payload->>'requestId','uuid') then (l.payload->>'requestId')::uuid end
				and not (`+liveReviewRequest+`))
			order by id desc limit $5`, project, p["owner"], user, v["before"], limit+1)
		items := []any{}
		for _, row := range rows[:min(limit, len(rows))] {
			items = append(items, merge(object(row["payload"]), Object{"id": row["id"]}))
		}
		var next any
		if len(rows) > limit && len(items) > 0 {
			next = field(items[len(items)-1], "id")
		}
		return Object{"items": items, "next": next}
	case "installation":
		v := q.Parse(input, scopeShape(map[string]Field{"resourceId": uuidField(), "expectedRevision": intField(1)}))
		resource := s.resource(q, project, text(v["resourceId"]))
		if !q.Require(resource != nil && text(resource["kind"]) == "skill" && !flag(resource["deleted"]) && s.canRead(q, user, project, text(v["resourceId"])), 404, "Skill unavailable") {
			return nil
		}
		if !q.Require(number(resource["revision"]) == number(v["expectedRevision"]), 409, "Skill changed; refresh before installing") {
			return nil
		}
		return Object{"resource": resource, "access": s.access(q, user, project, resource)}
	case "catalog":
		q.Parse(input, scopeShape(nil))
		members := values(q.Rows(`select m.user_id as id,m.role,`+knowledgeRoleColumn+` as "knowledgeRole",coalesce(a.name,profile.display_name,e.label,'Member ' || left(m.user_id::text,8)) as name,e.email,profile.display_name as "displayName",profile.avatar_url as "avatarUrl",profile.avatar_data as "avatarData",
			case when a.id is not null then 'agent' end as kind
			from orka.members m join orka.projects p on p.id=m.project_id left join orka.env_profiles e on e.user_id=m.user_id left join orka.profiles profile on profile.user_id=m.user_id
			left join orka.agent_seats a on a.project_id=m.project_id and a.id=m.user_id where m.project_id=$1 order by m.role,name,m.user_id`, project))
		pendingInvites := []any{}
		if flag(p["owner"]) || (text(p["role"]) == "admin" && p["rolePolicies"] != nil) {
			// The role shown is the one the latest invite gives on joining.
			pendingInvites = values(q.Rows(`select i.email,max(i.expires_at) as "expiresAt",
				case when $2 then coalesce((array_agg(i.knowledge_role order by i.expires_at desc))[1],'consumer') end as "knowledgeRole"
				from orka.invites i where i.project_id=$1 and i.email is not null and i.expires_at>now() and not exists(select 1 from orka.members m join orka.env_profiles p on p.user_id=m.user_id where m.project_id=i.project_id and lower(p.email)=i.email) group by i.email order by i.email`, project, p["knowledgeRoles"]))
		}
		access := Object{}
		for _, category := range policyClasses {
			kind, path := category, ""
			if category == "instructions" {
				kind, path = "memory", "instructions/AGENTS.md"
			}
			access[category] = s.access(q, user, project, Object{"resourceId": project, "kind": kind, "source": "shared", "logicalPath": path})
		}
		memberRules, resourceRules := []any{}, []any{}
		count := int64(0)
		if flag(p["owner"]) {
			memberRules = values(q.Rows(`select user_id as "userId",class,rule from orka.member_policy where project_id=$1 and class<>'env'`, project))
			count = number(q.One("select count(*) from orka.resources where project_id=$1 and payload->>'deleted'='false'", project)["count"])
		}
		if flag(p["owner"]) || p["rolePolicies"] != nil {
			resourceRules = values(q.Rows(`select resource_id as "resourceId",user_id as "userId",rule from orka.resource_access where project_id=$1 and (user_id=$2 or $3) and `+liveResourceRule, project, user, p["owner"]))
		}
		if q.cliCaller(user) != nil {
			// A CLI sees the members and its own access, not invitations or rules.
			pendingInvites, memberRules, resourceRules = []any{}, []any{}, []any{}
		}
		return merge(p, Object{"access": access, "members": members, "pendingInvites": pendingInvites, "memberRules": memberRules, "resourceRules": resourceRules, "resourceCount": count, "policy": publicPolicy(p["policy"]), "requests": s.requestRows(q, user, project)})
	case "activate":
		// Older desktops still send the retired category when enabling
		// permissions. Preserve any stored rule but ignore that input field.
		input = clone(input)
		if rules := object(input["rules"]); rules != nil {
			input["rules"] = publicPolicy(rules)
		}
		v := q.Parse(input, versionedShape(map[string]Field{"rules": contractField("projectRules")}))
		if !owner() || !current(v["expectedPolicyRevision"]) {
			return nil
		}
		for _, raw := range object(v["rules"]) {
			if !q.Require(!flag(field(raw, "canShare")), 400, "Only project owners manage sharing") {
				return nil
			}
		}
		if !q.Require(!flag(p["governed"]), 409, "Project already uses resource permissions") {
			return nil
		}
		rules := object(v["rules"])
		if old, ok := object(p["policy"])["env"]; ok {
			rules["env"] = old
		}
		q.Exec("update orka.projects set governed=true,policy=$2,policy_revision=policy_revision+1 where id=$1", project, rules)
		s.appendLog(q, project, Object{"action": "permissions.enabled", "actor": user}, true, nil)
		return Object{"governed": true, "policyRevision": number(p["policyRevision"]) + 1}
	}
	if action == "requests" {
		q.Parse(input, scopeShape(nil))
		return s.requestRows(q, user, project)
	}
	if includes([]string{"request", "read-notification", "decide"}, action) {
		return s.reviewAction(q, user, project, p, action, input)
	}
	// Only me saving is a project setting, with or without resource permissions.
	if action == "private-saving" {
		v := q.Parse(input, scopeShape(map[string]Field{"enabled": boolField()}))
		if !q.Require(flag(p["owner"]), 403, "Only the project Owner can change Only me saving") {
			return nil
		}
		enabled := flag(v["enabled"])
		if q.One("update orka.projects set private_saving=$2 where id=$1 and private_saving<>$2 returning id", project, enabled) != nil {
			s.appendLog(q, project, Object{"action": "project.private_saving_set", "actor": user, "enabled": enabled}, true, nil)
		}
		return Object{"privateSaving": enabled}
	}
	if !q.Require(flag(p["governed"]), 409, "Activate resource permissions first") {
		return nil
	}
	switch action {
	case "policy":
		v := q.Parse(input, versionedShape(map[string]Field{"class": contractField("policyClassSchema"), "userId": optional(uuidField()), "rule": contractField("classRule")}))
		rule := object(v["rule"])
		if !owner() || !q.Require(!flag(rule["canShare"]), 400, "Only project owners manage sharing") || !current(v["expectedPolicyRevision"]) {
			return nil
		}
		if v["userId"] != nil {
			if !q.Require(q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='member'", project, v["userId"]) != nil, 400, "Choose a current member") {
				return nil
			}
			q.Exec("insert into orka.member_policy values($1,$2,$3,$4) on conflict(project_id,user_id,class) do update set rule=excluded.rule", project, v["userId"], v["class"], rule)
		} else {
			q.Exec("update orka.projects set policy=$2 where id=$1", project, merge(object(p["policy"]), Object{text(v["class"]): rule}))
		}
		q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
		event := Object{"action": "permissions.updated", "actor": user, "category": v["class"], "mode": rule["mode"], "canAdd": text(rule["create"]) != "hidden"}
		if v["userId"] != nil {
			event["subject"] = v["userId"]
		}
		s.appendLog(q, project, event, v["userId"] == nil, nil)
		return Object{"policyRevision": number(p["policyRevision"]) + 1}
	case "inherit":
		v := q.Parse(input, versionedShape(map[string]Field{"userId": uuidField(), "class": optional(contractField("policyClassSchema")), "resourceId": optional(uuidField())}))
		if !owner() || !current(v["expectedPolicyRevision"]) || !q.Require((v["class"] != nil) != (v["resourceId"] != nil), 400, "Choose one permission override") {
			return nil
		}
		if v["class"] != nil {
			q.Exec("delete from orka.member_policy where project_id=$1 and user_id=$2 and class=$3", project, v["userId"], v["class"])
		} else {
			if !q.Require(!retainedResourceID(q, project, text(v["resourceId"])), 404, "Resource unavailable") {
				return nil
			}
			q.Exec("delete from orka.resource_access where project_id=$1 and user_id=$2 and resource_id=$3", project, v["userId"], v["resourceId"])
		}
		q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
		event := Object{"action": "permissions.reset", "actor": user, "subject": v["userId"]}
		if v["class"] != nil {
			event["category"] = v["class"]
		}
		s.appendLog(q, project, event, false, nil)
		return Object{"policyRevision": number(p["policyRevision"]) + 1}
	case "access":
		v := q.Parse(input, versionedShape(map[string]Field{"resourceId": uuidField(), "userId": uuidField(), "rule": contractField("accessRule")}))
		rule := object(v["rule"])
		if !owner() || !q.Require(!flag(rule["canShare"]), 400, "Only project owners manage sharing") || !current(v["expectedPolicyRevision"]) {
			return nil
		}
		s.setAccess(q, user, project, text(v["resourceId"]), text(v["userId"]), rule)
		s.appendLog(q, project, Object{"action": "access.granted", "actor": user, "subject": v["userId"], "mode": rule["mode"]}, false, nil)
		return Object{"policyRevision": number(p["policyRevision"]) + 1}
	case "resource":
		v := q.Parse(input, scopeShape(map[string]Field{"resourceId": uuidField()}))
		r := s.target(q, project, text(v["resourceId"]))
		access := s.requireAccess(q, user, project, r, "read", false)
		rules := []any{}
		if flag(access["canShare"]) {
			rules = values(q.Rows(`select user_id as "userId",rule from orka.resource_access where project_id=$1 and resource_id=$2`, project, v["resourceId"]))
		}
		return Object{"access": access, "rules": rules}
	case "submit":
		request := s.submitReview(q, user, project, p, input)
		s.recordSubmit(q, user, object(input["change"]), object(request))
		return request
	case "request-access":
		return s.requestAccess(q, user, project, p, input)
	case "remove-member":
		v := q.Parse(input, versionedShape(map[string]Field{"userId": uuidField()}))
		if !q.Require(flag(p["owner"]) || p["rolePolicies"] != nil && text(p["role"]) == "admin", 403, "Only the Owner or an Admin can remove Members") || !current(v["expectedPolicyRevision"]) {
			return nil
		}
		removed := q.One("delete from orka.members where project_id=$1 and user_id=$2 and user_id<>$3 and (role='member' or ($4 and role='admin')) returning user_id", project, v["userId"], user, p["owner"])
		if !q.Require(removed != nil, 400, "Choose a current non-owner member") {
			return nil
		}
		q.Exec(`update orka.review_requests r set payload=jsonb_set(payload,'{status}','"stale"') where project_id=$1 and author=$2 and payload->>'status'='pending' and `+liveReviewRequest, project, v["userId"])
		q.Exec("delete from orka.member_policy where project_id=$1 and user_id=$2 and class<>'env'", project, v["userId"])
		q.Exec("delete from orka.resource_access where project_id=$1 and user_id=$2 and "+liveResourceRule, project, v["userId"])
		q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
		s.appendLog(q, project, Object{"action": "member.removed", "actor": user, "subject": v["userId"]}, true, nil)
		return Object{"ok": true}

	}
	q.Check(bad("Unknown permissions action"))
	return nil
}

func (s *Store) submitReview(q *Queries, user, project string, p, input Object) any {
	v := q.Parse(input, scopeShape(map[string]Field{"change": contractField("change")}))
	change := object(v["change"])
	if !q.Require(text(change["projectId"]) == project, 400, "Project mismatch") {
		return nil
	}
	prior := q.One("select * from orka.review_requests where project_id=$1 and id=$2", project, change["id"])
	if prior != nil {
		if !q.Require(text(prior["author"]) == user && text(prior["request_hash"]) == Hash(v), 409, "Retry ID reused with different content") {
			return nil
		}
		existing := s.resource(q, project, text(field(change["resource"], "resourceId")))
		target := existing
		if target == nil {
			target = object(change["resource"])
		}
		s.requireAccess(q, user, project, target, "suggest", existing == nil)
		q.Require(s.requestReadable(q, user, project, object(prior["payload"]), object(prior["content"])), 403, "Request access denied")
		priorRequest := object(prior["payload"])
		if passiveMemory(priorRequest) {
			return heldSummary(priorRequest)
		}
		return priorRequest
	}
	preview := s.change(q, user, change, ChangeOptions{Preview: true})
	if heldMemoryReceipt(preview) {
		row := q.One("select payload from orka.review_requests where project_id=$1 and id=$2", project, change["id"])
		return heldSummary(object(row["payload"]))
	}
	if !q.Require(!flag(preview["conflict"]), 409, "Resolve the session conflict before suggesting changes") {
		return nil
	}
	prepared := object(q.Contract("resourceInput", resourceInputOnly(object(field(preview["event"], "resource")))))
	existing := s.resource(q, project, text(prepared["resourceId"]))
	content := Object{"change": merge(change, Object{"baseRevision": number(existing["revision"])}), "resource": prepared}
	request := Object{"id": change["id"], "projectId": project, "author": user, "type": "change", "resourceId": prepared["resourceId"], "title": prepared["title"], "status": "pending", "baseRevision": number(existing["revision"]), "policyRevision": p["policyRevision"], "previewHash": Hash(prepared), "createdAt": stamp()}
	q.Exec("insert into orka.review_requests values($1,$2,$3,$4,$5,$6)", project, request["id"], user, Hash(v), request, content)
	s.appendLog(q, project, Object{"action": "request.created", "actor": user, "subject": user, "requestId": request["id"], "requestType": "change"}, false, "created:"+text(request["id"]))
	return request
}
func (s *Store) requestAccess(q *Queries, user, project string, p, input Object) any {
	v := q.Parse(input, scopeShape(map[string]Field{"id": uuidField(), "resourceId": optional(uuidField()), "class": optional(contractField("policyClassSchema")), "mode": enumField("read", "suggest", "publish")}))
	if !q.Require((v["resourceId"] != nil) != (v["class"] != nil), 400, "Invalid request") {
		return nil
	}
	if v["resourceId"] != nil {
		s.target(q, project, text(v["resourceId"]))
	}
	resourceID := v["resourceId"]
	title := "Resource access request"
	if resourceID == nil {
		resourceID = project
	}
	request := Object{"id": v["id"], "projectId": project, "author": user, "type": "access", "resourceId": resourceID, "status": "pending", "baseRevision": 0, "policyRevision": p["policyRevision"], "previewHash": Hash(v), "requestedMode": v["mode"], "createdAt": stamp()}
	if v["class"] != nil {
		request["requestedClass"] = v["class"]
		title = map[string]string{"instructions": "Memories", "memory": "Memories", "skill": "Skills", "plan": "Plans", "session": "Sessions"}[text(v["class"])] + " access request"
	}
	request["title"] = title
	inserted := q.One("insert into orka.review_requests values($1,$2,$3,$4,$5,$6) on conflict do nothing returning id", project, v["id"], user, Hash(v), request, Object{})
	if inserted == nil {
		old := q.One("select * from orka.review_requests where project_id=$1 and id=$2", project, v["id"])
		q.Require(text(old["author"]) == user && text(old["request_hash"]) == Hash(v), 409, "Retry ID reused with different content")
		return old["payload"]
	}
	event := Object{"action": "request.created", "actor": user, "subject": user, "requestId": request["id"], "requestType": "access", "mode": v["mode"]}
	if v["class"] != nil {
		event["category"] = v["class"]
	}
	s.appendLog(q, project, event, false, "created:"+text(request["id"]))
	return request
}

func (s *Store) reviewAction(q *Queries, user, project string, p Object, action string, input Object) any {
	v := q.Parse(input, scopeShape(map[string]Field{"id": uuidField(), "decision": optional(enumField("approve", "reject")), "memoryChoice": optional(enumField("keep_current", "accept_incoming")), "previewHash": optional(strField(0, 0)), "expectedPolicyRevision": optional(intField(0))}))
	row := q.One("select * from orka.review_requests where project_id=$1 and id=$2 for update", project, v["id"])
	if !q.Require(row != nil, 404, "Request unavailable") {
		return nil
	}
	request := object(row["payload"])
	content := object(row["content"])
	if !q.Require(!retiredRequest(q, project, request, content) && !flag(s.resource(q, project, text(request["resourceId"]))["deleted"]), 404, "Request unavailable") {
		return nil
	}
	if cli := q.cliCaller(user); cli != nil && !q.Require(cli.reads(s.requestClass(q, project, request, content)), 404, "Request unavailable") {
		return nil
	}
	if !q.Require(flag(p["governed"]) || request["decisionKind"] == memoryConflict, 409, "Activate resource permissions first") {
		return nil
	}
	canReview := s.reviewer(q, user, request, content)
	if !q.Require(user == text(request["author"]) || canReview, 403, "Request access denied") {
		return nil
	}
	if action == "read-notification" {
		status := text(request["status"])
		for _, raw := range s.requestRows(q, user, project) {
			if field(raw, "id") == request["id"] {
				status = text(field(raw, "status"))
			}
		}
		q.Exec("insert into orka.notification_reads values($1,$2,$3,$4) on conflict(project_id,user_id,request_id) do update set preview_hash=excluded.preview_hash", project, user, v["id"], text(request["previewHash"])+":"+status)
		return Object{"ok": true}
	}
	if text(request["type"]) == "change" && !q.Require(s.requestReadable(q, user, project, request, content), 403, "Request access denied") {
		return nil
	}
	if action == "request" {
		if passiveMemory(request) {
			request, canReview = heldSummary(s.inspectMemoryHold(q, project, request, content)), false
		}
		audience := []any{}
		result := Object{"request": merge(request, Object{"canReview": canReview}), "content": content, "audience": audience}
		if request["decisionKind"] == memoryConflict {
			detail := clone(content)
			detail["memoryDecision"] = Object{"currentText": s.memoryDecisionText(q, project, object(content["keepResource"])), "proposedText": s.memoryDecisionText(q, project, object(content["resource"]))}
			result["content"] = detail

		}
		if text(request["type"]) == "change" {
			base := q.One("select payload from orka.snapshots where project_id=$1 and resource_id=$2 and revision=$3", project, request["resourceId"], request["baseRevision"])
			if base != nil {
				result["base"] = base["payload"]
			}
			prepared := object(content["resource"])
			restore := q.asAccount()
			for _, member := range q.Rows("select user_id from orka.members where project_id=$1", project) {
				reader := text(member["user_id"])
				r := s.resource(q, project, text(prepared["resourceId"]))
				if r == nil {
					r = prepared
				}
				if text(s.access(q, reader, project, r)["mode"]) == "hidden" {
					continue
				}
				readable := true
				for _, source := range stringsOf(prepared["contextSources"]) {
					if !s.canRead(q, reader, project, source) {
						readable = false
						break
					}
				}
				if readable {
					audience = append(audience, reader)
				}
			}
			restore()
			result["audience"] = audience
		} else {
			result["base"] = nil
		}
		return result
	}
	if !q.Require(!passiveMemory(request), 409, "Memory is retained without a decision") || !q.Require(canReview, 403, "Review permission required") {
		return nil
	}
	if text(request["status"]) != "pending" {
		return request
	}
	if !q.Require(v["decision"] != nil && v["previewHash"] == request["previewHash"], 409, "Review the exact proposed version first") || !q.Require(v["expectedPolicyRevision"] != nil && number(v["expectedPolicyRevision"]) == number(p["policyRevision"]), 409, "Permissions changed; refresh and review again") {
		return nil
	}
	if text(v["decision"]) == "approve" {
		if !q.Require(!(p["rolePolicies"] != nil && text(request["type"]) == "access"), 409, "This project now uses role policies. Review the person's role in Settings instead of granting an individual exception. The pending request is retained.") {
			return nil
		}
		author := s.projectAccess(q, project, text(request["author"]))
		if !q.Require(flag(author["governed"]), 403, "Proposer access changed") {
			return nil
		}
		if number(request["policyRevision"]) != number(p["policyRevision"]) {
			request["status"] = "stale"
		} else if text(request["type"]) == "access" {
			if request["requestedClass"] != nil {
				if !q.Require(flag(p["owner"]), 403, "Only project owners can change project permissions") || !q.Require(!flag(author["owner"]), 400, "This member already owns the project") {
					return nil
				}
				categories := []string{text(request["requestedClass"])}
				if categories[0] == "memory" {
					categories = []string{"instructions", "memory"}
				}
				for _, category := range categories {
					existing := object(q.One("select rule from orka.member_policy where project_id=$1 and user_id=$2 and class=$3", project, request["author"], category)["rule"])
					if existing == nil {
						existing = object(field(p["policy"], category))
					}
					mode := text(request["requestedMode"])
					if accessRanks[text(existing["mode"])] > accessRanks[mode] {
						mode = text(existing["mode"])
					}
					q.Exec("insert into orka.member_policy values($1,$2,$3,$4) on conflict(project_id,user_id,class) do update set rule=excluded.rule", project, request["author"], category, merge(existing, Object{"mode": mode}))
				}
				q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
			} else {
				s.setAccess(q, user, project, text(request["resourceId"]), text(request["author"]), Object{"mode": request["requestedMode"], "canShare": false})
			}
			request["status"] = "approved"
		} else {
			proposed := object(q.Contract("change", content["change"]))
			prepared := object(q.Contract("resourceInput", content["resource"]))
			existing := s.resource(q, project, text(request["resourceId"]))
			legacy := p["rolePolicies"] != nil && s.preservedReview(q, request)
			if !legacy {
				r := existing
				if r == nil {
					r = prepared
				}
				s.requireAccess(q, text(request["author"]), project, r, "suggest", existing == nil)
			}
			if number(existing["revision"]) != number(request["baseRevision"]) {
				request["status"] = "stale"
			} else {
				saved := q.ctx
				q.ctx = context.WithValue(saved, resourceApproverKey{}, user)
				receipt := s.change(q, text(request["author"]), merge(proposed, Object{"resource": prepared}), ChangeOptions{Review: true, Exact: true, LegacyReview: legacy})
				q.ctx = saved
				request["status"] = "approved"
				settleIntake(q, text(request["author"]), project, text(request["id"]), intakeOutcome{status: intakeKept, revision: number(field(receipt["event"], "revision"))})
			}
		}
	} else {
		request["status"] = "rejected"
	}
	request["reviewer"] = user
	event := Object{"action": "request." + text(request["status"]), "actor": user, "subject": request["author"], "requestId": request["id"], "requestType": request["type"], "status": request["status"]}
	if request["requestedClass"] != nil {
		event["category"] = request["requestedClass"]
	}
	if request["requestedMode"] != nil {
		event["mode"] = request["requestedMode"]
	}
	decisionKey := "decision:" + text(request["id"])
	if request["decisionKind"] == memoryConflict {
		// A stale decision and the eventual decision on its refreshed preview share a request ID.
		decisionKey += ":" + text(request["previewHash"])
	}
	s.appendLog(q, project, event, false, decisionKey)
	q.Exec("update orka.review_requests set payload=$3 where project_id=$1 and id=$2", project, v["id"], request)
	if request["type"] == "change" && request["status"] != "approved" {
		reason := reasonRejectedInReview
		if request["status"] == "stale" {
			reason = reasonStaleInReview
		}
		settleIntake(q, text(request["author"]), project, text(request["id"]), intakeOutcome{status: intakeDropped, reason: reason})
	}
	return request
}

type resetPageCursor struct {
	revision int64
	id       string
}

func parseResetPageCursor(value string) (resetPageCursor, bool) {
	parts := strings.SplitN(value, ":", 2)
	if len(parts) != 2 || !validUUID(parts[1]) {
		return resetPageCursor{}, false
	}
	revision, err := strconv.ParseInt(parts[0], 10, 64)
	if err != nil || revision < 0 || revision > 9007199254740991 {
		return resetPageCursor{}, false
	}
	return resetPageCursor{revision: revision, id: parts[1]}, true
}

func (c resetPageCursor) String() string {
	return strconv.FormatInt(c.revision, 10) + ":" + c.id
}

func (s *Store) pull(q *Queries, user, project string, cursor, policyRevision int64, resetCursor *resetPageCursor, resetPage, supported bool) Object {
	s.scoreLegacyMemoryHolds(q, user, project)
	q.pullPermissions = &pullPermissions{
		user: user, project: project, resources: make(map[string]Object),
		resourceRules: make(map[string]Object), memberRules: make(map[string]Object),
		decisions: make(map[accessInput]Object), shareProject: true,
	}
	defer func() { q.pullPermissions = nil }()
	p := s.projectAccess(q, project, user)
	if !q.Require(!flag(p["governed"]) || supported, 409, "Update Orka to use this project's resource permissions") {
		return nil
	}
	maximum := q.pullPermissions.revision
	if !q.Require(cursor <= maximum, 400, "Cursor is ahead of project") {
		return nil
	}
	reset := flag(p["governed"]) && (policyRevision != number(p["policyRevision"]) || resetCursor != nil)
	paginateReset := resetPage || resetCursor != nil
	scanned := []Object{}
	resetHasMore := false
	nextResetCursor := ""
	if reset {
		query := "select id,revision,payload from orka.resources where project_id=$1"
		args := []any{project}
		if resetCursor != nil {
			query += " and (revision,id)>($2::bigint,$3::uuid)"
			args = append(args, resetCursor.revision, resetCursor.id)
		}
		query += " order by revision,id"
		if paginateReset {
			query += " limit 201"
		}
		rows := q.Rows(query, args...)
		if paginateReset {
			resetHasMore = len(rows) > 200
			if resetHasMore {
				rows = rows[:200]
			}
		}
		ids := []string{}
		for _, row := range rows {
			ids = append(ids, text(row["id"]))
		}
		conflicts := map[string][]any{}
		if len(ids) > 0 {
			for _, row := range q.Rows("select resource_id,payload from orka.conflicts where project_id=$1 and not resolved and resource_id=any($2::uuid[]) order by id", project, ids) {
				id := text(row["resource_id"])
				conflicts[id] = append(conflicts[id], row["payload"])
			}
		}
		for _, row := range rows {
			r := object(row["payload"])
			id := text(r["resourceId"])
			cs := conflicts[id]
			if cs == nil || flag(r["deleted"]) {
				cs = []any{}
			}
			scanned = append(scanned, Object{"revision": r["revision"], "resource": r, "conflicts": cs, "activity": nil})
		}
		if resetHasMore {
			last := rows[len(rows)-1]
			nextResetCursor = resetPageCursor{revision: number(last["revision"]), id: text(last["id"])}.String()
		}
	} else {
		for _, row := range q.Rows("select payload from orka.events where project_id=$1 and revision>$2 order by revision limit 200", project, cursor) {
			scanned = append(scanned, object(row["payload"]))
		}
	}
	events, presence := []any{}, []any{}
	for _, event := range scanned {
		if reset {
			// Reset resources are already the current server snapshot. Avoid the
			// normal feed's per-event session and duplicate access lookups.
			r := object(event["resource"])
			access := s.access(q, user, project, r)
			if accessRanks[text(access["mode"])] < 1 {
				continue
			}
			events = append(events, merge(event, Object{"resource": merge(r, Object{"access": access})}))
			continue
		}
		// Feed replay must use current complete session files. Mutation receipts
		// intentionally keep their original ACK manifests for local bindings.
		visible := s.visibleEvent(q, user, project, s.currentSessionEvent(q, project, event))
		if visible != nil {
			r := object(visible["resource"])
			events = append(events, merge(visible, Object{"resource": merge(r, Object{"access": s.access(q, user, project, r)})}))
		}
	}
	// The owner sees a device's own name. Teammates see only a public platform
	// name, whatever the stored public name holds.
	for _, row := range q.Rows(`select p.resource_id,p.device_id,p.owner,
		case when d.owner=$2 then coalesce(d.private_name,d.name) when d.name in ('Linux','Windows') then d.name else 'Mac' end as name
		from orka.presence p join orka.devices d on d.id=p.device_id
		left join orka.resources r on r.project_id=p.project_id and r.id=p.resource_id
		where p.project_id=$1 and p.last_seen>now()-interval '3 minutes' and r.payload->>'deleted' is distinct from 'true'`, project, user) {
		if !flag(p["governed"]) && q.cliCaller(user) == nil || s.canRead(q, user, project, text(row["resource_id"])) {
			presence = append(presence, row)
		}
	}
	next := cursor
	if reset {
		next = maximum
	} else if len(scanned) > 0 {
		next = number(scanned[len(scanned)-1]["revision"])
	}
	requests := s.requestRows(q, user, project)
	result := Object{"events": events, "cursor": next, "hasMore": resetHasMore || (!reset && next < maximum), "presence": presence, "reset": reset, "governed": p["governed"], "policyRevision": p["policyRevision"], "requests": requests, "heldMemoryIds": s.heldMemoryIDs(q, user, project)}
	if resetHasMore {
		result["resetCursor"] = nextResetCursor
	}
	return result
}

// currentSessionEvent materializes a sync feed event without reviving old
// transcript files or resolved conflict candidates. The original event revision
// remains the pagination cursor, while each resource carries its current version.
func (s *Store) currentSessionEvent(q *Queries, project string, event Object) Object {
	out := clone(event)
	part := func(value Object) Object {
		resource := object(value["resource"])
		current := s.resource(q, project, text(resource["resourceId"]))
		if text(current["kind"]) != "session" || flag(current["deleted"]) {
			return value
		}
		return merge(value, Object{"resource": current, "conflicts": s.conflicts(q, project, text(current["resourceId"]))})
	}
	out = part(out)
	if related, exists := event["related"]; exists {
		items := []any{}
		for _, raw := range array(related) {
			items = append(items, part(object(raw)))
		}
		out["related"] = items
	}
	return out
}
