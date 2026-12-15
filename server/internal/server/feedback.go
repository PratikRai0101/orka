package server

import (
	"context"
	"log"
	"net/http"
	"strings"
)

const feedbackTool = "get-feedback"
const feedbackPath = "/v2/feedback"
const feedbackClientHeader = "X-Orka-Feedback-Client"
const feedbackPageSize = 40

const productFeedbackPath = "/v2/feedback/admin"

func localFeedbackClient(r *http.Request) string {
	values := r.Header.Values(feedbackClientHeader)
	if len(values) == 1 && includes([]string{"claude", "codex", "pi", "opencode", "antigravity"}, values[0]) {
		return values[0]
	}
	return "unknown"
}

func (a *API) submitFeedback(ctx context.Context, user, client string, input any) (any, error) {
	if !a.Settings.dashboardBridgeEnabled() {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Product feedback is available on Orka Cloud."}
	}
	defer log.Printf("mcp_call %s", jsonBytes(Object{
		"user": user, "team": "", "tool": feedbackTool, "client": client, "ownerIds": []string{},
	}))

	if text(field(input, "category")) == "" || field(input, "projectId") != nil {
		return nil, bad("Feedback now goes to Orka administrators. Refresh the tool, choose a category, and omit projectId.")
	}
	parsed, err := ValidateContract("mcp:"+feedbackTool, input)
	if err != nil {
		return nil, bad("Invalid feedback arguments. Check the tool schema.")
	}
	fields := object(parsed)
	body, note := text(fields["text"]), text(fields["context"])
	tool, category := text(fields["tool"]), text(fields["category"])
	if strings.ContainsRune(body, 0) || strings.ContainsRune(note, 0) || strings.ContainsRune(tool, 0) {
		return nil, bad("Invalid feedback text, tool, or context.")
	}
	request := text(fields["requestId"])
	return a.Store.transaction(ctx, func(q *Queries) any {
		report := q.One(`insert into orka.product_feedback (id,user_id,request_id,client,category,tool,text,context)
			values ($1,$2,nullif($3,'')::uuid,$4,$5,nullif($6,''),$7,nullif($8,''))
			on conflict (user_id,request_id) do nothing returning id`, newID(), user, request, client, category, tool, body, note)
		if report == nil {
			report = q.One(`select id,category,tool,text,context from orka.product_feedback
				where user_id=$1 and request_id=$2`, user, request)
			if !q.Require(report != nil && category == text(report["category"]) && tool == text(report["tool"]) &&
				body == text(report["text"]) && note == text(report["context"]),
				http.StatusConflict, "This request ID belongs to different feedback.") {
				return nil
			}
		}
		return Object{"message": "Feedback sent to Orka administrators.", "feedbackId": report["id"]}
	})
}

func (a *API) productFeedbackAdmin(w http.ResponseWriter, r *http.Request) (any, error) {
	if !fromDashboard(r) || !includes([]string{http.MethodGet, http.MethodPost}, r.Method) {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	user, email, err := a.verifiedAccount(r)
	if err != nil {
		return nil, err
	}
	if !validUUID(user) {
		return nil, bad("Invalid account.")
	}
	if r.Method == http.MethodGet {
		cursor, status := r.URL.Query().Get("cursor"), r.URL.Query().Get("status")
		if (cursor != "" && !validUUID(cursor)) || !includes([]string{"", "new", "reviewed"}, status) {
			return nil, bad("Invalid feedback filter.")
		}
		return a.Store.transaction(r.Context(), func(q *Queries) any {
			lockDashboardAccessForRead(q)
			if !requireFeedbackAdmin(q, email) {
				return nil
			}
			return listProductFeedback(q, cursor, status == "reviewed")
		})
	}
	raw, err := readBytes(w, r, 1024)
	if err != nil {
		return nil, err
	}
	var input struct {
		ID       string `json:"id"`
		Reviewed *bool  `json:"reviewed"`
	}
	if !decodeStrictJSON(raw, &input) || !validUUID(input.ID) || input.Reviewed == nil {
		return nil, bad("Invalid feedback review.")
	}
	return a.Store.transaction(r.Context(), func(q *Queries) any {
		lockDashboardAccessForRead(q)
		if !requireFeedbackAdmin(q, email) {
			return nil
		}
		report := q.One(`update orka.product_feedback
			set reviewed_at=case when $2 then coalesce(reviewed_at, clock_timestamp()) end,
			    reviewed_by=case when $2 then coalesce(reviewed_by, $3::uuid) end
			where id=$1 returning id, reviewed_at as "reviewedAt"`, input.ID, *input.Reviewed, user)
		q.Require(report != nil, http.StatusNotFound, "Feedback report was not found.")
		return report
	})
}

func requireFeedbackAdmin(q *Queries, email string) bool {
	return q.Require(dashboardPermissionsForEmail(q, email).Manage.allows(dashboardManage),
		http.StatusForbidden, "Product feedback is restricted to Orka administrators.")
}

func listProductFeedback(q *Queries, cursor string, reviewed bool) Object {
	rows := q.Rows(`select f.id,f.user_id as "userId",coalesce(p.display_name,'Orka member') as "userName",
			f.client,f.category,f.tool,f.text,f.context,f.created_at as "createdAt",f.reviewed_at as "reviewedAt"
		from orka.product_feedback f left join orka.profiles p on p.user_id=f.user_id
		where (f.reviewed_at is not null)=$2 and ($1='' or (f.created_at,f.id) < (
			select previous.created_at,previous.id from orka.product_feedback previous where previous.id=nullif($1,'')::uuid
		))
		order by f.created_at desc,f.id desc limit $3`, cursor, reviewed, feedbackPageSize+1)
	var next any
	if len(rows) > feedbackPageSize {
		rows = rows[:feedbackPageSize]
		next = rows[len(rows)-1]["id"]
	}
	return Object{"items": rows, "nextCursor": next}
}

// Historical project submissions retain their original audience.
func (s *Store) dashboardFeedback(ctx context.Context, user, cursor string) (any, error) {
	if cursor != "" && !validUUID(cursor) {
		return nil, bad("Invalid feedback cursor")
	}
	return s.read(ctx, func(q *Queries) any {
		rows := q.Rows(`with visible_projects as (
			select p.id,p.name from orka.projects p join orka.members m on m.project_id=p.id and m.user_id=$1
			where p.archived_at is null and p.deleted_at is null
		)
		select f.id,f.project_id as "projectId",p.name as "projectName",f.user_id as "userId",
			coalesce(u.display_name,'Orka member') as "userName",f.client,f.text,f.context,f.created_at as "createdAt"
		from orka.feedback f join visible_projects p on p.id=f.project_id
		left join orka.profiles u on u.user_id=f.user_id
		where $2='' or (f.created_at,f.id) < (
			select previous.created_at,previous.id from orka.feedback previous
			join visible_projects on visible_projects.id=previous.project_id where previous.id=nullif($2,'')::uuid
		)
		order by f.created_at desc,f.id desc limit $3`, user, cursor, feedbackPageSize+1)
		var next any
		if len(rows) > feedbackPageSize {
			rows = rows[:feedbackPageSize]
			next = rows[len(rows)-1]["id"]
		}
		return Object{"items": rows, "nextCursor": next}
	})
}
