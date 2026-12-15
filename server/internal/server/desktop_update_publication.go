package server

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"slices"
	"strconv"
	"time"
)

const (
	desktopUpdatePublicFeedURL = "https://raw.githubusercontent.com/" + desktopUpdateRepository + "/desktop-updates/macos.json"
	desktopUpdateActionsURL    = "https://api.github.com/repos/" + desktopUpdateRepository + "/actions"
	desktopUpdateDispatchURL   = desktopUpdateActionsURL + "/workflows/desktop-updates.yml/dispatches"
	desktopUpdateWorkflowRuns  = desktopUpdateActionsURL + "/workflows/desktop-updates.yml/runs?branch=main&event=workflow_dispatch&per_page=30"
)

func latestDesktopApproval(q *Queries) Object {
	return q.One(`select r.version, r.sha256, p.state, p.run_id from orka.desktop_update_releases r
		left join orka.desktop_update_publications p using (version)
		where r.status = 'public' order by string_to_array(r.version, '.')::int[] desc limit 1`)
}

func currentDesktopPublicFeed(q *Queries, key ed25519.PublicKey) Object {
	return q.One(`select version, sha256 from orka.desktop_update_public_feed
		where key_sha256 = $1 and expires_at > now() and observed_at > now() - interval '2 minutes'`, bytesHash(key))
}

func matchingDesktopFeed(release, feed Object) bool {
	return text(release["version"]) != "" && release["version"] == feed["version"] && release["sha256"] == feed["sha256"]
}

func (a *API) desktopPublication(q *Queries) Object {
	approved, feed := latestDesktopApproval(q), currentDesktopPublicFeed(q, a.Settings.desktopUpdateKey)
	enabled := a.Settings.desktopUpdateActionsToken != ""
	state := "idle"
	switch {
	case matchingDesktopFeed(approved, feed):
		state = "live"
	case !enabled || approved != nil && (approved["state"] == nil || approved["state"] == "live"):
		state = "unavailable"
	case approved != nil:
		state = text(approved["state"])
		if state == "dispatching" {
			state = "publishing"
		}
	}
	var runURL any
	if id := number(approved["run_id"]); id > 0 {
		runURL = "https://github.com/" + desktopUpdateRepository + "/actions/runs/" + strconv.FormatInt(id, 10)
	}
	return Object{
		"state": state, "approvedVersion": approved["version"], "liveVersion": feed["version"],
		"runUrl": runURL, "canRetry": state == "failed" && enabled, "automationEnabled": enabled,
	}
}

func (a *API) retryDesktopPublication(q *Queries) string {
	approved := latestDesktopApproval(q)
	if !q.Require(a.Settings.desktopUpdateActionsToken != "" && approved["state"] == "failed" &&
		!matchingDesktopFeed(approved, currentDesktopPublicFeed(q, a.Settings.desktopUpdateKey)),
		http.StatusConflict, "Only a failed public publication can be retried.") {
		return ""
	}
	version := text(approved["version"])
	if !q.Require(q.Exec(`update orka.desktop_update_publications set state = 'queued', attempt = null, started_at = null,
		run_id = null, completed_at = null where version = $1 and state = 'failed'`, version) == 1,
		http.StatusConflict, "The publication changed. Refresh the page and try again.") {
		return ""
	}
	return version
}

type desktopPublicPolicy struct {
	Schema         int             `json:"schema"`
	Sequence       int64           `json:"sequence"`
	Expires        int64           `json:"expires"`
	Release        *desktopRelease `json:"release"`
	Withdrawn      []string        `json:"withdrawn"`
	MinimumVersion string          `json:"minimumVersion"`
	payloadSHA256  string
}

func verifyDesktopPublicFeed(raw []byte, key ed25519.PublicKey, now time.Time) (desktopPublicPolicy, error) {
	invalid := errors.New("invalid signed desktop public feed")
	var envelope desktopUpdateManifest
	var policy desktopPublicPolicy
	if !decodeStrictJSON(raw, &envelope) {
		return policy, invalid
	}
	payload := envelope.verifiedPayload(key)
	if payload == nil || !decodeStrictJSON(payload, &policy) || policy.Schema != 1 ||
		policy.Sequence <= 0 || policy.Expires <= now.Unix() || policy.Expires > now.Add(48*time.Hour+5*time.Minute).Unix() ||
		!desktopUpdateVersion.MatchString(policy.MinimumVersion) || policy.Withdrawn == nil {
		return policy, invalid
	}
	for _, version := range policy.Withdrawn {
		if !desktopUpdateVersion.MatchString(version) {
			return policy, invalid
		}
	}
	if policy.Release != nil {
		if !policy.Release.valid() {
			return policy, invalid
		}
		if slices.Contains(policy.Withdrawn, policy.Release.Version) || newerDesktopVersion(policy.MinimumVersion, policy.Release.Version) {
			policy.Release = nil
		}
	}
	policy.payloadSHA256 = bytesHash(payload)
	return policy, nil
}

type desktopPublicationWorker struct {
	store  *Store
	client *http.Client
	key    ed25519.PublicKey
	token  string
}

func (worker desktopPublicationWorker) run(ctx context.Context) {
	ticker := time.NewTicker(20 * time.Second)
	defer ticker.Stop()
	for {
		if err := worker.tick(ctx); err != nil && ctx.Err() == nil {
			log.Print("desktop_update_publication_pending")
		}
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}

func (worker desktopPublicationWorker) request(ctx context.Context, method, url string, body []byte, github bool) ([]byte, int, error) {
	request, err := http.NewRequestWithContext(ctx, method, url, bytes.NewReader(body))
	if err != nil {
		return nil, 0, err
	}
	if github {
		request.Header.Set("Authorization", "Bearer "+worker.token)
		request.Header.Set("Accept", "application/vnd.github+json")
		request.Header.Set("X-GitHub-Api-Version", "2026-03-10")
	}
	if body != nil {
		request.Header.Set("Content-Type", "application/json")
	}
	response, err := worker.client.Do(request)
	if err != nil {
		return nil, 0, err
	}
	defer response.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(response.Body, 1<<20))
	status := response.StatusCode
	if github && status == http.StatusForbidden && (response.Header.Get("Retry-After") != "" ||
		response.Header.Get("X-RateLimit-Remaining") == "0" || bytes.Contains(bytes.ToLower(raw), []byte("rate limit"))) {
		status = http.StatusTooManyRequests
	}
	return raw, status, err
}

func (worker desktopPublicationWorker) refreshFeed(ctx context.Context) error {
	raw, status, err := worker.request(ctx, http.MethodGet, desktopUpdatePublicFeedURL, nil, false)
	if err != nil {
		return err
	}
	if status != http.StatusOK {
		return fmt.Errorf("desktop public feed returned %d", status)
	}
	observedAt := time.Now()
	policy, err := verifyDesktopPublicFeed(raw, worker.key, observedAt)
	if err != nil {
		return err
	}
	_, err = worker.store.read(ctx, func(q *Queries) any {
		observeDesktopPublicFeed(q, worker.key, policy, observedAt)
		return nil
	})
	return err
}

func observeDesktopPublicFeed(q *Queries, key ed25519.PublicKey, policy desktopPublicPolicy, observedAt time.Time) {
	var version, digest any
	if policy.Release != nil {
		version, digest = policy.Release.Version, policy.Release.SHA256
	}
	q.Exec(`insert into orka.desktop_update_public_feed as feed
		(key_sha256, sequence, policy_sha256, version, sha256, expires_at, observed_at)
		values ($1, $2, $3, $4, $5, $6, $7) on conflict (key_sha256) do update set
		sequence = excluded.sequence, policy_sha256 = excluded.policy_sha256, version = excluded.version,
		sha256 = excluded.sha256, expires_at = excluded.expires_at, observed_at = excluded.observed_at
		where feed.sequence < excluded.sequence or
			(feed.sequence = excluded.sequence and feed.policy_sha256 = excluded.policy_sha256
			 and feed.observed_at < excluded.observed_at)`,
		bytesHash(key), policy.Sequence, policy.payloadSHA256, version, digest, time.Unix(policy.Expires, 0), observedAt)
}

func (worker desktopPublicationWorker) tick(ctx context.Context) error {
	feedErr := worker.refreshFeed(ctx)
	if worker.token == "" {
		return feedErr
	}
	row, err := worker.store.transaction(ctx, func(q *Queries) any {
		q.One("select revision from orka.desktop_update_control where singleton for update")
		feed := currentDesktopPublicFeed(q, worker.key)
		active := q.One(`select p.*, r.sha256 from orka.desktop_update_publications p join orka.desktop_update_releases r using (version)
			where p.state in ('dispatching', 'publishing') order by p.started_at limit 1`)
		if active != nil {
			if matchingDesktopFeed(active, feed) {
				q.Exec("update orka.desktop_update_publications set state = 'live' where version = $1", active["version"])
				return Object(nil)
			}
			return active
		}
		approved := latestDesktopApproval(q)
		if matchingDesktopFeed(approved, feed) {
			q.Exec("update orka.desktop_update_publications set state = 'live' where version = $1 and state <> 'live'", approved["version"])
			return Object(nil)
		}
		if approved["state"] != "queued" {
			return Object(nil)
		}
		claimed := q.One(`update orka.desktop_update_publications set state = 'dispatching', attempt = $2, started_at = now()
			where version = $1 and state = 'queued' returning *, true as send`, approved["version"], newID())
		return claimed
	})
	if err != nil {
		return errors.Join(feedErr, err)
	}
	job := row.(Object)
	if job == nil {
		return feedErr
	}
	if flag(job["send"]) {
		return errors.Join(feedErr, worker.dispatch(ctx, job))
	}
	return errors.Join(feedErr, worker.reconcile(ctx, job))
}

func (worker desktopPublicationWorker) dispatch(ctx context.Context, job Object) error {
	raw, status, err := worker.request(ctx, http.MethodPost, desktopUpdateDispatchURL, jsonBytes(Object{
		"ref": "main", "inputs": Object{
			"operation": "promote", "version": job["version"], "publication_attempt": job["attempt"],
		},
	}), true)
	if err != nil {
		return err
	}
	if status == http.StatusOK {
		var result struct {
			RunID int64 `json:"workflow_run_id"`
		}
		if json.Unmarshal(raw, &result) == nil && result.RunID > 0 {
			return worker.updateJob(ctx, job, "publishing", result.RunID)
		}
	}
	switch {
	case permanentDesktopUpdateProviderFailure(status):
		return worker.updateJob(ctx, job, "failed", 0)
	case status == http.StatusOK || status == http.StatusNoContent:
		// A run accepted without a usable receipt is reconciled by its unique attempt.
		return nil
	default:
		return fmt.Errorf("desktop update dispatch returned %d", status)
	}
}

func permanentDesktopUpdateProviderFailure(status int) bool {
	switch status {
	case http.StatusBadRequest, http.StatusUnauthorized, http.StatusForbidden, http.StatusNotFound,
		http.StatusGone, http.StatusUnprocessableEntity:
		return true
	default:
		return false
	}
}

func terminalDesktopUpdateLookup(status int, startedAt string, now time.Time) bool {
	if !permanentDesktopUpdateProviderFailure(status) {
		return false
	}
	if status == http.StatusNotFound {
		started, err := time.Parse(time.RFC3339Nano, startedAt)
		return err == nil && now.Sub(started) > 3*time.Minute
	}
	return true
}

type desktopWorkflowRun struct {
	ID             int64              `json:"id"`
	Title          string             `json:"display_title"`
	Event          string             `json:"event"`
	Branch         string             `json:"head_branch"`
	Path           string             `json:"path"`
	Status         string             `json:"status"`
	Conclusion     string             `json:"conclusion"`
	Repository     struct{ ID int64 } `json:"repository"`
	HeadRepository struct{ ID int64 } `json:"head_repository"`
}

func (run desktopWorkflowRun) matches(job Object) bool {
	return run.ID > 0 && run.Repository.ID == desktopUpdateRepositoryID && run.HeadRepository.ID == desktopUpdateRepositoryID &&
		run.Branch == "main" && run.Event == "workflow_dispatch" && run.Path == desktopUpdateWorkflow &&
		run.Title == "macOS update · promote "+text(job["version"])+" · "+text(job["attempt"])
}

func (worker desktopPublicationWorker) reconcile(ctx context.Context, job Object) error {
	id := number(job["run_id"])
	if id == 0 {
		return worker.findDispatch(ctx, job)
	}
	raw, status, err := worker.request(ctx, http.MethodGet, desktopUpdateActionsURL+"/runs/"+strconv.FormatInt(id, 10), nil, true)
	if err != nil {
		return err
	}
	if status != http.StatusOK {
		if terminalDesktopUpdateLookup(status, text(job["started_at"]), time.Now()) {
			return worker.updateJob(ctx, job, "failed", id)
		}
		return fmt.Errorf("desktop update run returned %d", status)
	}
	var run desktopWorkflowRun
	if err := json.Unmarshal(raw, &run); err != nil {
		return err
	}
	if run.ID != id || !run.matches(job) {
		return worker.updateJob(ctx, job, "failed", 0)
	}
	if run.Status != "completed" {
		return nil
	}
	if run.Conclusion != "success" {
		return worker.updateJob(ctx, job, "failed", id)
	}
	_, err = worker.store.read(ctx, func(q *Queries) any {
		q.Exec(`update orka.desktop_update_publications
			set completed_at = coalesce(completed_at, now()),
				state = case when completed_at < now() - interval '5 minutes' then 'failed' else state end
			where version = $1 and attempt = $2 and state = 'publishing'`, job["version"], job["attempt"])
		return nil
	})
	return err
}

func (worker desktopPublicationWorker) findDispatch(ctx context.Context, job Object) error {
	raw, status, err := worker.request(ctx, http.MethodGet, desktopUpdateWorkflowRuns, nil, true)
	if err != nil {
		return err
	}
	if status != http.StatusOK {
		if terminalDesktopUpdateLookup(status, text(job["started_at"]), time.Now()) {
			return worker.updateJob(ctx, job, "failed", 0)
		}
		return fmt.Errorf("desktop update workflow runs returned %d", status)
	}
	var result struct {
		Runs []desktopWorkflowRun `json:"workflow_runs"`
	}
	if err := json.Unmarshal(raw, &result); err != nil {
		return err
	}
	for _, run := range result.Runs {
		if run.matches(job) {
			return worker.updateJob(ctx, job, "publishing", run.ID)
		}
	}
	if started, err := time.Parse(time.RFC3339Nano, text(job["started_at"])); err == nil && time.Since(started) > 3*time.Minute {
		return worker.updateJob(ctx, job, "failed", 0)
	}
	return nil
}

func (worker desktopPublicationWorker) updateJob(ctx context.Context, job Object, state string, runID int64) error {
	_, err := worker.store.read(ctx, func(q *Queries) any {
		q.Exec(`update orka.desktop_update_publications set state = $3, run_id = nullif($4::bigint, 0)
			where version = $1 and attempt = $2 and state = $5`, job["version"], job["attempt"], state, runID, job["state"])
		return nil
	})
	return err
}
