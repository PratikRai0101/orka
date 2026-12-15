package server

import (
	"context"
	"log"
)

const (
	handoffPayloadLimit      = 3_500_000
	handoffCleanupBatch      = 100
	handoffCleanupMaxBatches = 10
)

type handoffMemory struct {
	handoffMemoryInfo
	Content string `json:"content"`
}

type handoffMemoryInfo struct {
	Slug  string `json:"slug"`
	Title string `json:"title"`
	Scope string `json:"scope"`
}

type handoffSkill struct {
	Slug  string             `json:"slug"`
	Title string             `json:"title"`
	Files []handoffSkillFile `json:"files"`
}

type handoffSkillFile struct {
	Path    string `json:"path"`
	Content string `json:"content"`
}

type handoffTool struct {
	Name      string `json:"name"`
	Input     string `json:"input"`
	Output    string `json:"output"`
	IsError   bool   `json:"isError"`
	Truncated bool   `json:"truncated"`
}

type handoffTurn struct {
	Role  string        `json:"role"`
	Text  string        `json:"text"`
	Tools []handoffTool `json:"tools,omitempty"`
}

type handoffPayload struct {
	ProjectID        string          `json:"-"`
	Title            string          `json:"title"`
	Source           string          `json:"source"`
	HandoffNote      string          `json:"handoffNote"`
	IncludeToolCalls bool            `json:"includeToolCalls"`
	Memories         []handoffMemory `json:"memories"`
	Turns            []handoffTurn   `json:"turns"`
	Skills           []handoffSkill  `json:"skills,omitempty"`
}

func (p handoffPayload) toolCallCount() int {
	if !p.IncludeToolCalls {
		return 0
	}
	count := 0
	for _, turn := range p.Turns {
		count += len(turn.Tools)
	}
	return count
}

type handoffTimes struct {
	CreatedAt string `json:"createdAt"`
	ExpiresAt string `json:"expiresAt"`
}

type handoffCleanupCursor struct{ expiresAt, id string }

func (s *Store) cleanupHandoffs(ctx context.Context, after handoffCleanupCursor) handoffCleanupCursor {
	s.cleanupPendingHandoffWrites(ctx)
	for range handoffCleanupMaxBatches {
		if ctx.Err() != nil {
			break
		}
		var next handoffCleanupCursor
		_, err := s.transaction(ctx, func(q *Queries) any {
			// Select expires_at as text to retain the database's full precision.
			query := `select id,payload_hash,expires_at::text as cursor_expires_at from orka.handoffs
				where blobs_cleaned_at is null and (expires_at<=now() or revoked_at is not null)`
			args := []any{handoffCleanupBatch}
			if after.id != "" {
				query += ` and (expires_at,id) > ($2::text::timestamptz,$3)`
				args = append(args, after.expiresAt, after.id)
			}
			rows := q.Rows(query+` order by expires_at,id limit $1 for update skip locked`, args...)
			for _, row := range rows {
				if q.Err() != nil || ctx.Err() != nil {
					break
				}
				s.cleanHandoffBlob(q, text(row["id"]), text(row["payload_hash"]))
			}
			if len(rows) == handoffCleanupBatch {
				last := rows[len(rows)-1]
				next = handoffCleanupCursor{text(last["cursor_expires_at"]), text(last["id"])}
			}
			return nil
		})
		if err != nil {
			if ctx.Err() == nil {
				log.Print("handoff_cleanup_pending")
			}
			break
		}
		if next.id == "" {
			return handoffCleanupCursor{}
		}
		after = next
	}
	// Resume here next tick if this sweep hit the batch cap.
	return after
}

// The caller holds the row lock. A missing blob also counts as cleaned, so a
// retry can finish marking the audit row after an interrupted cleanup.
func (s *Store) cleanHandoffBlob(q *Queries, id, hash string) {
	if err := s.handoffBlobs.remove(id, hash); err != nil {
		log.Print("handoff_blob_cleanup_pending")
		return
	}
	q.Exec("update orka.handoffs set blobs_cleaned_at=now() where id=$1 and blobs_cleaned_at is null", id)
}

// A process can stop between writing the file and committing its handoff.
// Current writers lock their reservation and are skipped until they settle.
func (s *Store) cleanupPendingHandoffWrites(ctx context.Context) {
	_, err := s.transaction(ctx, func(q *Queries) any {
		rows := q.Rows(`select id,payload_hash from orka.handoff_blob_writes where cleanup_after<=now()
			order by cleanup_after,id limit $1 for update skip locked`, handoffCleanupBatch)
		for _, row := range rows {
			if q.Err() != nil || ctx.Err() != nil {
				break
			}
			s.cleanPendingHandoffWrite(q, text(row["id"]), text(row["payload_hash"]))
		}
		return nil
	})
	if err != nil && ctx.Err() == nil {
		log.Print("handoff_cleanup_pending")
	}
}

func (s *Store) cleanPendingHandoffWrite(q *Queries, id, hash string) {
	// Preserve existing content even if a generated UUID collides with a handoff.
	if q.One("select 1 from orka.handoffs where id=$1", id) == nil && q.Err() == nil {
		if err := s.handoffBlobs.remove(id, hash); err != nil {
			q.Exec("update orka.handoff_blob_writes set cleanup_after=now()+interval '1 minute' where id=$1", id)
			log.Print("handoff_blob_cleanup_pending")
			return
		}
	}
	q.Exec("delete from orka.handoff_blob_writes where id=$1", id)
}
