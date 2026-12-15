package server

import (
	"context"
	"log"
	"net/http"
	"strings"
	"time"
	"unicode/utf8"
)

const (
	handoffsPath            = "/v2/handoffs"
	handoffBodyLimit        = 3_600_000
	handoffMemoryLimit      = 512 * 1024
	handoffSkillFileLimit   = 1_000_000
	handoffToolInputLimit   = 4096
	handoffToolOutputLimit  = 8192
	handoffTruncationMargin = 128
	handoffActiveLimit      = 100
	handoffHourlyLimit      = 30
	handoffCreated          = "handoff_created"
	handoffRevoked          = "handoff_revoked"
	handoffDownloaded       = "handoff_downloaded"
)

var handoffCreateShape = map[string]Field{
	"requestId": uuidField(), "title": strField(1, 240), "source": enumField("claude", "codex", "pi", "opencode", "antigravity"),
	"projectId":   optional(uuidField()),
	"handoffNote": optional(strField(0, 500)), "includeToolCalls": boolField(),
	"memories": listField(Field{Kind: "object", Shape: map[string]Field{
		"slug": strField(1, 0), "title": strField(1, 0), "scope": enumField("local", "shared"), "content": strField(0, 0),
	}}, 0, 50),
	"skills": optional(listField(Field{Kind: "object", Shape: map[string]Field{
		"slug": strField(1, 80), "title": strField(1, 240),
		"files": listField(Field{Kind: "object", Shape: map[string]Field{
			"path": strField(1, 0), "content": strField(0, 0),
		}}, 1, 200),
	}}, 0, 50)),
	"turns": listField(Field{Kind: "object", Shape: map[string]Field{
		"role": enumField("user", "assistant"), "text": strField(0, 0),
		"tools": optional(listField(Field{Kind: "object", Shape: map[string]Field{
			"name": strField(1, 0), "input": strField(0, 0), "output": strField(0, 0),
			"isError": boolField(), "truncated": boolField(),
		}}, 0, 0)),
	}}, 1, 0),
}

func handoffUnavailable() *HTTPError {
	return &HTTPError{Status: http.StatusNotFound, Message: "Handoff unavailable"}
}

// Parse before touching storage. Re-encoding the checked snapshot normalizes
// key order, the optional note and tool arrays for retries and public reads.
func parseHandoffCreate(raw []byte) (string, handoffPayload, []byte, error) {
	var p handoffPayload
	if !utf8.Valid(raw) {
		return "", p, nil, bad("Invalid request")
	}
	decoded, err := decode(raw)
	if err != nil {
		return "", p, nil, err
	}
	input, err := parseObject(decoded, handoffCreateShape)
	if err != nil {
		return "", p, nil, err
	}
	p.Title, p.Source = strings.TrimSpace(text(input["title"])), text(input["source"])
	p.ProjectID = strings.ToLower(text(input["projectId"]))
	p.HandoffNote = strings.TrimSpace(text(input["handoffNote"]))
	p.IncludeToolCalls = flag(input["includeToolCalls"])
	if p.Title == "" {
		return "", p, nil, bad("Invalid handoff title")
	}
	var invalid, secret bool
	checkNUL := func(value string) {
		invalid = invalid || strings.ContainsRune(value, 0)
	}
	check := func(value string) {
		checkNUL(value)
		secret = secret || handoffHasSecret(value)
	}
	check(text(input["title"]))
	check(strings.Join(strings.Fields(p.Title), " "))
	check(text(input["handoffNote"]))
	check(p.HandoffNote)
	memories := array(input["memories"])
	p.Memories = make([]handoffMemory, 0, len(memories))
	for _, value := range memories {
		m := object(value)
		memory := handoffMemory{
			handoffMemoryInfo: handoffMemoryInfo{Slug: text(m["slug"]), Title: text(m["title"]), Scope: text(m["scope"])},
			Content:           text(m["content"]),
		}
		if len(memory.Content) > handoffMemoryLimit || strings.TrimSpace(memory.Title) == "" || strings.TrimSpace(memory.Slug) == "" {
			return "", p, nil, bad("Invalid handoff memory")
		}
		check(memory.Slug)
		check(memory.Title)
		check(strings.Join(strings.Fields(memory.Title), " "))
		check(memory.Content)
		p.Memories = append(p.Memories, memory)
	}
	p.Skills, err = parseHandoffSkills(array(input["skills"]), check)
	if err != nil {
		return "", p, nil, err
	}
	turns := array(input["turns"])
	p.Turns = make([]handoffTurn, 0, len(turns))
	for _, value := range turns {
		v := object(value)
		turn := handoffTurn{Role: text(v["role"]), Text: text(v["text"])}
		check(turn.Text)
		for _, value := range array(v["tools"]) {
			t := object(value)
			tool := handoffTool{Name: text(t["name"]), Input: text(t["input"]), Output: text(t["output"]), IsError: flag(t["isError"]), Truncated: flag(t["truncated"])}
			margin := 0
			if tool.Truncated {
				margin = handoffTruncationMargin
			}
			if strings.TrimSpace(tool.Name) == "" || len(tool.Input) > handoffToolInputLimit+margin || len(tool.Output) > handoffToolOutputLimit+margin {
				return "", p, nil, bad("Invalid handoff tool call")
			}
			if !p.IncludeToolCalls {
				checkNUL(tool.Name)
				checkNUL(tool.Input)
				checkNUL(tool.Output)
				continue
			}
			check(tool.Name)
			check(strings.Join(strings.Fields(tool.Name), " "))
			check(tool.Input)
			check(tool.Output)
			turn.Tools = append(turn.Tools, tool)
		}
		p.Turns = append(p.Turns, turn)
	}
	if invalid {
		return "", p, nil, bad("Invalid request")
	}
	if secret {
		return "", p, nil, &HTTPError{Status: http.StatusUnprocessableEntity, Code: "HANDOFF_SECRET", Message: "This handoff still contains a recognized secret. Nothing was shared."}
	}
	encoded := jsonBytes(p)
	if len(encoded) > handoffPayloadLimit {
		return "", p, nil, &HTTPError{Status: http.StatusRequestEntityTooLarge, Message: "Handoff exceeds payload size limit"}
	}
	return text(input["requestId"]), p, encoded, nil
}

func parseHandoffSkills(values []any, check func(string)) ([]handoffSkill, error) {
	if len(values) == 0 {
		return nil, nil
	}
	directories := make(map[string]bool, len(values))
	skills := make([]handoffSkill, 0, len(values))
	for _, value := range values {
		item := object(value)
		skill := handoffSkill{Slug: text(item["slug"]), Title: text(item["title"])}
		if strings.TrimSpace(skill.Slug) == "" || strings.TrimSpace(skill.Title) == "" {
			return nil, bad("Invalid handoff skill")
		}
		directory := handoffSkillDirectory(directories, skill.Slug)
		check(directory)
		check(skill.Slug)
		check(skill.Title)
		check(strings.Join(strings.Fields(skill.Title), " "))
		files := array(item["files"])
		paths := make(map[string]bool, len(files))
		skill.Files = make([]handoffSkillFile, 0, len(files))
		hasEntry := false
		for _, value := range files {
			item := object(value)
			file := handoffSkillFile{Path: text(item["path"]), Content: text(item["content"])}
			archivePath := directory + "/" + file.Path
			if !addArtifactZIPPath(paths, archivePath) || isEnvPath(file.Path) || len(file.Content) > handoffSkillFileLimit {
				return nil, bad("Invalid handoff skill file")
			}
			check(file.Path)
			check(archivePath)
			check(file.Content)
			hasEntry = hasEntry || file.Path == "SKILL.md"
			skill.Files = append(skill.Files, file)
		}
		if !hasEntry {
			return nil, bad("Handoff skill is missing SKILL.md")
		}
		skills = append(skills, skill)
	}
	return skills, nil
}

func (s *Store) createHandoff(ctx context.Context, user, requestID string, p handoffPayload, payload []byte, origin string) (any, bool, error) {
	if err := ctx.Err(); err != nil {
		return nil, false, err
	}
	// Finish a validated submission even if the connection closes during
	// the disk write. The sender can recover the URL by retrying the request ID.
	writeCtx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
	defer cancel()
	hash := bytesHash(payload)
	id := newID()
	// Record the file identity durably before it can reach disk.
	if _, err := s.Pool.Exec(writeCtx, "insert into orka.handoff_blob_writes(id,payload_hash) values($1,$2)", id, hash); err != nil {
		return nil, false, err
	}
	created := false
	result, err := s.transaction(writeCtx, func(q *Queries) any {
		// Serialize quota decisions and retries for this creator across API processes.
		q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "handoff-create:"+strings.ToLower(user))
		// The delete locks the reservation until commit. Rollback makes it
		// visible to the sweeper even if this process never returns.
		if !q.Require(q.Exec("delete from orka.handoff_blob_writes where id=$1", id) == 1, 500, "Handoff write reservation expired") {
			return nil
		}
		if p.ProjectID != "" {
			member := q.One(`select p.id,`+knowledgeRoleColumn+` as knowledge_role from orka.projects p join orka.members m on m.project_id=p.id
				where p.id=$1 and m.user_id=$2 and p.archived_at is null and p.deleted_at is null for share of p,m`, p.ProjectID, user)
			// A project handoff publishes to the team, which a consumer only reads.
			if !q.Require(member != nil, http.StatusNotFound, "Project unavailable") ||
				!q.RequireCode(text(member["knowledge_role"]) != "consumer", http.StatusForbidden, knowledgeRoleConsumer, "Only contributors can share a handoff with the project.") {
				return nil
			}
		}
		token, err := randomToken(32)
		if !q.Check(err) {
			return nil
		}
		tokenHash := bytesHash([]byte(token))
		receipt := func(row Object) Object {
			if p.ProjectID != "" {
				return Object{"id": row["id"], "url": handoffURL(origin, text(row["id"])), "createdAt": row["created_at"], "expiresAt": row["expires_at"]}
			}
			return Object{"id": row["id"], "url": handoffURL(origin, token), "createdAt": row["created_at"], "expiresAt": row["expires_at"]}
		}
		previous := q.One("select id,payload_hash,project_id from orka.handoffs where created_by=$1 and request_id=$2", user, requestID)
		if previous != nil {
			if !q.Require(previous["payload_hash"] == hash && text(previous["project_id"]) == p.ProjectID, http.StatusConflict, "This request ID was already used for a different handoff") {
				return nil
			}
			// Tokens are never recoverable from the database. Send a fresh URL
			// on a retry and invalidate the old URL in the same update.
			row := q.One(`update orka.handoffs set token_hash=case when project_id is null then $2 else token_hash end
				where id=$1 and revoked_at is null and expires_at>clock_timestamp()
				returning id,created_at,expires_at`, previous["id"], tokenHash)
			if !q.Require(row != nil, http.StatusConflict, "This handoff is no longer active. Use a new request ID.") {
				return nil
			}
			return receipt(row)
		}
		quota := q.One(`select count(*) filter (where revoked_at is null and expires_at>statement_timestamp()) as active,
			count(*) filter (where created_at>statement_timestamp()-interval '1 hour') as recent
			from orka.handoffs where created_by=$1 and (created_at>statement_timestamp()-interval '1 hour' or expires_at>statement_timestamp())`, user)
		if !q.Require(number(quota["active"]) < handoffActiveLimit, http.StatusTooManyRequests, "You have 100 active handoffs. Revoke one before sharing another.") ||
			!q.Require(number(quota["recent"]) < handoffHourlyLimit, http.StatusTooManyRequests, "You reached the hourly limit for new handoffs. Try again later.") {
			return nil
		}
		row := q.One(`insert into orka.handoffs
			(id,created_by,request_id,token_hash,title,source,include_tool_calls,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,project_id,created_at,expires_at)
			values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,nullif($13::text,'')::uuid,statement_timestamp(),statement_timestamp()+interval '168 hours')
			returning id,created_at,expires_at`, id, user, requestID, tokenHash, p.Title, p.Source, p.IncludeToolCalls,
			len(p.Memories), len(p.Turns), p.toolCallCount(), hash, len(payload), p.ProjectID)
		if q.err != nil {
			return nil
		}
		if _, err := s.handoffBlobs.put(id, payload); !q.Check(err) {
			return nil
		}
		created = true
		q.productSignals = append(q.productSignals, committedSignal{user, handoffCreated})
		return receipt(row)
	})
	if err != nil {
		// A lost commit acknowledgement is ambiguous. A committed handoff
		// has consumed the reservation, so only remove files still pending.
		cleanup, stop := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
		defer stop()
		_, cleanupErr := s.transaction(cleanup, func(q *Queries) any {
			if row := q.One("select payload_hash from orka.handoff_blob_writes where id=$1 for update", id); row != nil {
				s.cleanPendingHandoffWrite(q, id, text(row["payload_hash"]))
			}
			return nil
		})
		if cleanupErr != nil {
			log.Print("handoff_cleanup_pending")
		}
	}
	return result, created && err == nil, err
}

func (s *Store) listHandoffs(ctx context.Context, user string) (any, error) {
	return s.read(ctx, func(q *Queries) any {
		items, _ := creatorHandoffPage(q, user, 0, nil)
		return Object{"items": items}
	})
}

type handoffListCursor struct {
	CreatedAt string `json:"createdAt"`
	ID        string `json:"id"`
}

const handoffCursorFilter = `($2::text is null or h.created_at < $2::text::timestamptz or (h.created_at = $2::text::timestamptz and h.id > $3::uuid))`

// The wire timestamps show milliseconds. Preserve PostgreSQL's full precision
// in the cursor so handoffs created within one millisecond remain pageable.
const handoffCursorColumn = `to_char(h.created_at at time zone 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') as cursor_at`

// A zero limit keeps the desktop's unpaginated management response. The
// cursor only marks a position within the caller's active handoffs.
func creatorHandoffPage(q *Queries, user string, limit int, after *handoffListCursor) ([]Object, *handoffListCursor) {
	var createdAt, id, fetchLimit any
	if after != nil {
		createdAt, id = after.CreatedAt, after.ID
	}
	if limit > 0 {
		fetchLimit = limit + 1
	}
	items := q.Rows(`select id,title,source,include_tool_calls as "includeToolCalls",memory_count as "memoryCount",
		message_count as "messageCount",tool_call_count as "toolCallCount",created_at as "createdAt",expires_at as "expiresAt",
		payload_bytes as "payloadBytes",`+handoffCursorColumn+`
		from orka.handoffs h where created_by=$1 and revoked_at is null and expires_at>now()
		and (project_id is null or exists (select 1 from orka.projects p join orka.members m on m.project_id=p.id
			where p.id=h.project_id and m.user_id=$1 and p.archived_at is null and p.deleted_at is null))
		and `+handoffCursorFilter+` order by created_at desc,id limit $4`, user, createdAt, id, fetchLimit)
	return handoffPage(items, limit)
}

func handoffPage(items []Object, limit int) ([]Object, *handoffListCursor) {
	var next *handoffListCursor
	if limit > 0 && len(items) > limit {
		items = items[:limit]
		last := items[limit-1]
		next = &handoffListCursor{CreatedAt: text(last["cursor_at"]), ID: text(last["id"])}
	}
	for _, item := range items {
		delete(item, "cursor_at")
	}
	return items, next
}

func (s *Store) revokeHandoff(ctx context.Context, user, id string) error {
	_, err := s.transaction(ctx, func(q *Queries) any {
		if !q.Require(q.Exec("update orka.handoffs set revoked_at=now() where id=$1 and created_by=$2 and revoked_at is null", id, user) != 0,
			http.StatusNotFound, "Handoff unavailable") {
			return nil
		}
		q.productSignals = append(q.productSignals, committedSignal{user, handoffRevoked})
		return nil
	})
	if err != nil {
		return err
	}
	// Commit revocation first: even if the disk is unavailable or the sender
	// disconnects, the token stays unusable and the sweeper can retry deletion.
	cleanup, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
	defer cancel()
	_, err = s.transaction(cleanup, func(q *Queries) any {
		row := q.One(`select payload_hash from orka.handoffs where id=$1 and revoked_at is not null and blobs_cleaned_at is null for update`, id)
		if row != nil {
			s.cleanHandoffBlob(q, id, text(row["payload_hash"]))
		}
		return nil
	})
	if err != nil {
		log.Print("handoff_cleanup_pending")
	}
	return nil
}

func (a *API) handoffSenderRequest(w http.ResponseWriter, r *http.Request, user string) (any, bool, error) {
	ctx, path := r.Context(), r.URL.Path
	switch {
	case path == handoffsPath && r.Method == http.MethodGet:
		result, err := a.Store.listHandoffs(ctx, user)
		return result, false, err
	case path == handoffsPath && r.Method == http.MethodPost:
		raw, err := readBytes(w, r, handoffBodyLimit)
		if err != nil {
			return nil, false, err
		}
		requestID, payload, canonical, err := parseHandoffCreate(raw)
		if err != nil {
			return nil, false, err
		}
		result, created, err := a.Store.createHandoff(ctx, user, requestID, payload, canonical, a.Settings.DashboardURL)
		if err == nil && created {
			w.WriteHeader(http.StatusCreated)
		}
		return result, false, err
	case path != handoffsPath && r.Method == http.MethodDelete:
		id := strings.TrimPrefix(path, handoffsPath+"/")
		if !validUUID(id) {
			return nil, false, bad("Invalid handoff ID")
		}
		if err := a.Store.revokeHandoff(ctx, user, id); err != nil {
			return nil, false, err
		}
		w.WriteHeader(http.StatusNoContent)
		return nil, true, nil
	default:
		return nil, false, handoffUnavailable()
	}
}
