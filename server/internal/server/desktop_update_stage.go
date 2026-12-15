package server

import (
	"context"
	"crypto/ed25519"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/coreos/go-oidc/v3/oidc"
)

const (
	desktopUpdateStagePath    = "/v2/desktop-updates/automation/stage"
	desktopUpdateAudience     = "orka-desktop-release-stage"
	desktopUpdateIssuer       = "https://token.actions.githubusercontent.com"
	desktopUpdateRepository   = "quaylabshq/orka"
	desktopUpdateRepositoryID = 1440041279
	desktopUpdateWorkflow     = ".github/workflows/desktop-updates.yml"
	desktopUpdateEnvironment  = "macos-update-publishing"
)

type desktopUpdateTransport struct {
	http.RoundTripper
}

func (transport desktopUpdateTransport) RoundTrip(request *http.Request) (*http.Response, error) {
	response, err := transport.RoundTripper.RoundTrip(request)
	if err != nil {
		return nil, err
	}
	response.Body = struct {
		io.Reader
		io.Closer
	}{io.LimitReader(response.Body, 2<<20), response.Body}
	return response, nil
}

func desktopUpdateHTTPClient() *http.Client {
	return &http.Client{
		Transport:     desktopUpdateTransport{http.DefaultTransport},
		Timeout:       10 * time.Second,
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
}

func desktopUpdateWorkflowVerifier() *oidc.IDTokenVerifier {
	ctx := oidc.ClientContext(context.Background(), desktopUpdateHTTPClient())
	keys := oidc.NewRemoteKeySet(ctx, desktopUpdateIssuer+"/.well-known/jwks")
	return oidc.NewVerifier(desktopUpdateIssuer, keys, &oidc.Config{
		ClientID: desktopUpdateAudience, SupportedSigningAlgs: []string{oidc.RS256},
	})
}

func authorizedDesktopUpdateWorkflow(ctx context.Context, verifier *oidc.IDTokenVerifier, header string) bool {
	raw, ok := strings.CutPrefix(header, "Bearer ")
	if !ok || raw == "" || len(raw) > 16_384 {
		return false
	}
	token, err := verifier.Verify(ctx, raw)
	if err != nil || len(token.Audience) != 1 {
		return false
	}
	var claims struct {
		Repository   string `json:"repository"`
		RepositoryID string `json:"repository_id"`
		WorkflowRef  string `json:"workflow_ref"`
		Environment  string `json:"environment"`
	}
	return token.Claims(&claims) == nil &&
		claims.Repository == desktopUpdateRepository && claims.RepositoryID == strconv.Itoa(desktopUpdateRepositoryID) &&
		claims.WorkflowRef == desktopUpdateRepository+"/"+desktopUpdateWorkflow+"@refs/heads/main" &&
		claims.Environment == desktopUpdateEnvironment
}

func (a *API) desktopUpdateStage(w http.ResponseWriter, r *http.Request) (any, error) {
	if a.Settings.Mode != "cloud" || len(a.Settings.desktopUpdateKey) != ed25519.PublicKeySize ||
		r.Method != http.MethodPost || a.desktopStageVerifier == nil {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	ctx, cancel := context.WithTimeout(r.Context(), 12*time.Second)
	defer cancel()
	if !authorizedDesktopUpdateWorkflow(ctx, a.desktopStageVerifier, r.Header.Get("Authorization")) {
		return nil, &HTTPError{Status: http.StatusUnauthorized, Message: "A trusted desktop publishing workflow is required."}
	}
	_ = http.NewResponseController(w).SetReadDeadline(time.Now().Add(10 * time.Second))
	defer http.NewResponseController(w).SetReadDeadline(time.Time{})
	raw, err := readBytes(w, r, 24_000)
	if err != nil {
		return nil, err
	}
	var manifest desktopUpdateManifest
	if !decodeStrictJSON(raw, &manifest) {
		return nil, bad("Use the signed manifest from the release workflow.")
	}
	release, err := manifest.verify(a.Settings.desktopUpdateKey)
	if err != nil {
		return nil, err
	}
	return a.stageDesktopUpdate(ctx, release, &manifest)
}

func (a *API) stageDesktopUpdate(ctx context.Context, release *desktopRelease, manifest *desktopUpdateManifest) (any, error) {
	return a.Store.transaction(ctx, func(q *Queries) any {
		control := q.One("select revision, current_version from orka.desktop_update_control where singleton for update")
		revision, version := number(control["revision"]), text(control["current_version"])
		if existing := desktopUpdateCurrent(q, release.Version); existing != nil {
			if !q.Require(text(existing["sha256"]) == release.SHA256, http.StatusConflict, "This version is already staged with a different archive digest.") {
				return nil
			}
			return Object{"version": release.Version, "status": existing["status"], "active": release.Version == version}
		}
		current := desktopUpdateCurrent(q, version)
		if !q.Require(current == nil || newerDesktopVersion(release.Version, version), http.StatusConflict, "Stage a version newer than the current release.") {
			return nil
		}
		status := text(current["status"])
		if current == nil || status == "paused" || status == "public" {
			version = release.Version
		}
		insertDesktopUpdateDraft(q, release, manifest, revision+1)
		recordDesktopUpdateAction(q, revision+1, version, release.Version, "stage", nil)
		return Object{"version": release.Version, "status": "draft", "active": release.Version == version}
	})
}
