package server

import (
	"crypto/ed25519"
	"encoding/base64"
	"errors"
	"net/http"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

const (
	desktopUpdatesPath      = "/v2/desktop-updates"
	desktopUpdatesAdminPath = "/v2/desktop-updates/admin"
	desktopUpdatePurpose    = "orka-desktop-rollout"
	desktopUpdateMaxTesters = 250
)

var (
	desktopUpdateVersion = regexp.MustCompile(`^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$`)
	desktopUpdateDigest  = regexp.MustCompile(`^[a-f0-9]{64}$`)
)

type desktopRelease struct {
	Version       string   `json:"version"`
	Notes         *string  `json:"notes"`
	URL           string   `json:"url"`
	SHA256        string   `json:"sha256"`
	Size          int64    `json:"size"`
	Architectures []string `json:"architectures"`
	MinimumMacOS  string   `json:"minimumMacOS"`
	DataEpoch     int64    `json:"dataEpoch"`
}

type desktopUpdateManifest struct {
	Payload   string `json:"payload"`
	Signature string `json:"signature"`
}

type desktopUpdateAction struct {
	Revision  *int64                 `json:"revision"`
	Action    string                 `json:"action"`
	Manifest  *desktopUpdateManifest `json:"manifest"`
	Allowlist *[]string              `json:"allowlist"`
	Version   string                 `json:"version"`
}

func desktopUpdatePublicKey(raw string) (ed25519.PublicKey, error) {
	key, err := base64.StdEncoding.Strict().DecodeString(raw)
	if err != nil || len(key) != ed25519.PublicKeySize || base64.StdEncoding.EncodeToString(key) != raw {
		return nil, errors.New("ORKA_DESKTOP_UPDATE_PUBLIC_KEY must be a base64-encoded raw Ed25519 public key")
	}
	return ed25519.PublicKey(key), nil
}

func (manifest desktopUpdateManifest) verifiedPayload(key ed25519.PublicKey) []byte {
	payload, payloadErr := base64.StdEncoding.Strict().DecodeString(manifest.Payload)
	signature, signatureErr := base64.StdEncoding.Strict().DecodeString(manifest.Signature)
	if payloadErr != nil || signatureErr != nil || len(payload) > 16_384 ||
		base64.StdEncoding.EncodeToString(payload) != manifest.Payload ||
		base64.StdEncoding.EncodeToString(signature) != manifest.Signature ||
		!ed25519.Verify(key, payload, signature) {
		return nil
	}
	return payload
}

func (manifest desktopUpdateManifest) verify(key ed25519.PublicKey) (*desktopRelease, error) {
	payload := manifest.verifiedPayload(key)
	if payload == nil {
		return nil, bad("The manifest signature is invalid. Use the signed manifest from the release workflow.")
	}
	var signed struct {
		Schema  int             `json:"schema"`
		Purpose string          `json:"purpose"`
		Release *desktopRelease `json:"release"`
	}
	if !decodeStrictJSON(payload, &signed) || signed.Schema != 1 || signed.Purpose != desktopUpdatePurpose || !signed.Release.valid() {
		return nil, bad("The signed manifest does not describe a supported Orka macOS release.")
	}
	return signed.Release, nil
}

func (r *desktopRelease) valid() bool {
	if r == nil || !desktopUpdateVersion.MatchString(r.Version) || !desktopUpdateVersion.MatchString(r.MinimumMacOS) ||
		!desktopUpdateDigest.MatchString(r.SHA256) || r.Notes == nil || len(*r.Notes) > 4_000 ||
		r.Size <= 0 || r.Size > 250_000_000 || r.DataEpoch <= 0 ||
		len(r.Architectures) != 2 || !includes(r.Architectures, "arm64") || !includes(r.Architectures, "x86_64") {
		return false
	}
	suffix := "/orka/releases/download/v" + r.Version + "/Orka-update.zip"
	return r.URL == "https://github.com/quaylabshq"+suffix || r.URL == "https://github.com/whysosaket"+suffix
}

func newerDesktopVersion(candidate, previous string) bool {
	candidateParts, previousParts := strings.Split(candidate, "."), strings.Split(previous, ".")
	for i, part := range candidateParts {
		next, _ := strconv.Atoi(part)
		prior, _ := strconv.Atoi(previousParts[i])
		if next != prior {
			return next > prior
		}
	}
	return false
}

func (a *API) desktopUpdateOffer(r *http.Request) (any, error) {
	if a.Settings.Mode != "cloud" || len(a.Settings.desktopUpdateKey) != ed25519.PublicKeySize || r.Method != http.MethodGet {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return nil, bad("The desktop update query is invalid.")
	}
	installed := query.Get("installedVersion")
	if query.Has("installedVersion") && (len(query["installedVersion"]) != 1 || !desktopUpdateVersion.MatchString(installed)) {
		return nil, bad("Use a macOS app version such as 0.3.15 for installedVersion.")
	}
	approvedOnly := query.Get("approved") == "1"
	email := ""
	if !approvedOnly && r.Header.Get("Authorization") != "" {
		_, verified, err := a.verifiedAccount(r)
		if err != nil {
			return nil, err
		}
		email = verified
	}
	return a.Store.read(r.Context(), func(q *Queries) any {
		row := q.One(`select r.version, r.manifest, r.status from orka.desktop_update_releases r
			where r.status = 'public'
			   or (r.status = 'early' and $1 <> '' and $1 = any(r.allowlist)
			       and r.version = (select current_version from orka.desktop_update_control where singleton))
			order by string_to_array(r.version, '.')::int[] desc limit 1`, email)
		version := text(row["version"])
		if row == nil || installed != "" && !newerDesktopVersion(version, installed) {
			return Object{"manifest": nil}
		}
		return Object{"manifest": row["manifest"], "audience": row["status"], "version": version}
	})
}

func (a *API) desktopUpdateAdmin(w http.ResponseWriter, r *http.Request) (any, error) {
	if a.Settings.Mode != "cloud" || len(a.Settings.desktopUpdateKey) != ed25519.PublicKeySize ||
		!fromDashboard(r) || !includes([]string{http.MethodGet, http.MethodPost}, r.Method) {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	user, email, err := a.verifiedAccount(r)
	if err != nil {
		return nil, err
	}
	if r.Method == http.MethodGet {
		return a.Store.transaction(r.Context(), func(q *Queries) any {
			lockDashboardAccessForRead(q)
			permission := dashboardPermissionsForEmail(q, email).Releases
			if !q.Require(permission.allows(dashboardView), http.StatusForbidden, "Desktop release administration is restricted.") {
				return nil
			}
			control := q.One("select revision, current_version from orka.desktop_update_control where singleton for share")
			return a.desktopUpdateAdminState(q, number(control["revision"]), text(control["current_version"]), r.URL.Query().Get("publication") == "1", permission.allows(dashboardManage))
		})
	}
	permissions, err := a.readDashboardPermissions(r.Context(), email)
	if err != nil {
		return nil, err
	}
	if !permissions.Releases.allows(dashboardManage) {
		return nil, &HTTPError{Status: http.StatusForbidden, Message: "Desktop release manage access is required."}
	}
	raw, err := readBytes(w, r, 80_000)
	if err != nil {
		return nil, err
	}
	var action desktopUpdateAction
	if !decodeStrictJSON(raw, &action) || action.Revision == nil || *action.Revision < 0 ||
		(action.Manifest != nil) != (action.Action == "stage") || (action.Allowlist != nil) != (action.Action == "allowlist") ||
		(action.Version != "") != (action.Action == "activate-draft") {
		return nil, bad("The release action is invalid. Refresh the page and try again.")
	}
	var release *desktopRelease
	var allowlist []string
	switch action.Action {
	case "stage":
		release, err = action.Manifest.verify(a.Settings.desktopUpdateKey)
	case "allowlist":
		allowlist, err = desktopUpdateAllowlist(*action.Allowlist)
	case "activate-draft":
		if !desktopUpdateVersion.MatchString(action.Version) {
			return nil, bad("Select a valid draft version.")
		}
	case "early", "pause", "public", "retry":
	default:
		return nil, bad("The release action is invalid. Refresh the page and try again.")
	}
	if err != nil {
		return nil, err
	}
	return a.Store.transaction(r.Context(), func(q *Queries) any {
		lockDashboardAccessForRead(q)
		if !q.Require(dashboardPermissionsForEmail(q, email).Releases.allows(dashboardManage), http.StatusForbidden, "Desktop release manage access is required.") {
			return nil
		}
		control := q.One("select revision, current_version from orka.desktop_update_control where singleton for update")
		revision, version := number(control["revision"]), text(control["current_version"])
		if !q.RequireCode(revision == *action.Revision, http.StatusConflict, "desktop_update_conflict", "The rollout changed. Refresh the page and try again.") {
			return nil
		}
		current := desktopUpdateCurrent(q, version)
		status := text(current["status"])
		auditVersion := version
		switch action.Action {
		case "stage":
			if !q.Require(current == nil || status == "paused" || status == "public", http.StatusConflict, "Pause the current release before staging a different version.") ||
				!q.Require(current == nil || newerDesktopVersion(release.Version, version), http.StatusConflict, "Stage a version newer than the current release.") ||
				!q.Require(desktopUpdateCurrent(q, release.Version) == nil, http.StatusConflict, "This version is already staged. Activate the existing draft.") {
				return nil
			}
			version = release.Version
			auditVersion = version
			insertDesktopUpdateDraft(q, release, action.Manifest, revision+1)
		case "activate-draft":
			draft := desktopUpdateCurrent(q, action.Version)
			if !q.Require(status != "early", http.StatusConflict, "Pause early access before activating another draft.") ||
				!q.Require(text(draft["status"]) == "draft" && (current == nil || newerDesktopVersion(action.Version, version)),
					http.StatusConflict, "Select a draft newer than the current release.") {
				return nil
			}
			version = action.Version
			auditVersion = version
			// Older API slots rank offers by staged revision. Activation sets that
			// precedence even when queued drafts arrived out of version order.
			q.Exec("update orka.desktop_update_releases set staged_revision = $2 where version = $1", version, revision+1)
		case "retry":
			auditVersion = a.retryDesktopPublication(q)
			if auditVersion == "" {
				return nil
			}
		default:
			if !applyDesktopUpdateAction(q, action.Action, status, version, stringsOf(current["allowlist"]), allowlist) {
				return a.desktopUpdateAdminState(q, revision, version, true, true)
			}
		}
		recordDesktopUpdateAction(q, revision+1, version, auditVersion, action.Action, user)
		return a.desktopUpdateAdminState(q, revision+1, version, true, true)
	})
}

func insertDesktopUpdateDraft(q *Queries, release *desktopRelease, manifest *desktopUpdateManifest, revision int64) {
	q.Exec(`insert into orka.desktop_update_releases(version, staged_revision, notes, sha256, manifest, status)
		values ($1, $2, $3, $4, $5, 'draft')`, release.Version, revision, *release.Notes, release.SHA256, manifest)
}

func recordDesktopUpdateAction(q *Queries, revision int64, currentVersion, auditVersion, action string, actor any) {
	q.Exec("update orka.desktop_update_control set revision = $1, current_version = $2 where singleton", revision, currentVersion)
	q.Exec("insert into orka.desktop_update_audit(revision, version, action, actor_id) values ($1, $2, $3, $4)", revision, auditVersion, action, actor)
}

func desktopUpdateAllowlist(input []string) ([]string, error) {
	if len(input) > desktopUpdateMaxTesters {
		return nil, bad("Enter up to 250 tester email addresses.")
	}
	addresses := make([]string, 0, len(input))
	for _, raw := range input {
		address, err := normalizeInvitationEmail(raw)
		if err != nil {
			return nil, bad("Enter a valid email address for each tester.")
		}
		addresses = append(addresses, address)
	}
	slices.Sort(addresses)
	return slices.Compact(addresses), nil
}

func applyDesktopUpdateAction(q *Queries, action, status, version string, existing, allowlist []string) bool {
	if !q.Require(status != "" && status != "public", http.StatusConflict, "Stage a new release to make another rollout change.") {
		return false
	}
	switch action {
	case "allowlist":
		if !q.Require(status != "early" || len(allowlist) > 0, http.StatusConflict, "Pause early access before removing the last tester.") ||
			slices.Equal(existing, allowlist) {
			return false
		}
		q.Exec("update orka.desktop_update_releases set allowlist = $1 where version = $2", allowlist, version)
	case "early":
		if !q.Require(len(existing) > 0, http.StatusConflict, "Add at least one tester before starting early access.") || status == "early" {
			return false
		}
		q.Exec("update orka.desktop_update_releases set status = 'early' where version = $1", version)
	case "pause":
		if status == "paused" {
			return false
		}
		q.Exec("update orka.desktop_update_releases set status = 'paused' where version = $1", version)
	case "public":
		q.Exec("update orka.desktop_update_releases set status = 'public' where version = $1", version)
		q.Exec("insert into orka.desktop_update_publications(version) values ($1)", version)
	}
	return true
}

func desktopUpdateCurrent(q *Queries, version string) Object {
	if version == "" {
		return nil
	}
	return q.One("select version, notes, sha256, status, to_json(allowlist) as allowlist from orka.desktop_update_releases where version = $1", version)
}

func (a *API) desktopUpdateAdminState(q *Queries, revision int64, version string, detailed, canManage bool) Object {
	state := Object{
		"revision": revision,
		"current":  desktopUpdateCurrent(q, version),
		"audit":    q.Rows("select action, version, at from orka.desktop_update_audit order by revision desc limit 30"),
	}
	drafts := q.Rows(`select version, notes, sha256 from orka.desktop_update_releases
		where status = 'draft' and ($1 = '' or string_to_array(version, '.')::int[] > string_to_array($1, '.')::int[])
		order by string_to_array(version, '.')::int[] desc limit 50`, version)
	if len(drafts) > 0 {
		state["drafts"] = drafts
	}
	if detailed {
		state["publication"] = a.desktopPublication(q)
		state["canManage"] = canManage
		if canManage {
			control := q.One("select to_json(recent_testers) as recent_testers from orka.desktop_update_control where singleton")
			state["recentTesters"] = stringsOf(control["recent_testers"])
		}
	}
	return state
}
