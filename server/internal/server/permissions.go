package server

import (
	"slices"
	"strings"
)

var policyClasses = []string{"instructions", "memory", "skill", "plan", "session"}
var accessRanks = map[string]int{"hidden": 0, "read": 1, "suggest": 2, "publish": 3}

func policyClass(resource Object) string {
	if text(resource["kind"]) == "memory" && text(resource["source"]) == "shared" && strings.HasPrefix(text(resource["logicalPath"]), "instructions/") {
		return "instructions"
	}
	return text(resource["kind"])
}
func defaultProjectRules() Object {
	r := Object{}
	for _, kind := range policyClasses {
		r[kind] = Object{"mode": "publish", "create": "publish", "canShare": false}
	}
	return r
}
func defaultRolePolicies() Object {
	return Object{"admin": Object{"memory": "write", "session": "write", "plan": "write", "skill": "write"}, "member": Object{"memory": "read", "session": "read", "plan": "write", "skill": "write"}}
}

const projectAccessDenied = "Project access denied"

// knowledgeRoleConsumer marks a consumer's refused write. Sync and sharing keep
// their unchanged 403 message, which released desktops match; Hosted MCP and
// the connector say why, with writeRefusal's message.
const knowledgeRoleConsumer = "knowledge_role_consumer"

// knowledgeRoleConsumerWrite tells an assistant why a consumer's write was
// refused and whom to ask: only the Owner changes an Admin's knowledge role.
// Sync and sharing keep their older messages, which released desktops match.
const (
	knowledgeRoleConsumerWrite      = "You're a consumer in this project, so you can read its shared items but can't add or change them. Ask the project's Owner or an Admin to make you a contributor."
	knowledgeRoleAdminConsumerWrite = "You're a consumer in this project, so you can read its shared items but can't add or change them. Ask the project's Owner to make you a contributor."
)

// knowledgeRoleColumn is a seat's knowledge role in a query over projects p
// and members m. It is null until the project converts. The Owner always
// contributes, and a seat without a stored role only reads.
const knowledgeRoleColumn = `case when p.knowledge_roles then case when m.role='owner' or m.knowledge_role='contributor'
	then 'contributor' else 'consumer' end end`

// projectDenial is why a member may not use a project. It is reported as the
// unchanged 403 message plus a code, so an older client that matches the text
// keeps working while a newer one can classify the access refusal.
// The empty denial means the project is live.
type projectDenial string

const (
	deniedNotMember       projectDenial = "not_member"
	deniedProjectArchived projectDenial = "project_archived"
	deniedProjectDeleted  projectDenial = "project_deleted"
	// A thencee CLI credential's grant leaves the project out.
	deniedNotGranted projectDenial = "not_granted"
)

// refuse records the standard project 403 for this denial.
func (d projectDenial) refuse(q *Queries) {
	q.RequireCode(false, 403, string(d), projectAccessDenied)
}

// denialOf classifies a member's project row. A deleted project is also
// archived, so deletion is checked first to keep the reason precise.
func denialOf(row Object) projectDenial {
	switch {
	case row == nil:
		return deniedNotMember
	case row["deleted_at"] != nil:
		return deniedProjectDeleted
	case row["archived_at"] != nil:
		return deniedProjectArchived
	}
	return ""
}
func (s *Store) member(q *Queries, user, project string) {
	row := q.One("select p.archived_at,p.deleted_at from orka.members m join orka.projects p on p.id=m.project_id where m.project_id=$1 and m.user_id=$2", project, user)
	if d := q.grantDenial(user, project, denialOf(row)); d != "" {
		d.refuse(q)
	}
}

// grantDenial adds the CLI grant's project limit after the member's own
// refusal, so a CLI still learns that a project was archived or deleted.
func (q *Queries) grantDenial(user, project string, denial projectDenial) projectDenial {
	if cli := q.cliCaller(user); denial == "" && cli != nil && !cli.includesProject(project) {
		return deniedNotGranted
	}
	return denial
}
func (s *Store) checkDevice(q *Queries, user, id string) {
	q.Require(q.One("select 1 from orka.devices where id=$1 and owner=$2", id, user) != nil, 403, "Register this device first")
}

// A pull has one reader and holds the project row FOR SHARE. Its permission
// inputs remain stable until the pull transaction ends. Blob reads and source
// permission checks also install a cache for the length of one call and
// restore the previous one when they return. Only a pull sets shareProject.
type pullPermissions struct {
	user, project                         string
	policy                                Object
	shareProject                          bool
	revision                              int64
	resources, resourceRules, memberRules map[string]Object
	decisions                             map[accessInput]Object
}

// Historical events and proposed resources can have the same ID as a current
// resource. These are the caller-supplied fields used by the access rules;
// ownership and context sources from the current row are read separately.
type accessInput struct {
	id, class string
	owned     bool
}

// newPermissionCache caches a member's permission inputs for one call or one
// transaction that holds the project row.
func newPermissionCache(user, project string) *pullPermissions {
	return &pullPermissions{user: user, project: project, resources: map[string]Object{}, resourceRules: map[string]Object{},
		memberRules: map[string]Object{}, decisions: map[accessInput]Object{}}
}

func (q *Queries) permissionsFor(user, project string) *pullPermissions {
	if cache := q.pullPermissions; cache != nil && cache.user == user && cache.project == project {
		return cache
	}
	return nil
}

func (q *Queries) permissionRow(rows map[string]Object, key, sql string, args ...any) Object {
	if q.err != nil {
		return nil
	}
	if row, ok := rows[key]; ok {
		return row
	}
	row := q.One(sql, args...)
	if rows != nil && q.err == nil {
		rows[key] = row // A missing resource or rule is also stable for this pull.
	}
	return row
}

func (s *Store) projectAccess(q *Queries, project, user string) Object {
	cache := q.permissionsFor(user, project)
	if cache != nil && cache.policy != nil && q.err == nil {
		return cache.policy
	}
	lock := ""
	if cache != nil && cache.shareProject {
		lock = " for share of p"
	}
	row := q.One("select p.governed,p.policy,p.policy_revision,p.role_policies,p.knowledge_roles,"+knowledgeRoleColumn+" as knowledge_role,p.revision,m.role,p.archived_at,p.deleted_at from orka.projects p join orka.members m on m.project_id=p.id where p.id=$1 and m.user_id=$2"+lock, project, user)
	if d := q.grantDenial(user, project, denialOf(row)); d != "" {
		d.refuse(q)
		return Object{}
	}
	policy := row["policy"]
	if policy == nil {
		policy = defaultProjectRules()
	}
	access := Object{"governed": flag(row["governed"]), "policyRevision": number(row["policy_revision"]), "policy": policy, "owner": text(row["role"]) == "owner", "role": row["role"], "rolePolicies": row["role_policies"],
		"knowledgeRoles": flag(row["knowledge_roles"]), "knowledgeRole": row["knowledge_role"]}
	if cache != nil {
		cache.policy = access
		cache.revision = number(row["revision"])
	}
	return access
}
func (s *Store) resource(q *Queries, project, id string) Object {
	if !validUUID(id) {
		return nil
	}
	var rows map[string]Object
	if cache := q.pullPermissions; cache != nil && cache.project == project {
		rows = cache.resources
	}
	return object(q.permissionRow(rows, id, "select payload from orka.resources where project_id=$1 and id=$2", project, id)["payload"])
}
func resourceAccessInput(r Object, user string) accessInput {
	return accessInput{id: text(r["resourceId"]), class: policyClass(r), owned: text(r["owner"]) == user}
}

func (s *Store) access(q *Queries, user, project string, r Object) Object {
	access := s.memberAccess(q, user, project, r)
	if cli := q.cliCaller(user); cli != nil && q.err == nil {
		return cli.capAccess(r, access)
	}
	return access
}

// memberAccess is the account's own access. The pull cache holds these
// decisions, and a CLI grant narrows them as they are returned.
func (s *Store) memberAccess(q *Queries, user, project string, r Object) Object {
	p := s.projectAccess(q, project, user)
	if q.err != nil {
		return Object{}
	}
	if !flag(p["governed"]) || flag(p["owner"]) {
		return Object{"mode": "publish", "canShare": p["owner"], "create": "publish", "governed": p["governed"], "policyRevision": p["policyRevision"]}
	}
	cache := q.permissionsFor(user, project)
	input := resourceAccessInput(r, user)
	if cache != nil {
		if decision, ok := cache.decisions[input]; ok {
			return decision
		}
	}
	current := s.resource(q, project, input.id)
	access := ruleAccess(q, user, project, input, current, p, cache)
	if accessRanks[text(access["mode"])] > 0 &&
		!s.canReadContext(q, user, project, current, p, cache) {
		access["mode"] = "hidden"
	}
	if cache != nil && q.err == nil {
		cache.decisions[input] = access
	}
	return access
}

func ruleAccess(q *Queries, user, project string, input accessInput, current, p Object, cache *pullPermissions) Object {
	category, id := input.class, input.id
	var resourceRules, memberRules map[string]Object
	if cache != nil {
		resourceRules, memberRules = cache.resourceRules, cache.memberRules
	}
	mode, create := "hidden", "hidden"
	knowledgeRole := text(p["knowledgeRole"])
	if policies := object(p["rolePolicies"]); policies != nil || knowledgeRole != "" {
		switch knowledgeRole {
		case "contributor":
			mode, create = "publish", "publish"
		case "consumer":
			mode = "read"
		default:
			key := category
			if key == "instructions" {
				key = "memory"
			}
			role := "member"
			if text(p["role"]) == "admin" {
				role = "admin"
			}
			level := text(field(policies[role], key))
			switch level {
			case "write":
				mode = "publish"
			case "add":
				if text(current["owner"]) == user {
					mode = "read"
				}
			case "read":
				mode = "read"
			}
			if level == "write" || level == "add" {
				create = "publish"
			}
		}
		restriction := object(q.permissionRow(resourceRules, id, "select rule from orka.resource_access where project_id=$1 and resource_id=$2 and user_id=$3", project, id, user)["rule"])
		if restriction != nil && accessRanks[text(restriction["mode"])] < accessRanks[mode] {
			mode = text(restriction["mode"])
		}
	} else {
		rule := object(q.permissionRow(memberRules, category, "select rule from orka.member_policy where project_id=$1 and user_id=$2 and class=$3", project, user, category)["rule"])
		if rule == nil {
			rule = object(field(p["policy"], category))
		}
		specific := object(q.permissionRow(resourceRules, id, "select rule from orka.resource_access where project_id=$1 and resource_id=$2 and user_id=$3", project, id, user)["rule"])
		selected := rule
		if specific != nil {
			selected = specific
		}
		mode, create = text(selected["mode"]), text(rule["create"])
		if specific == nil && input.owned && includes([]string{"session", "plan"}, category) && create == "publish" {
			mode = "publish"
		}
	}
	if knowledgeRole == "consumer" {
		create = "hidden"
		if accessRanks[mode] > accessRanks["read"] {
			mode = "read"
		}
	}
	return Object{"mode": mode, "canShare": false, "create": create, "governed": true, "policyRevision": p["policyRevision"]}
}

func (s *Store) canReadContext(q *Queries, user, project string, current, policy Object, cache *pullPermissions) bool {
	pending := stringsOf(current["contextSources"])
	if len(pending) == 0 {
		return true
	}
	visiting := map[string]bool{}
	checked := map[accessInput]Object{}
	var check func(string) bool
	check = func(id string) bool {
		if visiting[id] {
			return false
		}
		source := s.resource(q, project, id)
		if source == nil {
			return false
		}
		input := resourceAccessInput(source, user)
		if checked[input] != nil {
			return true
		}
		if cache != nil && cache.decisions[input] != nil {
			return accessRanks[text(cache.decisions[input]["mode"])] > 0
		}
		access := ruleAccess(q, user, project, input, source, policy, cache)
		if accessRanks[text(access["mode"])] == 0 {
			return false
		}
		refs := stringsOf(source["contextSources"])
		if input.class == "skill" {
			// An exact skill update can reference sources that used its earlier
			// revision. Check those sources in a separate walk so that cycles
			// through a skill terminate while other cycles still fail closed.
			if slices.Contains(refs, id) {
				return false
			}
			pending = append(pending, refs...)
		} else {
			visiting[id] = true
			for _, ref := range refs {
				if !check(ref) {
					return false
				}
			}
			delete(visiting, id)
		}
		checked[input] = access
		return true
	}
	for i := 0; i < len(pending); i++ {
		if !check(pending[i]) {
			return false
		}
	}
	// Each checked resource may depend on a skill whose queued sources only
	// completed later. Wait for the whole walk before caching any grants.
	if cache != nil && q.err == nil {
		for input, access := range checked {
			cache.decisions[input] = access
		}
	}
	return q.err == nil
}
func (s *Store) requireAccess(q *Queries, user, project string, r Object, mode string, create bool) Object {
	a := s.access(q, user, project, r)
	// A thencee sign-in learns that its grant, not the member's rules, refused the kind.
	if cli := q.cliCaller(user); cli != nil && mode == "read" {
		q.RequireCode(cli.reads(policyClass(r)), 403, "not_granted", "This thencee sign-in can't read this kind of item.")
	} else if cli != nil {
		q.RequireCode(cli.writes(policyClass(r)), 403, "not_granted", "This thencee sign-in can't save this kind of item.")
	}
	fieldName := "mode"
	if create {
		fieldName = "create"
	}
	message := "Resource access denied"
	if mode == "publish" {
		message = "Publishing requires permission; save a draft or submit a suggestion"
	}
	allowed := accessRanks[text(a[fieldName])] >= accessRanks[mode]
	code := ""
	if !allowed && mode != "read" {
		code, _ = s.writeRefusal(q, user, project)
	}
	q.RequireCode(allowed, 403, code, message)
	return a
}

// deleteAllowed is the role policies' rule for deleting shared content: only
// the Owner and an Admin who publishes the item may. Without role policies,
// access alone decides.
func deleteAllowed(p, access Object) bool {
	return p["rolePolicies"] == nil || flag(p["owner"]) || text(p["role"]) == "admin" && text(access["mode"]) == "publish"
}

func teammateSession(resource Object, user string) bool {
	return resource["kind"] == "session" && resource["owner"] != user
}

func sessionDeleteAllowed(policy, resource Object, user string) bool {
	return !teammateSession(resource, user) || policy["rolePolicies"] != nil
}

// writeRefusal classifies a refused write: a consumer only reads. The message
// is for Hosted MCP and the connector and is empty for anyone else.
func (s *Store) writeRefusal(q *Queries, user, project string) (code, message string) {
	p := s.projectAccess(q, project, user)
	switch {
	case text(p["knowledgeRole"]) != "consumer":
		return "", ""
	case text(p["role"]) == "admin":
		return knowledgeRoleConsumer, knowledgeRoleAdminConsumerWrite
	}
	return knowledgeRoleConsumer, knowledgeRoleConsumerWrite
}
func (s *Store) canRead(q *Queries, user, project, id string) bool {
	r := s.resource(q, project, id)
	return r != nil && !flag(r["deleted"]) && accessRanks[text(s.access(q, user, project, r)["mode"])] >= 1
}

// Tombstones are a sync instruction for clients with access. Historical live
// revisions of a deleted item are never part of the visible feed or receipts.
func (s *Store) visibleEventResource(q *Queries, user, project string, r Object) bool {
	current := s.resource(q, project, text(r["resourceId"]))
	if current == nil || accessRanks[text(s.access(q, user, project, current)["mode"])] < 1 {
		return false
	}
	return !flag(current["deleted"]) || flag(r["deleted"])
}
func (s *Store) visibleEvent(q *Queries, user, project string, event Object) Object {
	r := object(event["resource"])
	if r == nil || !s.visibleEventResource(q, user, project, r) {
		return nil
	}
	out := clone(event)
	if related, exists := event["related"]; exists {
		items := []any{}
		for _, raw := range array(related) {
			if s.visibleEventResource(q, user, project, object(field(raw, "resource"))) {
				items = append(items, raw)
			}
		}
		out["related"] = items
	}
	a := object(event["activity"])
	if a == nil || !s.canRead(q, user, project, text(a["resourceId"])) || !s.canRead(q, user, project, text(a["copyId"])) {
		out["activity"] = nil
	}
	return out
}
func (s *Store) canReview(q *Queries, user, project string, r Object) bool {
	current := s.resource(q, project, text(r["resourceId"]))
	if flag(current["deleted"]) {
		return false
	}
	target := current
	if target == nil {
		target = r
	}
	a := s.access(q, user, project, target)
	for _, id := range stringsOf(r["contextSources"]) {
		if !s.canRead(q, user, project, id) {
			return false
		}
	}
	return text(a["mode"]) == "publish" && (current != nil || text(a["create"]) == "publish") && (text(r["kind"]) != "session" || current == nil || text(current["owner"]) == user)
}
func (s *Store) requestReadable(q *Queries, user, project string, request, content Object) bool {
	if retiredRequest(q, project, request, content) {
		return false
	}
	if cli := q.cliCaller(user); cli != nil && !cli.reads(s.requestClass(q, project, request, content)) {
		return false
	}
	resource := object(content["resource"])
	if request["decisionKind"] == memoryConflict && user != text(request["author"]) && !flag(s.projectAccess(q, project, user)["owner"]) {
		return false
	}
	if user != text(request["author"]) && !s.canReview(q, user, project, resource) {
		return false
	}
	current := s.resource(q, project, text(request["resourceId"]))
	if current != nil && !s.canRead(q, user, project, text(current["resourceId"])) {
		return false
	}
	links := stringsOf(resource["contextSources"])
	if request["decisionKind"] == memoryConflict {
		// Detail and retained blob access include the frozen alternatives and
		// original upload. Check their sources even if the live target moved.
		links = unique(append(links, stringsOf(field(content["keepResource"], "contextSources"))...))
		links = unique(append(links, stringsOf(field(field(content["change"], "resource"), "contextSources"))...))
	}
	for _, id := range links {
		if !s.canRead(q, user, project, id) {
			return false
		}
	}
	return true
}
func (s *Store) blobReadable(q *Queries, user, project, hash string) bool {
	if q.permissionsFor(user, project) == nil {
		saved := q.pullPermissions
		defer func() { q.pullPermissions = saved }()
		q.pullPermissions = newPermissionCache(user, project)
	}
	governed := flag(s.projectAccess(q, project, user)["governed"])
	pattern := string(jsonBytes([]any{Object{"hash": hash}}))
	// Ungoverned projects share their accepted blobs. A retained upload and its
	// private variants still belong to the uploader and the authorized owner.
	// A CLI reads only the kinds its grant allows, so it checks each resource.
	heldFiles := "(content->'resource'->'files' @> $2::jsonb or content->'keepResource'->'files' @> $2::jsonb or content->'change'->'resource'->'files' @> $2::jsonb)"
	retained := q.One("select 1 from orka.deleted_resources where project_id=$1 and hashes @> array[$2::text] limit 1", project, hash) != nil
	if !retained && !governed && q.cliCaller(user) == nil && q.One("select 1 from orka.review_requests where project_id=$1 and payload->>'decisionKind'='memory_conflict' and "+heldFiles+" limit 1", project, pattern) == nil {
		return q.err == nil
	}

	resources := q.Rows("select id as resource_id from orka.resources where project_id=$1 and payload->'files' @> $2::jsonb union select resource_id from orka.snapshots where project_id=$1 and payload->>'kind'<>'session' and payload->'files' @> $2::jsonb union select resource_id from orka.conflicts where project_id=$1 and not resolved and payload->'candidate'->'files' @> $2::jsonb", project, pattern)
	for _, r := range resources {
		if s.canRead(q, user, project, text(r["resource_id"])) {
			return true
		}
	}
	proposals := q.Rows("select payload,content from orka.review_requests where project_id=$1 and (content->'resource'->>'kind'<>'session' or payload->>'status'='pending') and "+heldFiles, project, pattern)
	for _, row := range proposals {
		if s.requestReadable(q, user, project, object(row["payload"]), object(row["content"])) {
			return true
		}
	}
	return !retained && len(resources) == 0 && len(proposals) == 0 && q.One("select 1 from orka.blob_uploads where project_id=$1 and hash=$2 and author=$3", project, hash, user) != nil
}
func (s *Store) setRule(q *Queries, project, id, user string, rule Object) {
	q.Exec("insert into orka.resource_access values($1,$2,$3,$4) on conflict(project_id,resource_id,user_id) do update set rule=excluded.rule", project, id, user, rule)
}
func (s *Store) sourcePermissions(q *Queries, user, project string, r, current Object, preview bool) {
	// Context sources follow what each member can read, like canReadContext.
	defer q.asAccount()()
	s.prepareMemoryMirror(q, user, project, current, r)
	if q.err != nil {
		return
	}
	supersedes := stringsOf(field(r["memory"], "supersedes"))
	currentRefs := stringsOf(current["contextSources"])
	incomingRefs := stringsOf(r["contextSources"])
	resourceID := text(r["resourceId"])
	skillUpdate := current["resourceId"] == resourceID && current["kind"] == "skill" && r["kind"] == "skill" &&
		!flag(current["deleted"]) && !flag(r["deleted"])
	if skillUpdate {
		// Reading the accepted revision while editing a skill adds no external
		// dependency. Older clients can include it among the exposed sources.
		incomingRefs = slices.DeleteFunc(incomingRefs, func(ref string) bool { return ref == resourceID })
	}
	refs := append(slices.Clone(currentRefs), incomingRefs...)
	refs = unique(append(refs, supersedes...))
	for _, id := range supersedes {
		previous := s.resource(q, project, id)
		if !q.Require(previous != nil && text(previous["kind"]) == "memory" && !strings.HasPrefix(text(previous["logicalPath"]), "instructions/") && text(field(previous["memory"], "scope")) == text(field(r["memory"], "scope")) && previous["sourceId"] == r["sourceId"], 400, "Superseded knowledge must belong to the same repository and scope") {
			return
		}
	}
	if len(refs) == 0 {
		if skillUpdate {
			delete(r, "contextSources")
		}
		return
	}
	if !q.Require(len(refs) <= 100, 400, "Too many context references") || !q.Require(!slices.Contains(refs, resourceID), 400, "A resource cannot derive from itself") {
		return
	}
	saved := q.pullPermissions
	defer func() { q.pullPermissions = saved }()
	sharedResources := map[string]Object{}
	userCaches := map[string]*pullPermissions{}
	withUserCache := func(u string) {
		cache := userCaches[u]
		if cache == nil {
			cache = &pullPermissions{
				user:          u,
				project:       project,
				resources:     sharedResources,
				resourceRules: map[string]Object{},
				memberRules:   map[string]Object{},
				decisions:     map[accessInput]Object{},
			}
			userCaches[u] = cache
		}
		q.pullPermissions = cache
	}
	withUserCache(user)

	var reaches func(string, map[string]bool) bool
	reaches = func(id string, seen map[string]bool) bool {
		if id == resourceID {
			return true
		}
		if seen[id] {
			return false
		}
		seen[id] = true
		for _, next := range stringsOf(s.resource(q, project, id)["contextSources"]) {
			if reaches(next, seen) {
				return true
			}
		}
		return false
	}
	for _, id := range refs {
		if skillUpdate || slices.Contains(currentRefs, id) {
			continue
		}
		if !q.Require(!reaches(id, map[string]bool{}), 400, "Context references cannot form a cycle") {
			return
		}
	}
	r["contextSources"] = refs
	for _, id := range refs {
		if !q.Require(s.canRead(q, user, project, id), 403, "Source context is unavailable") {
			return
		}
	}
	for _, member := range q.Rows("select user_id from orka.members where project_id=$1", project) {
		reader := text(member["user_id"])
		withUserCache(reader)
		allowed := true
		for _, id := range refs {
			if !s.canRead(q, reader, project, id) {
				allowed = false
				break
			}
		}
		if allowed {
			continue
		}
		if current == nil && !preview {
			s.setRule(q, project, text(r["resourceId"]), reader, Object{"mode": "hidden", "canShare": false})
		} else if current != nil && !q.Require(!s.canRead(q, reader, project, text(current["resourceId"])), 403, "Restricted source context requires sharing review before widening its audience") {
			return
		}
	}
}
