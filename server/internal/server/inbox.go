package server

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"math"
	"net/http"
	"regexp"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/jackc/pgx/v5/pgconn"
)

const inboxPath = "/v2/inbox"
const inboxPageSize = 40
const inboxAuthorLimit = 120
const inboxBodyLimit = 8000
const inboxMetadataLimit = 8192
const inboxMetadataDepth = 64
const inboxMetadataSafeInteger = 1<<53 - 1

const (
	inboxAgentHeader  = "X-Orka-Inbox-Agent"
	inboxAgentClaude  = "claude"
	inboxAgentCodex   = "codex"
	inboxAgentCursor  = "cursor"
	inboxAgentGrok    = "grok"
	inboxAgentLimit   = 48
	inboxAgentPattern = `^[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?$`
)

var inboxAgentID = regexp.MustCompile(inboxAgentPattern)

type inboxAgentAttribution struct {
	source         string
	fromConnection bool
}

// Keep the existing column readable by binaries from before the migration.
func (agent inboxAgentAttribution) columns() (legacy, extended string) {
	if agent.source == inboxAgentClaude || agent.source == inboxAgentCodex {
		return agent.source, ""
	}
	return "", agent.source
}

// A nil project slice means all active project memberships for a signed-in
// account. Hosted MCP always passes a non-nil set of consented projects.
type inboxAccess struct {
	user                  string
	personal              bool
	projects              []string
	details               bool
	threads               bool
	images                bool
	showSourceAgent       bool
	extendedAgentIdentity bool
	agentAssignment       bool
	connectionID          string
}

type inboxMessageInput struct {
	ID        string            `json:"id"`
	ProjectID *string           `json:"projectId"`
	Title     string            `json:"title"`
	Body      string            `json:"body"`
	Audience  *string           `json:"audience"`
	Author    string            `json:"author"`
	Metadata  json.RawMessage   `json:"metadata"`
	Images    []inboxImageInput `json:"images"`
	agent     inboxAgentAttribution
}

type inboxActionInput struct {
	ID                string  `json:"id"`
	Action            string  `json:"action"`
	ExpectedRevision  int64   `json:"expectedRevision"`
	AgentConnectionID *string `json:"agentConnectionId"`
}

func inboxRouteID(path string) (id string, replies, ok bool) {
	if path == inboxPath {
		return "", false, true
	}
	id, found := strings.CutPrefix(path, inboxPath+"/")
	id, replies = strings.CutSuffix(id, "/replies")
	return strings.ToLower(id), replies, found && validUUID(id)
}

func inboxDashboardRoute(method, path string) bool {
	if _, _, image := inboxImageRouteID(path); image {
		return method == http.MethodGet
	}
	_, _, route := inboxRouteID(path)
	return route && (method == http.MethodGet || method == http.MethodPost)
}

func validInboxSourceAgent(agent string) bool {
	return inboxAgentID.MatchString(agent)
}

func inboxRequestSourceAgent(r *http.Request) inboxAgentAttribution {
	values := r.Header.Values(inboxAgentHeader)
	if !fromDashboard(r) && len(values) == 1 && validInboxSourceAgent(values[0]) {
		return inboxAgentAttribution{source: values[0]}
	}
	return inboxAgentAttribution{}
}

func (a *API) inboxRoute(w http.ResponseWriter, r *http.Request, path, user string) (any, bool, error) {
	id, replies, _ := inboxRouteID(path)
	query := r.URL.Query()
	access := inboxAccess{
		user: user, personal: true, details: query.Get("details") == "1", threads: query.Get("threads") == "1",
		images:                query.Get("images") == "1",
		showSourceAgent:       query.Get("agent") == "1",
		extendedAgentIdentity: query.Get("agentIdentity") == "1",
		agentAssignment:       query.Get("agentAssignment") == "1",
	}
	ctx := r.Context()
	switch r.Method {
	case http.MethodGet:
		result, err := a.Store.read(ctx, func(q *Queries) any {
			if replies {
				return access.replies(q, id, query.Get("cursor"))
			}
			if id != "" {
				return a.readInboxMessage(q, access, id, access.agentAssignment)
			}
			return access.list(q, query.Get("status"), query.Get("cursor"), nil)
		})
		return result, false, err
	case http.MethodPost:
		limit := int64(65_536)
		if id == "" || replies {
			limit = inboxWriteRequestBytes
		}
		raw, err := readBytes(w, r, limit)
		if err != nil {
			if limit == inboxWriteRequestBytes {
				err = inboxImageRequestError(err)
			}
			return nil, false, err
		}
		if replies {
			var input inboxReplyInput
			if !decodeStrictJSON(raw, &input) {
				return nil, false, bad("Invalid inbox reply")
			}
			input.agent = inboxRequestSourceAgent(r)
			result, err := a.replyToInboxMessage(ctx, access, id, input)
			return result, false, err
		}
		if id == "" {
			input, err := parseInboxMessage(raw, false)
			if err != nil {
				return nil, false, err
			}
			input.agent = inboxRequestSourceAgent(r)
			result, err := a.sendInboxMessage(ctx, access, input)
			return result, false, err
		}
		input, err := parseInboxAction(raw, id)
		if err != nil {
			return nil, false, err
		}
		result, err := a.updateInboxMessage(ctx, access, input)
		return result, false, err
	default:
		w.Header().Set("Allow", "GET, POST")
		return nil, false, &HTTPError{Status: http.StatusMethodNotAllowed, Message: "Method not allowed"}
	}
}

func parseInboxMessage(raw []byte, tool bool) (inboxMessageInput, error) {
	var input inboxMessageInput
	if !decodeStrictJSON(raw, &input) || !validUUID(input.ID) {
		return input, bad("Choose a valid inbox request ID")
	}
	input.ID = strings.ToLower(input.ID)
	input.Title = strings.TrimSpace(input.Title)
	if !validInboxText(input.Title, 160) || !validInboxText(input.Body, inboxBodyLimit) {
		return input, bad("Enter a title up to 160 characters and a message up to 8,000 characters")
	}
	input.Author = strings.TrimSpace(input.Author)
	if utf8.RuneCountInString(input.Author) > inboxAuthorLimit || strings.ContainsFunc(input.Author, unicode.IsControl) {
		return input, bad("Enter an author name up to 120 characters on one line")
	}
	if len(input.Metadata) == 0 {
		input.Metadata = json.RawMessage("{}")
	} else {
		decoded, err := decode(input.Metadata)
		metadata := object(decoded)
		if err != nil || metadata == nil {
			return input, bad("Metadata must be a JSON object")
		}
		for _, key := range []string{"projectId", "projectName"} {
			if _, exists := metadata[key]; exists {
				return input, bad("Orka sets projectId and projectName from the destination")
			}
		}
		if err := validateInboxMetadataValue(metadata, 1); err != nil {
			return input, err
		}
		input.Metadata = jsonBytes(metadata)
		if len(input.Metadata) > inboxMetadataLimit {
			return input, bad("Metadata must be at most 8192 bytes as compact JSON")
		}
	}
	if input.ProjectID != nil {
		project := strings.ToLower(*input.ProjectID)
		if !validUUID(project) {
			return input, bad("Choose a valid team project")
		}
		input.ProjectID = &project
	}
	if tool {
		audience := "private"
		if input.ProjectID != nil {
			audience = "team"
		}
		if input.Audience == nil || *input.Audience != audience {
			return input, bad("Choose a private destination or a team project")
		}
	} else if input.Audience != nil {
		return input, bad("Use projectId to choose a team destination")
	}
	return input, nil
}

// Keep metadata readable in clients that decode with double precision and a
// bounded recursion depth. PostgreSQL accepts a wider range of JSON values.
func validateInboxMetadataValue(value any, depth int) error {
	switch value := value.(type) {
	case json.Number:
		number, err := value.Float64()
		if err != nil || math.Trunc(number) == number && math.Abs(number) > inboxMetadataSafeInteger {
			return bad("Use finite metadata numbers and write large integers as JSON strings")
		}
	case string:
		if strings.ContainsRune(value, 0) {
			return bad("Remove null characters from metadata")
		}
	case Object:
		if depth > inboxMetadataDepth {
			return bad("Keep metadata within 64 nested levels")
		}
		for key, item := range value {
			if strings.ContainsRune(key, 0) {
				return bad("Remove null characters from metadata")
			}
			if err := validateInboxMetadataValue(item, depth+1); err != nil {
				return err
			}
		}
	case []any:
		if depth > inboxMetadataDepth {
			return bad("Keep metadata within 64 nested levels")
		}
		for _, item := range value {
			if err := validateInboxMetadataValue(item, depth+1); err != nil {
				return err
			}
		}
	}
	return nil
}

func validInboxText(s string, maxLength int) bool {
	return strings.TrimSpace(s) != "" && utf8.RuneCountInString(s) <= maxLength && !strings.ContainsRune(s, 0)
}

func parseInboxAction(raw []byte, routeID string) (inboxActionInput, error) {
	var input inboxActionInput
	if !decodeStrictJSON(raw, &input) {
		return input, bad("Invalid inbox action")
	}
	if routeID != "" && input.ID == "" {
		input.ID = routeID
	}
	input.ID = strings.ToLower(input.ID)
	if !validUUID(input.ID) || routeID != "" && input.ID != routeID || input.ExpectedRevision < 1 {
		return input, bad("Choose a message, current revision, and valid inbox action")
	}
	if input.Action == "assign" {
		if input.AgentConnectionID == nil || !validUUID(*input.AgentConnectionID) {
			return input, bad("Choose a connected agent")
		}
	} else if input.AgentConnectionID != nil || !includes([]string{"claim", "release", "complete"}, input.Action) {
		return input, bad("Choose a valid inbox action")
	}
	return input, nil
}

// The same membership predicate selects team destinations, filters messages,
// and locks the active membership before changing its inbox.
const inboxProjects = ` from orka.projects p join orka.members m on m.project_id=p.id
	where m.user_id=$1 and p.archived_at is null and p.deleted_at is null
	and ($2::text[] is null or p.id=any($2::text[]::uuid[]))`

const inboxVisibility = `((i.project_id is null and $3 and i.author_id=$1)
	or i.project_id in (select p.id` + inboxProjects + `))`

const inboxColumns = `i.id,i.project_id as "projectId",project.name as "projectName",i.title,left(i.body,160) as preview,
	i.created_at as "createdAt",i.status,i.revision,coalesce(author.display_name,'Orka member') as "authorName",
	case when i.claimed_by is not null then coalesce(claimant.display_name,'Orka member') end as "claimedByName"`

const inboxActivityAt = "coalesce(i.last_reply_at,i.created_at)"

const inboxRows = ` from orka.inbox_messages i
	left join orka.projects project on project.id=i.project_id
	left join orka.profiles author on author.user_id=i.author_id
	left join orka.profiles claimant on claimant.user_id=i.claimed_by`

func (access inboxAccess) columns() string {
	columns := inboxColumns
	if access.details {
		columns += ",i.author_label as author"
	}
	if access.threads {
		columns += `,i.reply_count as "replyCount",` + inboxActivityAt + ` as "lastActivityAt"`
	}
	if access.agentAssignment {
		columns += `,coalesce(i.claimed_by=$1,false) as "claimedByYou",i.assigned_agent_id,i.assigned_agent_name as "assignedAgentName"`
	} else {
		columns += `,(coalesce(i.claimed_by=$1,false) and i.assigned_agent_id is null) as "claimedByYou"`
	}
	return columns + access.agentColumns("i")
}

func (access inboxAccess) agentColumns(alias string) string {
	if !access.showSourceAgent {
		return ""
	}
	if access.extendedAgentIdentity {
		return `,coalesce(` + alias + `.source_agent_identity,` + alias + `.source_agent) as "sourceAgent",nullif(` + alias + `.source_agent_from_connection,false) as "sourceAgentFromConnection"`
	}
	return `,` + alias + `.source_agent as "sourceAgent"`
}

func omitUnknownInboxSourceAgent(row Object) {
	if row["sourceAgent"] == nil {
		delete(row, "sourceAgent")
	}
	if row["sourceAgentFromConnection"] == nil {
		delete(row, "sourceAgentFromConnection")
	}
}

func inboxCursor(q *Queries, cursor string) (*time.Time, *string) {
	if cursor == "" {
		return nil, nil
	}
	if !q.Require(len(cursor) <= 128, 400, "Invalid inbox cursor") {
		return nil, nil
	}
	decoded, err := base64.RawURLEncoding.DecodeString(cursor)
	stamp, key, found := strings.Cut(string(decoded), " ")
	parsed, timeErr := time.Parse(time.RFC3339Nano, stamp)
	if !q.Require(err == nil && found && timeErr == nil && validUUID(key), 400, "Invalid inbox cursor") {
		return nil, nil
	}
	return &parsed, &key
}

// The cursor needs PostgreSQL's microseconds even though normal timestamps in
// API responses are rounded to milliseconds.
func inboxCursorColumn(column string) string {
	return `,to_char(` + column + ` at time zone 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') as cursor_at`
}

func inboxPage(rows []Object) ([]Object, any) {
	var next any
	if len(rows) > inboxPageSize {
		rows = rows[:inboxPageSize]
		last := rows[len(rows)-1]
		next = base64.RawURLEncoding.EncodeToString([]byte(text(last["cursor_at"]) + " " + text(last["id"])))
	}
	for _, row := range rows {
		delete(row, "cursor_at")
		omitUnknownInboxSourceAgent(row)
	}
	return rows, next
}

func (access inboxAccess) list(q *Queries, status, cursor string, assignedAgent *string) Object {
	if !q.Require(status == "" || includes([]string{"open", "claimed", "done"}, status), 400, "Invalid inbox status") {
		return nil
	}
	at, id := inboxCursor(q, cursor)
	order := "i.created_at"
	if access.threads {
		order = inboxActivityAt
	}
	rows, next := inboxPage(q.Rows(`select `+access.columns()+inboxCursorColumn(order)+inboxRows+`
		where `+inboxVisibility+` and ($4='' or i.status=$4)
		and ($5::timestamptz is null or (`+order+`,i.id)<($5,$6::uuid))
		and ($8::uuid is null or i.assigned_agent_id=$8)
		order by `+order+` desc,i.id desc limit $7`, access.user, access.projects, access.personal, status, at, id, inboxPageSize+1, assignedAgent))
	for _, row := range rows {
		access.showInboxAssignment(row)
	}
	projects := q.Rows("select p.id,p.name"+inboxProjects+" order by p.name,p.id", access.user, access.projects)
	result := Object{"items": rows, "nextCursor": next, "projects": projects, "privateAvailable": access.personal}
	if access.details {
		result["detailsSupported"] = true
	}
	if access.threads {
		result["threadsSupported"] = true
	}
	if access.images {
		result["imagesSupported"] = true
	}
	return result
}

func (access inboxAccess) message(q *Queries, id string) Object {
	columns := access.columns() + ",i.body"
	if access.images {
		columns += inboxImageMessage.columns("i.id")
	}
	if access.details {
		columns += ",i.metadata::text as metadata"
	}
	row := q.One("select "+columns+inboxRows+" where i.id=$4 and "+inboxVisibility, access.user, access.projects, access.personal, id)
	omitUnknownInboxSourceAgent(row)
	omitEmptyInboxImages(row)
	access.showInboxAssignment(row)
	if !q.Require(row != nil, 404, "Inbox message unavailable") || !access.details {
		return row
	}
	decoded, err := decode([]byte(text(row["metadata"])))
	if !q.Check(err) {
		return nil
	}
	metadata := object(decoded)
	if row["projectId"] != nil {
		metadata["projectId"] = row["projectId"]
		metadata["projectName"] = row["projectName"]
	}
	row["metadata"] = metadata
	return row
}

func (access inboxAccess) lockProject(q *Queries, project *string) bool {
	if project == nil {
		return q.Require(access.personal, 404, "Inbox destination unavailable")
	}
	row := q.One("select p.id"+inboxProjects+" and p.id=$3 for share of p,m", access.user, access.projects, *project)
	return q.Require(row != nil, 404, "Inbox destination unavailable")
}

func (a *API) sendInboxMessage(ctx context.Context, access inboxAccess, input inboxMessageInput) (any, error) {
	if err := validateInboxImages(input.Images); err != nil {
		return nil, err
	}
	access.images = access.images || len(input.Images) > 0
	result, err := a.Store.transaction(ctx, func(q *Queries) any { return access.send(q, input) })
	var pgError *pgconn.PgError
	if errors.As(err, &pgError) {
		switch pgError.Code {
		case "22003", "22P05", "54001": // JSONB numeric range, unsupported Unicode escape, stack depth.
			return nil, bad("Metadata contains a JSON value this service cannot store")
		}
	}
	return result, err
}

func (access inboxAccess) send(q *Queries, input inboxMessageInput) Object {
	if !access.lockProject(q, input.ProjectID) {
		return nil
	}
	legacyAgent, extendedAgent := input.agent.columns()
	row := q.One(`insert into orka.inbox_messages (id,request_id,author_id,project_id,title,body,author_label,metadata,source_agent,source_agent_identity,source_agent_from_connection)
		values ($1,$2,$3,$4,$5,$6,nullif($7,''),$8::json,nullif($9,''),nullif($10,''),$11) on conflict (author_id,request_id) do nothing returning id`,
		newID(), input.ID, access.user, input.ProjectID, input.Title, input.Body, input.Author, string(input.Metadata), legacyAgent, extendedAgent, input.agent.fromConnection)
	created := row != nil
	const conflict = "This inbox request ID was already used for a different message"
	if !created && q.Err() == nil {
		// Retries keep the original provenance, even if the retry uses another transport.
		row = q.One(`select id from orka.inbox_messages where author_id=$1 and request_id=$2
			and project_id is not distinct from $3 and title=$4 and body=$5
			and author_label is not distinct from nullif($6,'') and metadata::jsonb=$7::jsonb`,
			access.user, input.ID, input.ProjectID, input.Title, input.Body, input.Author, string(input.Metadata))
		q.Require(row != nil, http.StatusConflict, conflict)
	}
	id := text(row["id"])
	if q.Err() != nil || !inboxImageMessage.save(q, id, created, input.Images, conflict) {
		return nil
	}
	return access.message(q, id)
}

func (access inboxAccess) update(q *Queries, input inboxActionInput) Object {
	row := access.message(q, input.ID)
	if q.Err() != nil {
		return nil
	}
	if !access.lockProject(q, inboxMessageProject(row)) {
		return nil
	}
	changed := q.Exec(`update orka.inbox_messages
		set status=case $3 when 'claim' then 'claimed' when 'release' then 'open' else 'done' end,
		claimed_by=case $3 when 'release' then null else $4::uuid end,
		revision=revision+1
		where id=$1 and revision=$2
		and (($3='claim' and status='open') or ($3 in ('release','complete') and status='claimed' and claimed_by=$4
			and (assigned_agent_id is null or ($5='' and $6) or assigned_agent_id=nullif($5,'')::uuid)))`,
		input.ID, input.ExpectedRevision, input.Action, access.user, access.connectionID, access.agentAssignment)
	if !q.Require(changed == 1, 409, "This handoff changed. Refresh the inbox and try again.") {
		return nil
	}
	return access.message(q, input.ID)
}
