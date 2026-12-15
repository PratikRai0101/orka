package server

import (
	"context"
	"encoding/base64"
	"strings"
	"time"
)

const (
	handoffMCPList   = "list_handoffs"
	handoffMCPCreate = "create_handoff"
	handoffMCPRead   = "handoffs"
	handoffMCPWrite  = "create_handoffs"
)

type handoffMCPAccess struct {
	user     string
	personal bool
	// nil permits all active memberships. Hosted MCP always supplies a
	// non-nil slice from its consented, currently enabled projects.
	projects []string
}

func isHandoffMCPTool(name string) bool {
	return name == handoffMCPList || name == handoffMCPCreate
}

func (a *API) callHandoffMCP(ctx context.Context, access handoffMCPAccess, name string, input any) (any, error) {
	if !a.Settings.dashboardBridgeEnabled() {
		return nil, handoffUnavailable()
	}
	if name == handoffMCPCreate {
		raw := jsonBytes(input)
		if len(raw) > handoffBodyLimit {
			return nil, &HTTPError{Status: 413, Message: "Handoff exceeds payload size limit"}
		}
		requestID, payload, canonical, err := parseHandoffCreate(raw)
		if err != nil {
			return nil, err
		}
		if payload.ProjectID == "" && !access.personal ||
			payload.ProjectID != "" && access.projects != nil && !includes(access.projects, payload.ProjectID) {
			return nil, handoffUnavailable()
		}
		result, _, err := a.Store.createHandoff(ctx, access.user, requestID, payload, canonical, a.Settings.DashboardURL)
		return result, err
	}
	parsed, err := ValidateContract("mcp:"+name, input)
	if err != nil {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	limit := int(number(field(parsed, "limit")))
	if limit == 0 {
		limit = 20
	}
	var createdAt, id any
	if cursor := text(field(parsed, "cursor")); cursor != "" {
		encoded, err := base64.RawURLEncoding.DecodeString(cursor)
		var after handoffListCursor
		if err != nil || !decodeStrictJSON(encoded, &after) || !validUUID(after.ID) {
			return nil, bad("Invalid handoff cursor")
		}
		// Use the same representation as the generated cursor, rather than
		// letting PostgreSQL parse an arbitrary caller-supplied timestamp.
		stamp, err := time.Parse(time.RFC3339Nano, after.CreatedAt)
		if err != nil || stamp.Year() < 1 || !strings.HasSuffix(after.CreatedAt, "Z") {
			return nil, bad("Invalid handoff cursor")
		}
		createdAt, id = after.CreatedAt, after.ID
	}
	return a.Store.read(ctx, func(q *Queries) any {
		rows := q.Rows(`select h.id,h.title,h.created_by as "creatorId",h.project_id as "projectId",p.name as "projectName",
			h.created_at as "createdAt",`+handoffCursorColumn+`
			from orka.handoffs h
			left join orka.projects p on p.id=h.project_id and p.archived_at is null and p.deleted_at is null
			left join orka.members m on m.project_id=p.id and m.user_id=$1
			where h.revoked_at is null and h.expires_at>now() and `+handoffCursorFilter+`
			and ((h.project_id is null and h.created_by=$1 and $5) or
				(m.project_id is not null and ($6::text[] is null or h.project_id=any($6::text[]::uuid[]))))
			order by h.created_at desc,h.id limit $4`, access.user, createdAt, id, limit+1, access.personal, access.projects)
		items, cursor := handoffPage(rows, limit)
		for _, item := range items {
			item["url"] = handoffURL(a.Settings.DashboardURL, text(item["id"]))
		}
		var next any
		if cursor != nil {
			next = base64.RawURLEncoding.EncodeToString(jsonBytes(cursor))
		}
		return Object{"items": items, "nextCursor": next}
	})
}
