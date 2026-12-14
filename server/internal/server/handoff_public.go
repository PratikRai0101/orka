package server

import (
	"context"
	"errors"
	"mime"
	"net/http"
	"strconv"
	"time"
)

const (
	handoffPublicPath   = handoffsPath + "/public"
	handoffDownloadPath = handoffPublicPath + "/download"
	handoffViewPath     = handoffsPath + "/view"
	handoffViewDownload = handoffViewPath + "/download"
)

func handoffURL(origin, token string) string {
	return origin + "/handoff/" + token
}

type handoffPublic struct {
	ID string `json:"-"`
	handoffTimes
	handoffPayload
	Markdown                 string `json:"handoffMarkdown"`
	ContinuationInstructions string `json:"continuationInstructions,omitempty"`
}

func (s *Store) resolveHandoff(ctx context.Context, token string) (handoffPublic, string, error) {
	return s.readHandoff(ctx, `token_hash=$1 and project_id is null`, bytesHash([]byte(token)))
}

func (s *Store) resolveAccountHandoff(ctx context.Context, id, user string) (handoffPublic, string, error) {
	return s.readHandoff(ctx, `id=$1 and ((project_id is null and created_by=$2) or exists (
		select 1 from orka.projects p join orka.members m on m.project_id=p.id
		where p.id=h.project_id and m.user_id=$2 and p.archived_at is null and p.deleted_at is null))`, id, user)
}

func (s *Store) readHandoff(ctx context.Context, access string, args ...any) (handoffPublic, string, error) {
	var result handoffPublic
	var creator string
	_, err := s.transaction(ctx, func(q *Queries) any {
		// Hold the row through verification so a concurrent revocation cannot
		// remove the file or a retry rotate the token while it is being read.
		row := q.One(`select id,created_by,created_at,expires_at,payload_hash,payload_bytes from orka.handoffs h
			where revoked_at is null and expires_at>clock_timestamp() and `+access+` for share`, args...)
		if !q.Require(row != nil, http.StatusNotFound, "Handoff unavailable") {
			return nil
		}
		result.ID, creator = text(row["id"]), text(row["created_by"])
		data, err := s.handoffBlobs.read(result.ID, text(row["payload_hash"]))
		if !q.Check(err) {
			return nil
		}
		if int64(len(data)) != number(row["payload_bytes"]) || !decodeStrictJSON(data, &result.handoffPayload) {
			q.Check(errors.New("invalid stored handoff payload"))
			return nil
		}
		// Collapse on read so stored handoffs benefit and the stored payload,
		// and with it request ID retries, stays exactly what the sender sent.
		result.Memories = uniqueHandoffMemories(result.Memories)
		result.handoffTimes = handoffTimes{CreatedAt: text(row["created_at"]), ExpiresAt: text(row["expires_at"])}
		return nil
	})
	return result, creator, err
}

func (a *API) handoffPublicRequest(w http.ResponseWriter, r *http.Request) (any, bool, error) {
	if !fromDashboard(r) || r.Method != http.MethodGet {
		return nil, false, handoffUnavailable()
	}
	token := r.URL.Query().Get("token")
	if !validDigest(token) {
		return nil, false, handoffUnavailable()
	}
	return a.handoffView(w, r, token, r.URL.Path == handoffDownloadPath, func() (handoffPublic, string, error) {
		return a.Store.resolveHandoff(r.Context(), token)
	})
}

func (a *API) handoffAccountRequest(w http.ResponseWriter, r *http.Request, user string) (any, bool, error) {
	id := r.URL.Query().Get("id")
	if !validUUID(id) {
		return nil, false, handoffUnavailable()
	}
	return a.handoffView(w, r, id, r.URL.Path == handoffViewDownload, func() (handoffPublic, string, error) {
		return a.Store.resolveAccountHandoff(r.Context(), id, user)
	})
}

func (a *API) handoffView(w http.ResponseWriter, r *http.Request, key string, download bool, resolve func() (handoffPublic, string, error)) (any, bool, error) {
	query := r.URL.Query()
	format := query.Get("format")
	if download && format != "md" && format != "zip" {
		return nil, false, bad("Invalid handoff download format")
	}
	handoff, creator, err := resolve()
	if err != nil {
		return nil, false, err
	}
	pageURL := handoffURL(a.Settings.DashboardURL, key)
	if !download {
		if query.Get("view") == "prompt" {
			result := Object{
				"title": handoff.Title, "source": handoff.Source, "expiresAt": handoff.ExpiresAt,
				"memoryCount":   len(handoff.Memories),
				"handoffPrompt": handoffPrompt(handoff.handoffPayload, pageURL, handoffMemoryPaths(handoff.Memories)),
			}
			if len(handoff.Skills) > 0 {
				result["skillCount"] = len(handoff.Skills)
			}
			return result, false, nil
		}
		// Keep the existing response available to Dashboards deployed before the prompt view.
		handoff.Skills = nil
		handoff.ContinuationInstructions = handoffInstructions(handoff.Source)
		handoff.Markdown = handoffMarkdown(handoff.handoffPayload, handoff.handoffTimes)
		return handoff, false, nil
	}
	var body []byte
	contentType := "text/markdown; charset=utf-8"
	if format == "zip" {
		contentType = "application/zip"
		body, err = handoffZIP(handoff.handoffPayload, handoff.handoffTimes, pageURL)
		if err != nil {
			return nil, false, err
		}
	} else {
		body = []byte(handoffPrompt(handoff.handoffPayload, pageURL, handoffMemoryPaths(handoff.Memories)))
	}
	filename := artifactFilename(handoff.Title, "handoff") + "." + format
	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Content-Disposition", mime.FormatMediaType("attachment", map[string]string{"filename": filename}))
	w.Header().Set("Content-Length", strconv.Itoa(len(body)))
	w.Header().Set("X-Orka-Handoff-Prompt", "1")
	if written, err := w.Write(body); err == nil && written == len(body) {
		// Attribute the download only to the creator's existing pseudonym.
		a.analytics.trackUsage(sourceAPI, creator, "", time.Now(), usageSignal{event: handoffDownloaded})
	}
	return nil, true, nil
}
