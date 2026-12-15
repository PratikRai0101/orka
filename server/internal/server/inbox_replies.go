package server

import (
	"context"
	"net/http"
	"strings"
)

type inboxReplyInput struct {
	ID     string            `json:"id"`
	Body   string            `json:"body"`
	Images []inboxImageInput `json:"images"`
	agent  inboxAgentAttribution
}

const inboxReplyColumns = `r.id,r.message_id as "messageId",r.body,r.created_at as "createdAt",
	coalesce(author.display_name,'Orka member') as "authorName"`
const inboxReplyAuthor = " left join orka.profiles author on author.user_id=r.author_id"

func (access inboxAccess) replyColumns() string {
	columns := inboxReplyColumns + access.agentColumns("r")
	if access.images {
		columns += inboxImageReply.columns("r.id")
	}
	return columns
}

func (access inboxAccess) replies(q *Queries, messageID, cursor string) Object {
	at, id := inboxCursor(q, cursor)
	// The left join distinguishes a visible thread with no more replies from
	// an unavailable thread. Authorization and paging use the same snapshot.
	rows := q.Rows(`select `+access.replyColumns()+inboxCursorColumn("r.created_at")+`
		from orka.inbox_messages i left join lateral (
			select id,message_id,body,created_at,author_id,source_agent,source_agent_identity,source_agent_from_connection from orka.inbox_replies
			where message_id=i.id and ($5::timestamptz is null or (created_at,id)<($5,$6::uuid))
			order by created_at desc,id desc limit $7
		) r on true`+inboxReplyAuthor+`
		where i.id=$4 and `+inboxVisibility+` order by r.created_at desc,r.id desc`,
		access.user, access.projects, access.personal, messageID, at, id, inboxPageSize+1)
	if !q.Require(len(rows) != 0, 404, "Inbox message unavailable") {
		return nil
	}
	if rows[0]["id"] == nil {
		rows = rows[:0]
	}
	items, next := inboxPage(rows)
	for _, row := range items {
		omitEmptyInboxImages(row)
	}
	return Object{"items": items, "nextCursor": next}
}

func (a *API) replyToInboxMessage(ctx context.Context, access inboxAccess, messageID string, input inboxReplyInput) (any, error) {
	if !validUUID(input.ID) {
		return nil, bad("Choose a valid inbox reply request ID")
	}
	if !validInboxText(input.Body, inboxBodyLimit) {
		return nil, bad("Enter a reply up to 8,000 characters")
	}
	if err := validateInboxImages(input.Images); err != nil {
		return nil, err
	}
	access.images = access.images || len(input.Images) > 0
	input.ID = strings.ToLower(input.ID)
	return a.Store.transaction(ctx, func(q *Queries) any { return access.reply(q, messageID, input) })
}

func (access inboxAccess) reply(q *Queries, messageID string, input inboxReplyInput) Object {
	thread := q.One("select i.project_id from orka.inbox_messages i where i.id=$4 and "+inboxVisibility,
		access.user, access.projects, access.personal, messageID)
	if !q.Require(thread != nil, 404, "Inbox message unavailable") {
		return nil
	}
	var project *string
	if id := text(thread["project_id"]); id != "" {
		project = &id
	}
	if !access.lockProject(q, project) {
		return nil
	}

	legacyAgent, extendedAgent := input.agent.columns()
	saved := q.One(`with reply as (
		insert into orka.inbox_replies (id,message_id,request_id,author_id,body,source_agent,source_agent_identity,source_agent_from_connection)
		values ($2,$1,$3,$4,$5,nullif($6,''),nullif($7,''),$8) on conflict (author_id,request_id) do nothing returning id,created_at
	)
	update orka.inbox_messages i set reply_count=reply_count+1,
		last_reply_at=greatest(i.last_reply_at,i.created_at,reply.created_at)
	from reply where i.id=$1 returning reply.id`, messageID, newID(), input.ID, access.user, input.Body, legacyAgent, extendedAgent, input.agent.fromConnection)
	created := saved != nil
	const conflict = "This inbox reply request ID was already used for a different reply"
	if !created && q.Err() == nil {
		saved = q.One(`select id from orka.inbox_replies
			where author_id=$1 and request_id=$2 and message_id=$3 and body=$4`, access.user, input.ID, messageID, input.Body)
		q.Require(saved != nil, http.StatusConflict, conflict)
	}
	id := text(saved["id"])
	if q.Err() != nil || !inboxImageReply.save(q, id, created, input.Images, conflict) {
		return nil
	}
	reply := q.One("select "+access.replyColumns()+" from orka.inbox_replies r"+inboxReplyAuthor+" where r.id=$1", id)
	omitUnknownInboxSourceAgent(reply)
	omitEmptyInboxImages(reply)
	return reply
}
