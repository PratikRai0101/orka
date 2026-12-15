package server

import "strings"

// knowledgeRoleSnapshot is the state a conversion replaces and classifies.
// Its hash detects a join or a permission change after the Owner's preview.
func (s *Store) knowledgeRoleSnapshot(q *Queries, project string) Object {
	return merge(s.legacySnapshot(q, project), Object{
		"rolePolicies":   q.One("select role_policies from orka.projects where id=$1", project)["role_policies"],
		"knowledgeRoles": values(q.Rows("select user_id,knowledge_role from orka.members where project_id=$1 and knowledge_role is not null order by user_id", project)),
	})
}

// retireCategoryRules removes active per-member category rules and moves
// pending change proposals to the next revision so they can still be approved.
// Retired rules stay with their stored data.
func retireCategoryRules(q *Queries, project string, revision int64) {
	q.Exec("delete from orka.member_policy where project_id=$1 and class <> 'env'", project)
	q.Exec("update orka.review_requests r set payload=jsonb_set(payload,'{policyRevision}',to_jsonb($2::bigint)) where project_id=$1 and payload->>'status'='pending' and payload->>'type'='change' and payload->>'decisionKind' is distinct from 'memory_conflict' and (payload->>'policyRevision')::bigint=$3 and "+liveReviewRequest, project, revision+1, revision)
}

// seatPreview classifies a seat by its current access to each category.
// Publishing or adding makes a contributor; a seat that can only suggest
// becomes a consumer. Rules on items replaced a seat's access before role
// policies; after the conversion they only cap it.
func (s *Store) seatPreview(q *Queries, project string, seat, p Object) Object {
	rolePolicies := p["rolePolicies"] != nil
	user := text(seat["user_id"])
	// A seat deletes the shared content it publishes, where role policies allow.
	// This can over-warn where an exact answer costs more queries than it's
	// worth: an item from a removed source folder can't change, and a seat that
	// publishes only sessions, can't add them and has none of its own has
	// nothing to delete.
	unconverted := Object{"rolePolicies": p["rolePolicies"], "role": seat["role"]}
	deletes := func(rules, a Object) bool { return text(a["mode"]) == "publish" && deleteAllowed(rules, a) }
	access, reasons := Object{}, Object{}
	classified, gains := "consumer", []string{}
	suggests, deletesToday := false, false
	for _, category := range policyClasses {
		kind, path := category, ""
		if category == "instructions" {
			kind, path = "memory", "instructions/AGENTS.md"
		}
		a := s.access(q, user, project, Object{"resourceId": project, "kind": kind, "source": "shared", "logicalPath": path})
		mode, create := text(a["mode"]), text(a["create"])
		access[category] = Object{"mode": mode, "create": create}
		// Adding sessions or plans publishes the seat's own.
		deletesToday = deletesToday || deletes(unconverted, a) ||
			(category == "session" || category == "plan") && deletes(unconverted, s.access(q, user, project, Object{"resourceId": project, "kind": kind, "owner": user}))
		reason := mode
		switch {
		case mode == "publish":
		case create == "publish":
			reason = "create"
		case mode == "suggest" || create == "suggest":
			reason, suggests = "suggest", true
		}
		reasons[category] = reason
		if reason == "publish" || reason == "create" {
			classified = "contributor"
		}
		if mode != "publish" {
			gains = append(gains, category)
		}
	}
	narrowed := []string{}
	if !rolePolicies {
		// Only a rule above read narrows, and only one that publishes can let the
		// seat delete. A derived item hides itself from every seat that can't
		// read its source, so leave those rules out and stop at the first item
		// the seat deletes.
		for _, rule := range q.Rows("select resource_id,rule->>'mode' as mode from orka.resource_access where project_id=$1 and user_id=$2 and rule->>'mode' in ('suggest','publish') and "+liveResourceRule+" order by resource_id", project, user) {
			id := text(rule["resource_id"])
			narrowed = append(narrowed, id)
			if deletesToday || rule["mode"] != "publish" {
				continue
			}
			// Only its creator changes a session's original.
			if item := s.resource(q, project, id); item != nil && !flag(item["deleted"]) && (item["kind"] != "session" || text(item["owner"]) == user) {
				deletesToday = deletes(unconverted, s.access(q, user, project, item))
			}
		}
	}
	proposed := text(seat["knowledge_role"])
	if proposed == "" {
		proposed = classified
	}
	// The rules of the converted project give the seat's access with the
	// proposed role. Either role reads every active category, and the role
	// policies the conversion keeps decide who deletes.
	converted := Object{"policy": p["policy"], "rolePolicies": choose(rolePolicies, p["rolePolicies"], defaultRolePolicies()), "role": seat["role"], "knowledgeRole": proposed}
	gainsRead, deletesAfter := []string{}, false
	for _, category := range policyClasses {
		before, after := object(access[category]), ruleAccess(q, user, project, accessInput{id: project, class: category}, nil, converted, nil)
		if accessRanks[text(before["mode"])] == 0 && accessRanks[text(after["mode"])] > 0 {
			gainsRead = append(gainsRead, category)
		}
		deletesAfter = deletesAfter || deletes(converted, after)
	}
	return Object{
		"userId": user, "role": seat["role"], "access": access, "reasons": reasons, "classified": classified, "proposed": proposed,
		"gainsPublishing": gains, "gainsRead": gainsRead, "losesSuggest": suggests,
		"deletesToday": deletesToday, "losesDelete": deletesToday && !deletesAfter, "narrowedItems": narrowed,
	}
}

func (s *Store) knowledgeRoleAction(q *Queries, user, project string, p Object, action string, input Object) any {
	switch action {
	case "knowledge-roles-preview":
		q.Parse(input, scopeShape(nil))
		if !q.Require(flag(p["owner"]), 403, "Only the Owner can review knowledge roles") ||
			!q.Require(!flag(p["knowledgeRoles"]), 409, "This project already uses knowledge roles") {
			return nil
		}
		previous := s.knowledgeRoleSnapshot(q, project)
		seats := []any{}
		for _, seat := range q.Rows("select user_id,role,knowledge_role from orka.members where project_id=$1 and role<>'owner' order by user_id", project) {
			seats = append(seats, s.seatPreview(q, project, seat, p))
		}
		requests := []any{}
		for _, row := range q.Rows("select payload from orka.review_requests r where project_id=$1 and payload->>'status'='pending' and payload->>'type'='access' and "+liveReviewRequest+" order by payload->>'createdAt',id", project) {
			requests = append(requests, row["payload"])
		}
		return Object{
			"seats":          seats,
			"pendingInvites": values(q.Rows(`select email,expires_at as "expiresAt",knowledge_role as "knowledgeRole" from orka.invites where project_id=$1 and expires_at>now() order by expires_at,email`, project)),
			"resourceRules":  values(q.Rows(`select user_id as "userId",resource_id as "resourceId",rule from orka.resource_access where project_id=$1 and `+liveResourceRule+` order by user_id,resource_id`, project)),
			"accessRequests": requests, "conversionHash": Hash(previous), "policyRevision": p["policyRevision"],
		}
	case "knowledge-roles-confirm":
		v := object(q.Contract("knowledgeRolesConfirmInput", input))
		if !q.Require(flag(p["owner"]), 403, "Only the Owner can convert to knowledge roles") {
			return nil
		}
		prior := q.One("select author,request_hash,result from orka.policy_operations where project_id=$1 and operation_id=$2", project, v["operationId"])
		if prior != nil {
			q.Require(text(prior["author"]) == user && text(prior["request_hash"]) == Hash(v), 409, "Operation ID reused with different choices")
			return prior["result"]
		}
		revision := number(p["policyRevision"])
		if !q.Require(!flag(p["knowledgeRoles"]), 409, "This project already uses knowledge roles") ||
			!q.Require(number(v["expectedPolicyRevision"]) == revision, 409, "Permissions changed; review the latest values") {
			return nil
		}
		previous := s.knowledgeRoleSnapshot(q, project)
		if !q.Require(text(v["conversionHash"]) == Hash(previous), 409, "Members or permissions changed; review the conversion again") {
			return nil
		}
		seats := map[string]bool{}
		for _, seat := range q.Rows("select user_id from orka.members where project_id=$1 and role<>'owner'", project) {
			seats[text(seat["user_id"])] = false
		}
		roles := array(v["roles"])
		for _, raw := range roles {
			id := strings.ToLower(text(field(raw, "userId")))
			chosen, member := seats[id]
			if !q.Require(member && !chosen, 400, "Choose a knowledge role for every current member") {
				return nil
			}
			seats[id] = true
		}
		if !q.Require(len(roles) == len(seats), 400, "Choose a knowledge role for every current member") {
			return nil
		}
		q.Exec("insert into orka.knowledge_role_conversions(project_id,author,previous,roles) values($1,$2,$3,$4)", project, user, previous, roles)
		for _, raw := range roles {
			q.Exec("update orka.members set knowledge_role=$3 where project_id=$1 and user_id=$2", project, field(raw, "userId"), field(raw, "knowledgeRole"))
		}
		q.Exec("update orka.members set knowledge_role='contributor' where project_id=$1 and role='owner'", project)
		retireCategoryRules(q, project, revision)
		// Role policies give a converted project its Admins and delete rule.
		q.Exec("update orka.projects set knowledge_roles=true,governed=true,role_policies=coalesce(role_policies,$2),policy_revision=policy_revision+1 where id=$1", project, defaultRolePolicies())
		result := Object{"operationId": v["operationId"], "knowledgeRoles": true, "roles": roles, "policyRevision": revision + 1}
		q.Exec("insert into orka.policy_operations values($1,$2,$3,$4,$5)", project, v["operationId"], user, Hash(v), result)
		s.appendLog(q, project, Object{"action": "permissions.knowledge_roles_converted", "actor": user}, true, nil)
		return result
	case "knowledge-role":
		v := object(q.Contract("knowledgeRoleChangeInput", input))
		if !q.Require(flag(p["knowledgeRoles"]), 409, "Convert this project to knowledge roles first") ||
			!q.Require(flag(p["owner"]) || text(p["role"]) == "admin", 403, "Only the Owner or an Admin can change knowledge roles") ||
			!q.Require(number(v["expectedPolicyRevision"]) == number(p["policyRevision"]), 409, "Membership changed; refresh and review again") {
			return nil
		}
		target := q.One("select role from orka.members where project_id=$1 and user_id=$2", project, v["userId"])
		if !q.Require(target != nil, 400, "Choose a current member") ||
			!q.Require(text(target["role"]) != "owner", 400, "The Owner is always a contributor") ||
			!q.Require(text(target["role"]) != "admin" || flag(p["owner"]), 403, "Only the Owner can change an Admin's knowledge role") {
			return nil
		}
		revision := number(p["policyRevision"])
		if q.One("update orka.members set knowledge_role=$3 where project_id=$1 and user_id=$2 and knowledge_role is distinct from $3 returning user_id", project, v["userId"], v["knowledgeRole"]) != nil {
			revision++
			q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
			s.appendLog(q, project, Object{"action": "permissions.knowledge_role_changed", "actor": user, "subject": v["userId"], "knowledgeRole": v["knowledgeRole"]}, false, nil)
		}
		return Object{"userId": v["userId"], "knowledgeRole": v["knowledgeRole"], "policyRevision": revision}
	}
	q.Check(bad("Unknown knowledge role action"))
	return nil
}
