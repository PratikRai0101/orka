package server

import (
	"context"
	"strings"
)

func (a *API) readInboxMessage(q *Queries, access inboxAccess, id string, discoverTargets bool) Object {
	message := access.message(q, id)
	if discoverTargets && a.Settings.hostedMCP != nil && message["status"] == "open" {
		message["assignableAgents"] = a.inboxAssignableAgents(q, access.user, text(message["projectId"]))
	}
	return message
}

func (a *API) updateInboxMessage(ctx context.Context, access inboxAccess, input inboxActionInput) (any, error) {
	return a.Store.transaction(ctx, func(q *Queries) any {
		if input.Action == "assign" {
			return a.assignInboxAgent(q, access, input)
		}
		return access.update(q, input)
	})
}

func inboxMessageProject(message Object) *string {
	if id := text(message["projectId"]); id != "" {
		return &id
	}
	return nil
}

func (access inboxAccess) showInboxAssignment(row Object) {
	assignedAgent := text(row["assigned_agent_id"])
	delete(row, "assigned_agent_id")
	if assignedAgent == "" {
		delete(row, "assignedAgentName")
		return
	}
	if access.connectionID != "" {
		assignedToYou := assignedAgent == access.connectionID
		row["claimedByYou"] = assignedToYou
		if assignedToYou {
			row["assignedToYou"] = true
		}
	}
}

// An assignment targets a durable OAuth grant owned by the caller. The same
// redirect, resource and destination checks used for tool access apply here.
func (a *API) inboxAssignableAgents(q *Queries, user, project string) []Object {
	agents := []Object{}
	config := a.Settings.hostedMCP
	if config == nil || project == "" && !privateCloudMCPRead(q, user) {
		return agents
	}
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return agents
	}
	legacy := origin + hostedMCPPath
	rows := q.Rows(`select c.id,d.name,c.created_at as "createdAt",c.personal_cloud,c.redirect_uri,d.registration_hash,
		coalesce(c.resource_uri,$3) as resource,`+hostedMCPActiveProjectIDs+` as project_ids
		from orka.hosted_mcp_connections c join orka.hosted_mcp_clients d on d.id=c.client_id
		where c.user_id=$1 and c.revoked_at is null and c.expires_at>now() and 'inbox'=any(c.data_types)
		order by c.created_at desc,c.id limit 100`, user, config.projectIDs, legacy)
	labels := make(map[string]int, len(rows))
	for _, row := range rows {
		uri := text(row["redirect_uri"])
		if !config.allowsClientRedirect(uri, text(row["registration_hash"])) || !config.resourceAllowed(text(row["resource"]), legacy) {
			continue
		}
		if project == "" && !flag(row["personal_cloud"]) || project != "" && !includes(stringsOf(row["project_ids"]), project) {
			continue
		}
		label := config.clientLabel(text(row["name"]), uri)
		labels[label]++
		agents = append(agents, Object{"id": row["id"], "name": label, "createdAt": row["createdAt"]})
	}
	for _, agent := range agents {
		name := text(agent["name"])
		if labels[name] > 1 {
			id := strings.ReplaceAll(text(agent["id"]), "-", "")
			agent["name"] = name + " · " + id[:12]
		}
	}
	return agents
}

func (a *API) assignInboxAgent(q *Queries, access inboxAccess, input inboxActionInput) Object {
	message := access.message(q, input.ID)
	if q.Err() != nil || !access.lockProject(q, inboxMessageProject(message)) {
		return nil
	}
	if !q.Require(message["status"] == "open" && number(message["revision"]) == input.ExpectedRevision,
		409, "This handoff changed. Refresh the inbox and try again.") {
		return nil
	}
	const unavailable = "This agent is no longer available for the inbox destination"
	// Hold the selected grant while validating its current destination access.
	connection := q.One(`select id from orka.hosted_mcp_connections where id=$1 and user_id=$2 for share`,
		input.AgentConnectionID, access.user)
	if !q.Require(connection != nil, 404, unavailable) {
		return nil
	}
	var label string
	for _, agent := range a.inboxAssignableAgents(q, access.user, text(message["projectId"])) {
		if agent["id"] == connection["id"] {
			label = text(agent["name"])
			break
		}
	}
	if !q.Require(label != "", 404, unavailable) {
		return nil
	}
	changed := q.Exec(`update orka.inbox_messages set status='claimed',claimed_by=$3,revision=revision+1,
		assigned_agent_id=$4,assigned_agent_name=$5 where id=$1 and revision=$2 and status='open'`,
		input.ID, input.ExpectedRevision, access.user, connection["id"], label)
	if !q.Require(changed == 1, 409, "This handoff changed. Refresh the inbox and try again.") {
		return nil
	}
	return access.message(q, input.ID)
}
