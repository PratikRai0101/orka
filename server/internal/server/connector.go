package server

import (
	_ "embed"
	"encoding/json"
	"fmt"
	"net/http"
	"strings"
)

//go:embed mcp-tools.json
var toolBytes []byte

var connectorTools []Object

func init() {
	metadataByName := map[string]struct {
		title       string
		destructive bool
	}{
		feedbackTool:             {title: "Send Orka feedback"},
		"get_profile":            {title: "Get profile"},
		"list_projects":          {title: "List projects"},
		"get_project_context":    {title: "Get project context"},
		"list_team_members":      {title: "List team members"},
		"list_sessions":          {title: "List sessions"},
		handoffMCPList:           {title: "List browser handoffs"},
		handoffMCPCreate:         {title: "Create browser handoff"},
		"fetch_resource":         {title: "Fetch resource"},
		"prepare_claude_handoff": {title: "Prepare Claude handoff"},
		"search_resources":       {title: "Search resources"},
		"get_resource_history":   {title: "Get resource history"},
		"compare_revisions":      {title: "Compare revisions"},
		"list_skills":            {title: "List shared skills"},
		"create_memory":          {title: "Create memory"},
		"update_plan":            {title: "Update plan", destructive: true},
		"get_permissions":        {title: "Get permissions"},
		"update_permissions":     {title: "Update permissions", destructive: true},
		"list_requests":          {title: "List requests"},
		"review_request":         {title: "Review request", destructive: true},
		"resolve_conflict":       {title: "Resolve conflict", destructive: true},
	}

	if err := json.Unmarshal(toolBytes, &connectorTools); err != nil {
		panic(err)
	}
	connectorTools = append([]Object{{"name": "get_profile", "description": "Identify the account currently signed in to Orka desktop.", "scope": "orka.read", "inputSchema": Object{"type": "object", "properties": Object{}, "additionalProperties": false}}}, connectorTools...)
	for _, tool := range connectorTools {
		name := text(tool["name"])
		metadata, ok := metadataByName[name]
		if !ok {
			panic(fmt.Sprintf("missing connector tool metadata for %q", name))
		}
		readOnly := text(tool["scope"]) == "orka.read" || name == handoffMCPList
		if readOnly && metadata.destructive {
			panic(fmt.Sprintf("connector tool %q is both read-only and destructive", name))
		}
		tool["title"] = metadata.title
		tool["annotations"] = Object{
			"title":           metadata.title,
			"readOnlyHint":    readOnly,
			"destructiveHint": metadata.destructive,
			"idempotentHint":  name != feedbackTool && name != handoffMCPCreate,
			"openWorldHint":   name == handoffMCPCreate,
		}
	}
}

func (a *API) availableConnectorTools() []Object {
	if a.Settings.dashboardBridgeEnabled() {
		return connectorTools
	}
	tools := make([]Object, 0, len(connectorTools)-1)
	for _, tool := range connectorTools {
		if tool["name"] != feedbackTool && !isHandoffMCPTool(text(tool["name"])) {
			tools = append(tools, tool)
		}
	}
	return tools
}

// The desktop authenticates this request with its current session. Connector
// approvals stay on that Mac; project authorization is rechecked by Reader.
func (a *API) connectorTool(r *http.Request, user, name string, input any) (any, error) {
	if isHandoffMCPTool(name) {
		answer, err := a.callHandoffMCP(r.Context(), handoffMCPAccess{user: user, personal: true}, name, input)
		if err != nil {
			return nil, err
		}
		return connectorToolResult(answer), nil
	}
	if name == feedbackTool {
		answer, err := a.submitFeedback(r.Context(), user, localFeedbackClient(r), input)
		if err != nil {
			return nil, err
		}
		return connectorToolResult(answer), nil
	}
	if _, known := contracts["mcp:"+name]; !known {
		return nil, bad("Unknown Orka tool")
	}
	parsed, err := ValidateContract("mcp:"+name, input)
	if err != nil {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	if name == "get_project_context" && !validMCPScope(text(field(parsed, "scope"))) {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, &HTTPError{Status: 503, Message: "Configure the Orka service PUBLIC_URL before using desktop connectors"}
	}
	answer, err := (Reader{a.Store, user, origin}).run(resourceAgentContext(r.Context(), "desktop-connector"), name, object(parsed))
	if err != nil {
		return nil, err
	}
	return connectorToolResult(answer), nil
}

func connectorToolResult(answer any) Object {
	structured := answer
	switch answer.(type) {
	case []Object, []any:
		structured = Object{"items": answer}
	}
	return Object{"content": []Object{{"type": "text", "text": string(jsonBytes(structured))}}, "structuredContent": structured}
}

// Historical source links open the desktop without exposing any resource data
// or providing another connector authentication path.
func (a *API) connectorSource(w http.ResponseWriter, r *http.Request) error {
	parts := strings.Split(strings.TrimPrefix(r.URL.Path, "/mcp/source/"), "/")
	if len(parts) != 2 || !validUUID(parts[0]) || !validUUID(parts[1]) {
		return bad("Invalid source link")
	}
	if a.Settings.DashboardURL != "" && !fromDashboard(r) {
		http.Redirect(w, r, a.Settings.DashboardURL+r.URL.Path, http.StatusTemporaryRedirect)
		return nil
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("X-Robots-Tag", "noindex, nofollow, noarchive")
	_, err := fmt.Fprintf(w, `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Orka source</title><h1>Open this source in Orka</h1><p>Sign in to the matching Orka service to view this project resource.</p><a href="orka://project/%s/%s">Open Orka</a><p>Project: %s<br>Resource: %s</p></html>`, parts[0], parts[1], parts[0], parts[1])
	return err
}

func validMCPScope(s string) bool {
	if s == "" {
		return true
	}
	if strings.HasPrefix(s, "/") || strings.Contains(s, "\\") {
		return false
	}
	for _, part := range strings.Split(s, "/") {
		if part == "" || part == "." || part == ".." {
			return false
		}
	}
	return true
}
