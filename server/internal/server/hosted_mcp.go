package server

import (
	"context"
	"encoding/base64"
	"errors"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

var hostedMCPVersions = []string{"2025-11-25", "2025-06-18", "2025-03-26"}
var hostedMCPUnsigned = regexp.MustCompile(`^(0|[1-9][0-9]{0,15})$`)
var hostedMCPIntegerID = regexp.MustCompile(`^-?(0|[1-9][0-9]*)$`)

const hostedMCPPage = 16_000
const hostedMCPReadProjectResource = "read_project_resource"
const hostedMCPUpdateMemoryTool = "update_memory"
const hostedMCPUpdateMemoryContract = "hostedMCPUpdateMemoryArguments"

// Legacy project-feedback grants never authorize product feedback.
const hostedMCPFeedbackType = "submit_orka_feedback"

func hostedMCPStringSchema() Object { return Object{"type": "string"} }

func hostedMCPStringEnum(values ...string) Object {
	return Object{"type": "string", "enum": values}
}

func hostedMCPTool(name, description string, props Object, required ...string) Object {
	inputSchema := Object{"type": "object", "properties": props, "additionalProperties": false}
	if len(required) > 0 {
		inputSchema["required"] = required
	}
	return Object{
		"name": name, "description": description,
		"inputSchema": inputSchema,
		"annotations": Object{"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
	}
}

var hostedMCPPrivateKinds = []string{"memory", "instructions", "plan", "session", "skill"}
var hostedMCPInteger = Object{"type": "integer", "minimum": 0}

var hostedMCPTextWriteContracts = map[string]string{
	"create_memory":           "hostedMCPCreateMemoryArguments",
	"update_plan":             "hostedMCPUpdatePlanArguments",
	hostedMCPUpdateMemoryTool: hostedMCPUpdateMemoryContract,
}

// The Only me tools are aliases kept for older clients. Each runs its
// canonical tool with audience personal.
var hostedMCPPrivateTools = []Object{
	hostedMCPTool("list_private_items", "Compatibility name for search_resources with audience personal. List this account's Only me items, also called personal cloud items. Each item names its project when it has one. Omit kind to list all granted types. Set projectId to a project ID for one project, or to none for items in no project.", Object{
		"kind": hostedMCPStringEnum(hostedMCPPrivateKinds...), "limit": hostedMCPInteger, "cursor": hostedMCPStringSchema(),
		"projectId": hostedMCPStringSchema(),
	}),
	hostedMCPTool("fetch_private_item", "Compatibility name for read_project_resource with audience personal. Read a paginated Only me item, also called a personal cloud item. Skill results include the manifest, with individual files read by get_skill_file.", Object{
		"id": hostedMCPStringSchema(), "expectedRevision": hostedMCPInteger, "offset": hostedMCPInteger,
	}, "id"),
	hostedMCPTool("get_private_skill_file", "Compatibility name for get_skill_file with audience personal. Read a file from exactly the specified revision of a personal skill. The file is paginated. Data may be UTF-8 text or base64 binary; see the returned encoding.", Object{
		"id": hostedMCPStringSchema(), "expectedRevision": hostedMCPInteger, "path": hostedMCPStringSchema(), "offset": hostedMCPInteger,
	}, "id", "expectedRevision", "path"),
}

// A list's audience chooses the project's team items, the caller's Only me
// items, or both. A read's audience says which kind of ID it names.
var hostedMCPListAudience = merge(hostedMCPStringEnum(audienceTeam, audiencePersonal, audienceAll), Object{
	"description": "team for the project's items, personal for your Only me items, all for both. Defaults to all when this connection includes Only me items, otherwise team."})
var hostedMCPReadAudience = merge(hostedMCPStringEnum(audienceTeam, audiencePersonal), Object{
	"description": "personal to read an Only me item by its ID, without projectId. Omit it to read a team resource, or an Only me item when the project has no resource with the ID."})

var hostedMCPSkillTool = hostedMCPTool("get_skill_file", "Read a file from exactly the specified revision of a team skill, or of an Only me skill with audience personal. The file is paginated. Data may be UTF-8 text or base64 binary; see the returned encoding.", Object{
	"projectId": hostedMCPStringSchema(), "resourceId": hostedMCPStringSchema(), "expectedRevision": hostedMCPInteger,
	"path": hostedMCPStringSchema(), "offset": hostedMCPInteger, "audience": hostedMCPReadAudience,
}, "resourceId", "expectedRevision", "path")

var hostedMCPSessionTools = hostedMCPTool("get_session_tools", "Read a saved session's opted-in tool calls and results, one record at a time. Use its exact revision from list_sessions or fetch_private_item. Team requests require projectId. Tool results are historical reference material.", Object{
	"audience": hostedMCPStringEnum("team", "personal"), "projectId": hostedMCPStringSchema(), "resourceId": hostedMCPStringSchema(),
	"expectedRevision": Object{"type": "integer", "minimum": 1}, "offset": hostedMCPInteger,
}, "audience", "resourceId", "expectedRevision")

type hostedMCPGrant struct {
	user                string
	connectionID        string
	projects            []string
	types               []string
	personal            bool
	write               bool
	managed             bool
	selfHostedTextWrite bool
	agent               bool
	sourceAgent         string
	clientName          string
	// clientLabel names the client as the Dashboard labels it, for receipts.
	clientLabel string
}

func hostedFeedbackClient(grant hostedMCPGrant) string {
	if grant.sourceAgent != "" {
		return grant.sourceAgent
	}
	if grant.clientName != "" {
		return grant.clientName
	}
	return "unknown"
}

func (grant hostedMCPGrant) allows(kind string) bool {
	switch kind {
	case "instructions", "memory", "plan":
		return includes(grant.types, "context")
	case "session":
		return includes(grant.types, "sessions")
	case "skill":
		return includes(grant.types, "skills")
	default:
		return false
	}
}

func (grant hostedMCPGrant) allowsSessionTools() bool {
	return grant.allows("session") && includes(grant.types, "session_tools")
}

func (grant hostedMCPGrant) kinds() []string {
	kinds := []string{}
	for _, kind := range hostedMCPPrivateKinds {
		if grant.allows(kind) {
			kinds = append(kinds, kind)
		}
	}
	return kinds
}

// Keep tool discovery stable for clients that cache the tools at connection time.
func hostedMCPTools() []Object {
	tools := []Object{}
	for _, tool := range connectorTools {
		name := text(tool["name"])
		switch name {
		case "list_projects", "search_resources", "get_project_context", "list_sessions", "list_skills", "fetch_resource",
			"get_profile", "list_team_members", "list_requests", "prepare_claude_handoff", "get_resource_history", "compare_revisions":
		default:
			continue
		}
		shared := merge(tool, Object{"annotations": Object{"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}})
		delete(shared, "scope")
		switch name {
		case "list_projects":
			shared["description"] = "List the team projects this connection can read, with the user's knowledge role in each: a contributor publishes to the team, a consumer only reads, and null means the project has not converted to knowledge roles. Choose the correct project before reading context or teammate sessions."
		case "get_profile":
			shared["description"] = "Identify the Orka account authorized for this cloud connection and its default Inbox sender identity, when available."
		case "list_requests":
			shared["description"] = "List pending or resolved review requests in a selected team project, limited to the granted data types."
		case "search_resources":
			shared["description"] = "Search published context in a selected team project and your Only me items, up to 50 results per page. Each result carries its audience: team, or personal for an Only me item only you can see. Without projectId, search your Only me items across your account. Results are limited to the granted data types and current project access. Follow nextCursor even when a page has no matches. Use read_project_resource to read a result."
		case "get_project_context":
			shared["description"] = text(shared["description"]) + " Includes your Only me memories and instructions filed under the project, with audience personal and a label: they are visible only to you, so never copy them into Team items."
		case "list_sessions":
			shared["description"] = text(shared["description"]) + " Includes your Only me sessions, with audience personal. Without projectId, list your Only me sessions across your account. Request at most 50 results per page. Use read_project_resource to read the conversation."
		case "list_skills":
			shared["description"] = "Discover published skill packages in a selected team project and your Only me skills. Returns complete manifests, with each file's sha256 digest and whether it is a script, source revisions and audience, the SKILL.md frontmatter, and a skill:// URI when the skill's name and description follow the Agent Skills rules. Use get_skill_file to read each file."
		case "fetch_resource":
			shared["description"] = text(shared["description"]) + " Set audience to personal to read an Only me item by its ID."
			// ChatGPT expects a URI for fetch_resource. Keep that name for existing
			// clients and advertise a distinct name for Orka's ID-based reader.
			tools = append(tools, merge(shared, Object{"name": hostedMCPReadProjectResource, "title": "Read project resource",
				"inputSchema": hostedMCPAudienceSchema(name, object(shared["inputSchema"]))}))
			shared["description"] = "Compatibility name for the Orka team reader. Use read_project_resource for new calls."
		}
		shared["inputSchema"] = hostedMCPAudienceSchema(name, object(shared["inputSchema"]))
		tools = append(tools, shared)
	}
	tools = append(tools, hostedMCPSkillTool)
	tools = append(tools, hostedMCPPrivateTools...)
	tools = append(tools, hostedMCPSessionTools)
	return append(tools, hostedMCPSyncStatusToolDefinition)
}

// hostedMCPAudienceSchema adds audience to a read tool's shared schema, which
// the desktop connector also uses, so it copies what it changes. A list of
// Only me items needs no project, and a list in revision order may return a
// string cursor.
func hostedMCPAudienceSchema(name string, schema Object) Object {
	properties := clone(object(schema["properties"]))
	schema = merge(schema, Object{"properties": properties})
	switch name {
	case "search_resources", "list_skills", "list_sessions", "get_project_context":
		properties["audience"] = hostedMCPListAudience
		if name != "get_project_context" {
			properties["projectId"] = merge(object(properties["projectId"]), Object{
				"description": "Exact project ID returned by list_projects. For Only me items, none lists the items in no project, and leaving it out lists them across your account."})
			delete(schema, "required")
		}
		if name == "list_sessions" || name == "get_project_context" {
			cursor := object(properties["cursor"])
			properties["cursor"] = merge(cursor, Object{"anyOf": append(append([]any{}, array(cursor["anyOf"])...),
				Object{"type": "string", "description": "nextCursor from a list that includes Only me items."})})
		}
	case "fetch_resource":
		properties["audience"] = hostedMCPReadAudience
		schema["required"] = []string{"resourceId"}
	}
	return schema
}

func (grant hostedMCPGrant) allowsWrite() bool {
	return (grant.managed || grant.selfHostedTextWrite) && grant.write && hostedMCPWriteEligible(grant.types, grant.projects)
}

func hostedMCPConditionalTools(grant hostedMCPGrant) []Object {
	tools := []Object{}
	for _, tool := range connectorTools {
		name := text(tool["name"])
		if name != feedbackTool && name != "create_memory" && name != "update_plan" && !isHandoffMCPTool(name) {
			continue
		}
		if _, allowed := grant.toolAccess(name); !allowed {
			continue
		}
		shared := merge(tool, nil)
		delete(shared, "scope")
		if name == "create_memory" || name == "update_plan" {
			shared["description"] = text(shared["description"]) + " Project permissions determine whether the change is published directly or submitted for review."
			if grant.allowsPersonalTextWrite(name) {
				shared["inputSchema"] = contractDocs[hostedMCPTextWriteContracts[name]]
				shared["description"] = text(shared["description"]) + " Set audience to personal to save as Only me."
			}
		}
		tools = append(tools, shared)
	}
	if _, allowed := grant.toolAccess(hostedMCPUpdateMemoryTool); allowed {
		tool := hostedMCPTool(hostedMCPUpdateMemoryTool,
			"Update a Team memory at its expectedRevision. Preserve its identity and access rules. Project permissions determine whether the change publishes directly or goes to review. Reuse requestId only when retrying the same update.", nil)
		tool["title"] = "Update memory"
		tool["inputSchema"] = contractDocs[hostedMCPUpdateMemoryContract]
		if grant.allowsPersonalTextWrite(hostedMCPUpdateMemoryTool) {
			tool["description"] = text(tool["description"]) + " Set audience to personal to update your Only me memory."
		} else {
			schema := merge(object(tool["inputSchema"]), nil)
			properties := merge(object(schema["properties"]), nil)
			delete(properties, "audience")
			schema["properties"] = properties
			tool["inputSchema"] = schema
		}
		annotations := object(tool["annotations"])
		annotations["readOnlyHint"], annotations["destructiveHint"] = false, true
		tools = append(tools, tool)
	}
	return tools
}

func (grant hostedMCPGrant) toolAccess(name string) (known, allowed bool) {
	if grant.agent {
		switch name {
		case "create_memory", "update_plan":
			return true, grant.allowsWrite()
		case "get_profile", "list_projects", "list_team_members", "list_requests", "search_resources",
			"get_project_context", "list_sessions", "list_skills", "get_skill_file", "fetch_resource",
			"get_resource_history", "compare_revisions":
			return true, true
		default:
			return false, false
		}
	}
	hasProject := len(grant.projects) > 0
	switch name {
	case handoffMCPList:
		return true, grant.managed && (grant.personal || hasProject) && includes(grant.types, handoffMCPRead)
	case handoffMCPCreate:
		return true, grant.managed && grant.write && hostedMCPHandoffWriteEligible(grant.types, grant.projects, grant.personal)
	case feedbackTool:
		return true, grant.managed && grant.write && includes(grant.types, hostedMCPFeedbackType)
	case "create_memory", "update_plan":
		return true, grant.allowsWrite()
	case hostedMCPUpdateMemoryTool:
		return true, grant.allowsWrite() && includes(grant.types, hostedMCPMemoryUpdatesType)
	case hostedMCPInboxList, hostedMCPInboxRead, hostedMCPInboxListReplies:
		return true, grant.allowsInbox()
	case hostedMCPInboxSend, hostedMCPInboxUpdate, hostedMCPInboxReply:
		return true, grant.managesInbox()
	case "get_profile":
		return true, hasProject || grant.personal
	case "list_projects", "list_team_members", "list_requests":
		return true, hasProject
	case "search_resources":
		return true, hasProject || grant.personal
	case "prepare_claude_handoff":
		return true, hasProject && (includes(grant.types, "context") || grant.allows("session"))
	case "get_resource_history", "compare_revisions":
		return true, hasProject && (includes(grant.types, "context") || grant.allows("skill"))
	case "get_project_context":
		return true, hasProject && includes(grant.types, "context")
	case "list_sessions":
		return true, (hasProject || grant.personal) && grant.allows("session")
	case "list_skills", "get_skill_file":
		return true, (hasProject || grant.personal) && grant.allows("skill")
	case "fetch_resource":
		// An Only me item of any granted type, or a team memory, plan or session.
		return true, hasProject && (includes(grant.types, "context") || grant.allows("session")) || grant.personal && len(grant.kinds()) > 0
	case "list_private_items", "fetch_private_item":
		return true, grant.personal
	case "get_private_skill_file":
		return true, grant.personal && grant.allows("skill")
	case "get_session_tools":
		return true, (hasProject || grant.personal) && grant.allowsSessionTools()
	case hostedMCPCLILoginTool:
		return true, includes(grant.types, hostedMCPCLILogin)
	case hostedMCPSyncTool:
		return true, hasProject && grant.write
	case hostedMCPSyncStatusTool:
		return true, hasProject
	default:
		return false, false
	}
}

// Both the authorization check and the Dashboard report the current grant.
const hostedMCPActiveProjectIDs = `array(select p.id::text from orka.projects p
	join orka.members m on m.project_id=p.id and m.user_id=c.user_id
	left join orka.hosted_mcp_project_access h on h.project_id=p.id
	where p.id=any(c.project_ids) and p.archived_at is null and p.deleted_at is null
	and case when h.project_id is null then p.id=any($2::text[]::uuid[])
		else h.enabled and c.consented_at>=h.changed_at end
	order by p.id)`

func (a *API) hostedMCPGrant(w http.ResponseWriter, r *http.Request, legacy, resourceOrigin, resourcePath string) (hostedMCPGrant, error) {
	grant := hostedMCPGrant{}
	resource := resourceOrigin + resourcePath
	raw, bearer := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	if bearer && agentSeatKeyPattern.MatchString(raw) {
		row, err := a.Store.read(r.Context(), func(q *Queries) any {
			return q.One(activeAgentSeatKey+" and k.key_hash=$1 and k.resource_uri=$2", agentSeatKeyHash(raw), resource)
		})
		if err != nil {
			return grant, err
		}
		if key := object(row); key != nil {
			return hostedMCPGrant{
				user: text(key["id"]), connectionID: text(key["key_id"]), projects: []string{text(key["project_id"])},
				types: []string{"context", "sessions", "skills", hostedMCPWriteType},
				agent: true, managed: true, write: flag(key["can_write"]),
				clientName: text(key["name"]), clientLabel: text(key["name"]),
			}, nil
		}
	} else if bearer && hostedMCPChallenge.MatchString(raw) {
		result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
			hash := hostedMCPCredentialHash(raw, resource != legacy)
			rows := q.One(`select c.id,c.user_id,c.data_types,c.personal_cloud,c.redirect_uri,d.registration_hash,d.name as client_name,
				c.write_access_hash=c.access_hash as access_write,
				`+hostedMCPActiveProjectIDs+` as project_ids
				from orka.hosted_mcp_connections c join orka.hosted_mcp_clients d on d.id=c.client_id
				where c.access_hash=$1 and c.revoked_at is null and c.access_expires_at>now() and c.expires_at>now()
				and coalesce(c.resource_uri,$3)=$4`,
				hash, a.Settings.hostedMCP.projectIDs, legacy, resource)
			if rows == nil || !a.Settings.hostedMCP.allowsClientRedirect(text(rows["redirect_uri"]), text(rows["registration_hash"])) {
				return nil
			}
			q.Exec(`update orka.hosted_mcp_connections set last_used_at=now() where id=$1 and
				(last_used_at is null or last_used_at<now()-interval '1 minute')`, rows["id"])
			if flag(rows["personal_cloud"]) && !privateCloudMCPRead(q, text(rows["user_id"])) {
				rows["personal_cloud"] = false
			}
			return rows
		})
		if err != nil {
			return grant, err
		}
		if result != nil {
			row := object(result)
			grant.user = text(row["user_id"])
			grant.connectionID = text(row["id"])
			grant.types = a.offeredTypes(stringsOf(row["data_types"]))
			grant.personal = flag(row["personal_cloud"])
			grant.projects = stringsOf(row["project_ids"])
			grant.write = flag(row["access_write"])
			grant.managed = a.hostedMCPManagedWrites()
			grant.selfHostedTextWrite = a.hostedMCPSelfHostedTextWrites() && includes(grant.types, hostedMCPSelfHostedTextConsent)
			grant.sourceAgent = a.Settings.hostedMCP.inboxSourceAgent(text(row["redirect_uri"]))
			grant.clientName = text(row["client_name"])
			grant.clientLabel = a.Settings.hostedMCP.clientLabel(grant.clientName, text(row["redirect_uri"]))
			return grant, nil
		}
	}
	challenge := `Bearer resource_metadata="` + resourceOrigin + "/.well-known/oauth-protected-resource" + resourcePath + `"`
	if bearer {
		challenge += `, error="invalid_token"`
	}
	w.Header().Set("WWW-Authenticate", challenge)
	return grant, &HTTPError{Status: 401, Message: "Connect to Orka to access cloud data"}
}

func hostedMCPRPCError(w http.ResponseWriter, status int, id any, code int, message string) (any, bool, error) {
	w.WriteHeader(status)
	return Object{"jsonrpc": "2.0", "id": id, "error": Object{"code": code, "message": message}}, false, nil
}

func (a *API) serveHostedMCP(w http.ResponseWriter, r *http.Request, origin string) (any, bool, error) {
	return a.serveHostedMCPResource(w, r, origin, origin, hostedMCPPath)
}

func (a *API) serveHostedMCPResource(w http.ResponseWriter, r *http.Request, apiOrigin, resourceOrigin, resourcePath string) (any, bool, error) {
	if configured, err := url.Parse(resourceOrigin); err != nil || !strings.EqualFold(configured.Host, r.Host) {
		return nil, false, &HTTPError{Status: 403, Message: "Invalid hosted MCP host"}
	}
	if origin := r.Header.Get("Origin"); origin != "" && origin != resourceOrigin {
		return nil, false, &HTTPError{Status: 403, Message: "Invalid hosted MCP origin"}
	}
	grant, err := a.hostedMCPGrant(w, r, apiOrigin+hostedMCPPath, resourceOrigin, resourcePath)
	if err != nil {
		return nil, false, err
	}
	if r.Method != http.MethodPost {
		w.Header().Set("Allow", "POST")
		return nil, false, &HTTPError{Status: 405, Message: "Hosted MCP accepts JSON-RPC POST requests"}
	}
	if !strings.HasPrefix(r.Header.Get("Content-Type"), "application/json") {
		return nil, false, &HTTPError{Status: 415, Message: "Send hosted MCP requests as application/json"}
	}
	raw, err := readBytes(w, r, hostedMCPMaxRequestBytes)
	if err != nil {
		return nil, false, inboxImageRequestError(err)
	}
	decoded, err := decode(raw)
	if err != nil {
		return hostedMCPRPCError(w, 400, nil, -32700, "Invalid JSON")
	}
	request := object(decoded)
	method := text(request["method"])
	id, hasID := request["id"]
	params := object(request["params"])
	if len(raw) > 65_536 {
		name := text(params["name"])
		args := object(params["arguments"])
		_, allowTool := grant.toolAccess(name)
		handoff := name == handoffMCPCreate && allowTool
		inboxImage := (name == hostedMCPInboxSend || name == hostedMCPInboxReply) && args["images"] != nil && len(raw) <= inboxWriteRequestBytes
		if method != "tools/call" || !(handoff || inboxImage) {
			return nil, false, &HTTPError{Status: http.StatusRequestEntityTooLarge, Message: "Request exceeds size limit"}
		}
	}
	if request["jsonrpc"] != "2.0" || method == "" || hasID && !hostedMCPValidRequestID(id) {
		return hostedMCPRPCError(w, 400, nil, -32600, "Invalid JSON-RPC request")
	}
	if a.Settings.hostedMCP.skillsExtension && hostedMCPModernRequest(r.Header, method, params) {
		return a.serveHostedMCPModern(w, r, apiOrigin, grant, id, hasID, method, params)
	}
	version := r.Header.Get("MCP-Protocol-Version")
	if version != "" && !includes(hostedMCPVersions, version) {
		return hostedMCPRPCError(w, 400, id, -32600, "Unsupported MCP protocol version")
	}
	if !hasID {
		w.WriteHeader(http.StatusAccepted)
		return nil, true, nil
	}
	var result any
	switch method {
	case "initialize":
		requested := text(params["protocolVersion"])
		if !includes(hostedMCPVersions, requested) {
			requested = hostedMCPVersions[0]
		}
		result = Object{"protocolVersion": requested, "capabilities": Object{"tools": Object{}},
			"serverInfo":   hostedMCPServerInfo(),
			"instructions": a.hostedMCPInstructions(r.Context(), grant)}
	case "ping":
		result = Object{}
	case "tools/list":
		result = Object{"tools": hostedMCPToolList(grant)}
	case "tools/call":
		called, refusal := a.hostedMCPToolCall(r, apiOrigin, grant, params)
		if refusal != "" {
			return hostedMCPRPCError(w, 200, id, -32602, refusal)
		}
		result = called
	default:
		return hostedMCPRPCError(w, 200, id, -32601, "Method not found")
	}
	return Object{"jsonrpc": "2.0", "id": id, "result": result}, false, nil
}

// hostedMCPToolList lists the tools a grant can call, in the same order for
// every protocol version.
func hostedMCPToolList(grant hostedMCPGrant) []Object {
	tools := append(hostedMCPTools(), hostedMCPConditionalTools(grant)...)
	if grant.allowsInbox() {
		tools = append(tools, hostedMCPInboxTools...)
	}
	if grant.managesInbox() {
		tools = append(tools, hostedMCPInboxWriteTools...)
	}
	if _, allowed := grant.toolAccess(hostedMCPCLILoginTool); allowed {
		tools = append(tools, hostedMCPCLILoginToolDefinition)
	}
	if _, allowed := grant.toolAccess(hostedMCPSyncTool); allowed {
		tools = append(tools, hostedMCPSyncToolDefinition)
	}
	if grant.agent {
		scoped := make([]Object, 0, len(tools))
		for _, tool := range tools {
			name := text(tool["name"])
			if name == hostedMCPReadProjectResource {
				name = "fetch_resource"
			}
			if _, allowed := grant.toolAccess(name); allowed {
				if name == "get_profile" {
					tool = merge(tool, Object{"description": "Identify this sponsored Orka agent seat."})
				}
				scoped = append(scoped, tool)
			}
		}
		return scoped
	}
	return tools
}

// hostedMCPToolCall runs tools/call for every protocol version. A tool that is
// unknown, or that the grant can't call, returns a refusal for a JSON-RPC
// error with code -32602. A tool that fails returns a result with isError.
func (a *API) hostedMCPToolCall(r *http.Request, apiOrigin string, grant hostedMCPGrant, params Object) (result Object, refusal string) {
	name := text(params["name"])
	if name == hostedMCPReadProjectResource {
		name = "fetch_resource"
	}
	known, allowed := grant.toolAccess(name)
	if !known {
		return nil, "Unknown hosted tool"
	}
	if !allowed {
		return nil, "Tool unavailable for this Orka connection. Check the project's access and the connection's permissions."
	}
	args := params["arguments"]
	if args == nil {
		args = Object{}
	}
	answer, failure := a.callHostedMCP(r, apiOrigin, grant, name, args)
	if failure != nil {
		message := "Hosted tool failed"
		if httpError, ok := errors.AsType[*HTTPError](failure); ok && httpError.Status < 500 {
			message = httpError.Message
		}
		return Object{"isError": true, "content": []Object{{"type": "text", "text": message}}}, ""
	}
	content := string(jsonBytes(answer))
	if name == hostedMCPCLILoginTool {
		content = cliLoginInstructions(object(answer))
	}
	return Object{"content": []Object{{"type": "text", "text": content}}, "structuredContent": answer}, ""
}

func hostedMCPValidRequestID(id any) bool {
	switch id.(type) {
	case string:
		return true
	default:
		return hostedMCPIntegerID.MatchString(string(jsonBytes(id)))
	}
}

func (a *API) callHostedMCP(r *http.Request, origin string, grant hostedMCPGrant, name string, args any) (any, error) {
	ctx := withHostedMCPCaller(r.Context(), grant)
	if name == feedbackTool {
		return a.submitFeedback(ctx, grant.user, hostedFeedbackClient(grant), args)
	}
	input := object(args)
	if input == nil {
		return nil, bad("Use a JSON object for tool arguments")
	}
	switch name {
	case handoffMCPList, handoffMCPCreate:
		return a.callHandoffMCP(ctx, handoffMCPAccess{user: grant.user, personal: grant.personal, projects: append([]string{}, grant.projects...)}, name, input)
	case "get_session_tools":
		return a.hostedMCPSessionTool(r, origin, grant, input)
	case hostedMCPCLILoginTool:
		return a.createCLILogin(ctx, grant, input)
	case hostedMCPSyncTool:
		return a.hostedMCPSync(ctx, grant, input)
	case hostedMCPSyncStatusTool:
		return a.hostedMCPSyncStatus(ctx, origin, grant, input)
	case hostedMCPInboxList, hostedMCPInboxRead, hostedMCPInboxSend, hostedMCPInboxUpdate, hostedMCPInboxListReplies, hostedMCPInboxReply:
		return a.callHostedMCPInbox(r, grant, name, input)
	}
	if name == "get_profile" {
		if len(input) != 0 {
			return nil, bad("Invalid tool arguments")
		}
		if grant.agent {
			return Object{"id": grant.user, "name": grant.clientName, "serviceOrigin": origin, "kind": "agent"}, nil
		}
		result, err := (Reader{a.Store, grant.user, origin}).run(ctx, name, input)
		if err == nil && grant.allowsInbox() {
			if profile := object(result); profile != nil {
				agent := grant.inboxSender("")
				if agent.source != "" {
					profile["sourceAgent"] = agent.source
					profile["sourceAgentFromConnection"] = agent.fromConnection
				}
			}
		}
		return result, err
	}
	if name == "list_projects" {
		if len(input) != 0 {
			return nil, bad("Invalid tool arguments")
		}
		return a.Store.read(ctx, func(q *Queries) any {
			// Only the connection's granted projects, not every project with
			// Hosted MCP on.
			return Object{"items": q.Rows(hostedMCPProjectRows+`p.id=any($2::text[]::uuid[]) order by p.name,p.id`, grant.user, grant.projects)}
		})
	}
	switch name {
	case "list_private_items":
		return a.hostedMCPListPrivateItems(ctx, grant, origin, input)
	case "fetch_private_item", "get_private_skill_file":
		return a.Store.read(ctx, func(q *Queries) any { return a.hostedMCPPrivateTool(q, grant, name, input) })
	case "search_resources", "list_skills":
		return a.hostedMCPCatalog(ctx, grant, origin, name, input)
	case "list_sessions", "get_project_context":
		return a.hostedMCPOneList(ctx, grant, origin, name, input)
	case "fetch_resource", "get_skill_file":
		return a.hostedMCPRead(ctx, origin, grant, name, input)
	}
	return a.hostedMCPTeamTool(ctx, origin, grant, name, input)
}

// hostedMCPRead reads a team resource, or with audience personal an Only me
// item, by its ID. A named project must be one the connection can read,
// whatever the audience. Without an audience, an ID the project doesn't have
// is read as an Only me item when the connection includes them.
func (a *API) hostedMCPRead(ctx context.Context, origin string, grant hostedMCPGrant, name string, input Object) (any, error) {
	audience, hinted := input["audience"]
	delete(input, "audience")
	if hinted && audience != audienceTeam && audience != audiencePersonal {
		return nil, bad("Choose the team or personal audience")
	}
	if raw, named := input["projectId"]; named && raw != "" {
		if project := strings.ToLower(text(raw)); raw != text(raw) || !validUUID(project) || !includes(grant.projects, project) {
			return nil, hostedMCPProjectUnavailable()
		}
	}
	if audience == audiencePersonal {
		return a.hostedMCPPersonalRead(ctx, grant, name, input)
	}
	result, err := a.hostedMCPTeamTool(ctx, origin, grant, name, clone(input))
	if missing, ok := errors.AsType[*HTTPError](err); ok && missing.Status == 404 && !hinted && grant.personal {
		if personal, failure := a.hostedMCPPersonalRead(ctx, grant, name, input); failure == nil {
			return personal, nil
		}
	}
	return result, err
}

// hostedMCPTeamTool runs a tool on a project the connection can read.
func (a *API) hostedMCPTeamTool(ctx context.Context, origin string, grant hostedMCPGrant, name string, input Object) (any, error) {
	project := strings.ToLower(text(input["projectId"]))
	if !validUUID(project) || !includes(grant.projects, project) {
		return nil, hostedMCPProjectUnavailable()
	}
	reader := Reader{a.Store, grant.user, origin}
	if name == "get_skill_file" {
		return reader.scoped(ctx, project, func(q *Queries) any {
			return a.hostedMCPSkillFile(q, reader, project, input)
		})
	}
	contract := "mcp:" + name
	if writeContract := hostedMCPTextWriteContracts[name]; writeContract != "" {
		contract = writeContract
	}
	parsed, err := ValidateContract(contract, input)
	if err != nil {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	input = object(parsed)
	input["projectId"] = project
	if hostedMCPTextWriteContracts[name] != "" {
		if input["audience"] == audiencePersonal {
			return a.hostedMCPPersonalTextWrite(ctx, reader, grant, name, input)
		}
		// Explicit Team and the historical omitted audience share a retry ID.
		delete(input, "audience")
	}
	if source := text(input["sourceId"]); source != "" {
		_, err := reader.scoped(ctx, project, func(q *Queries) any {
			a.Store.requireActiveSource(q, project, source)
			return nil
		})
		if err != nil {
			return nil, err
		}
	}
	if name == "fetch_resource" {
		return reader.scoped(ctx, project, func(q *Queries) any { return reader.fetchResource(q, project, input, grant.kinds()) })
	}
	if name == "prepare_claude_handoff" {
		return reader.scoped(ctx, project, func(q *Queries) any { return reader.handoff(q, project, input, grant.kinds(), false) })
	}
	if name == "list_requests" {
		return reader.scoped(ctx, project, func(q *Queries) any { return reader.listRequests(q, project, input, grant.kinds()) })
	}
	if name == "get_resource_history" || name == "compare_revisions" {
		_, err := reader.scoped(ctx, project, func(q *Queries) any {
			resource := reader.accepted(q, project, text(input["resourceId"]))
			q.Require(resource != nil && includes(grant.kinds(), policyClass(resource)), 404, "Source unavailable")
			return nil
		})
		if err != nil {
			return nil, err
		}
	}
	agent := grant.sourceAgent
	if agent == "" {
		agent = "hosted-mcp"
	}
	return reader.run(resourceAgentContext(ctx, agent), name, input)
}

func (a *API) hostedMCPSkillFile(q *Queries, reader Reader, project string, input Object) any {
	id, path := text(input["resourceId"]), text(input["path"])
	revision, offset, valid := hostedMCPPageArguments(input)
	if !q.Require(valid && validUUID(id) && revision > 0 && safePath(path, false) && len(input) <= 5, 400, "Choose a skill file and expected revision") {
		return nil
	}
	content, file := a.hostedMCPTeamSkillFile(q, reader, project, id, revision, path)
	if file == nil {
		return nil
	}
	return hostedMCPFilePage(q, content, path, revision, offset, flag(file["executable"]), audienceTeam)
}

// hostedMCPTeamSkillFile reads a whole file of a team skill at the revision
// the caller expects. get_skill_file pages it, and the Skills extension serves
// it whole. Neither serves operating-system metadata.
func (a *API) hostedMCPTeamSkillFile(q *Queries, reader Reader, project, id string, revision int64, path string) ([]byte, Object) {
	resource := reader.accepted(q, project, id)
	if !q.Require(resource != nil && resource["kind"] == "skill", 404, "Skill unavailable") ||
		!q.Require(number(resource["revision"]) == revision, 409, "Skill changed. Read the new manifest before retrying.") {
		return nil, nil
	}
	for _, file := range withoutOSMetadata(array(resource["files"])) {
		if field(file, "path") != path {
			continue
		}
		content := a.Store.readBlob(q, project, text(field(file, "hash")))
		if !q.Require(int64(len(content)) == number(field(file, "size")) && len(content) <= 1_000_000, 422, "Skill file unavailable") {
			return nil, nil
		}
		return content, object(file)
	}
	q.Require(false, 404, "Skill file unavailable")
	return nil, nil
}

// hostedMCPPrivateTool runs the fetch_private_item and get_private_skill_file
// aliases with their own arguments, through the Only me readers that
// read_project_resource and get_skill_file use.
func (a *API) hostedMCPPrivateTool(q *Queries, grant hostedMCPGrant, name string, input Object) any {
	if !q.Require(grant.personal && privateCloudMCPRead(q, grant.user), 404, "Only me items are unavailable for this connection") {
		return nil
	}
	id := text(input["id"])
	revision, offset, valid := hostedMCPPageArguments(input)
	if !q.Require(valid && validUUID(id) && (offset == 0 || revision > 0), 400, "Choose a private item and current revision") {
		return nil
	}
	if name == "get_private_skill_file" {
		return a.onlyMeSkillFile(q, grant, id, revision, text(input["path"]), offset)
	}
	return a.onlyMeRead(q, grant, id, revision, offset)
}

// hostedMCPPersonalRead reads an Only me item for read_project_resource or
// get_skill_file. The item's ID names it, so projectId isn't needed.
func (a *API) hostedMCPPersonalRead(ctx context.Context, grant hostedMCPGrant, name string, input Object) (any, error) {
	if !grant.personal {
		return nil, hostedMCPOnlyMeUnavailable()
	}
	known := []string{"projectId", "resourceId", "expectedRevision", "offset"}
	if name == "get_skill_file" {
		known = append(known, "path")
	}
	for key := range input {
		if !includes(known, key) {
			return nil, bad("Invalid tool arguments. Check the tool schema.")
		}
	}
	id, path := text(input["resourceId"]), text(input["path"])
	revision, offset, valid := hostedMCPPageArguments(input)
	return a.Store.read(ctx, func(q *Queries) any {
		if !q.Require(privateCloudMCPRead(q, grant.user), 404, "Only me items are unavailable for this connection") {
			return nil
		}
		if name == "get_skill_file" {
			if !q.Require(valid && validUUID(id) && revision > 0 && safePath(path, false), 400, "Choose a skill file and expected revision") {
				return nil
			}
			return a.onlyMeSkillFile(q, grant, id, revision, path, offset)
		}
		if !q.Require(valid && validUUID(id) && (offset == 0 || revision > 0), 400, "Choose a private item and current revision") {
			return nil
		}
		return a.onlyMeRead(q, grant, id, revision, offset)
	})
}

// onlyMeRead reads a page of an Only me item, at expectedRevision when it is
// given. A skill returns its manifest, and a session its readable
// conversation without tool records.
func (a *API) onlyMeRead(q *Queries, grant hostedMCPGrant, id string, revision, offset int64) any {
	item := a.Store.privateCloudItem(q, grant.user, id, revision)
	kind := text(item["kind"])
	if !q.Require(item != nil && grant.allows(kind), 404, "Private item unavailable") {
		return nil
	}
	content := object(item["content"])
	source := Object{"id": item["id"], "kind": kind, "title": item["title"], "revision": item["revision"], "updatedAt": item["updatedAt"], "audience": audiencePersonal, "projectId": item["projectId"]}
	if kind == "skill" {
		files, err := onlyMeSkillFiles(content)
		if !q.Check(err) {
			return nil
		}
		return merge(source, Object{"files": withoutOSMetadata(values(files)), "snapshotHash": skillSnapshotHash(values(files))})
	}
	if kind == "session" {
		source["representation"] = "readable conversation; tool records excluded"
	}
	return merge(source, hostedMCPTextPage(q, onlyMeText(kind, content), offset))
}

// onlyMeSkillFile reads a page of a file from exactly this revision of an
// Only me skill, under the same 1 MB cap as a team skill's files. It serves
// no operating-system metadata either.
func (a *API) onlyMeSkillFile(q *Queries, grant hostedMCPGrant, id string, revision int64, path string, offset int64) any {
	item := a.Store.privateCloudItem(q, grant.user, id, revision)
	kind := text(item["kind"])
	if !q.Require(item != nil && grant.allows(kind), 404, "Private item unavailable") ||
		!q.Require(kind == "skill" && revision > 0, 404, "Private skill unavailable") {
		return nil
	}
	for _, file := range withoutOSMetadata(array(field(item["content"], "files"))) {
		if field(file, "path") != path {
			continue
		}
		data, err := hostedMCPPrivateFileBytes(file)
		if !q.Check(err) || !q.Require(len(data) <= 1_000_000, 422, "Skill file unavailable") {
			return nil
		}
		return hostedMCPFilePage(q, data, path, revision, offset, flag(field(file, "executable")), audiencePersonal)
	}
	q.Require(false, 404, "Private skill file unavailable")
	return nil
}

func hostedMCPPageArguments(input Object) (revision, offset int64, valid bool) {
	for _, key := range []string{"expectedRevision", "offset"} {
		if raw := input[key]; raw != nil && !hostedMCPUnsigned.MatchString(string(jsonBytes(raw))) {
			return 0, 0, false
		}
	}
	return number(input["expectedRevision"]), number(input["offset"]), true
}

func hostedMCPPrivateFileBytes(file any) ([]byte, error) {
	content := text(field(file, "content"))
	if field(file, "encoding") == "base64" {
		return base64.StdEncoding.DecodeString(content)
	}
	return []byte(content), nil
}

// hostedMCPFilePage is a page of a team or Only me skill file, labelled with
// its audience.
func hostedMCPFilePage(q *Queries, contents []byte, path string, revision, offset int64, executable bool, audience string) Object {
	result := Object{"path": path, "hash": bytesHash(contents), "size": len(contents), "revision": revision, "executable": executable,
		"audience": audience}
	if utf8.Valid(contents) && !strings.ContainsRune(string(contents), 0) {
		return merge(merge(result, Object{"encoding": "utf8", "offsetUnit": "utf16"}), hostedMCPTextPage(q, string(contents), offset))
	}
	if !q.Require(offset <= int64(len(contents)), 400, "Offset exceeds file length") {
		return nil
	}
	end := min(offset+hostedMCPPage, int64(len(contents)))
	var next any
	if end < int64(len(contents)) {
		next = end
	}
	return merge(result, Object{"encoding": "base64", "offsetUnit": "bytes", "data": base64.StdEncoding.EncodeToString(contents[offset:end]), "offset": offset, "nextOffset": next})
}

func hostedMCPTextPage(q *Queries, value string, offset int64) Object {
	units := utf16.Encode([]rune(value))
	length := int64(len(units))
	lowSurrogate := func(index int64) bool {
		return index < length && units[index] >= 0xDC00 && units[index] <= 0xDFFF
	}
	if !q.Require(offset <= length && !lowSurrogate(offset), 400, "Choose an offset at a character boundary") {
		return nil
	}
	end := min(offset+hostedMCPPage, length)
	var next any
	if end < length {
		if lowSurrogate(end) {
			end--
		}
		next = end
	}
	return Object{"text": string(utf16.Decode(units[offset:end])), "offset": offset, "nextOffset": next, "totalCharacters": length}
}
