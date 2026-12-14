package server

import (
	"context"
	"errors"
	"io"
	"log"
	"net/http"
	"regexp"
	"runtime/debug"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/coreos/go-oidc/v3/oidc"
)

type Authenticate func(context.Context, string) (string, error)
type API struct {
	Store                *Store
	Settings             AuthSettings
	AuthURL              string
	Environment          map[string]string
	Authenticate         Authenticate
	Repositories         *GitHub
	healthKey            string
	analytics            *productAnalytics
	desktopStageVerifier *oidc.IDTokenVerifier
	cimdFetch            func(context.Context, string) ([]byte, error)
	selfHostedConsentKey []byte
	selfHostedSignIn     func(context.Context, string, string) (string, string, error)
	welcomes             sync.WaitGroup
	metrics              metricsCache

	// Blob link request limits, in separate windows so one can't fill another.
	blobLinkLimits     requestLimiter // link requests, per account and per address
	blobDownloadLimits requestLimiter // downloads through valid links, per account
	blobRefusalLimits  requestLimiter // refused links, per address
}

func NewAPI(store *Store, settings AuthSettings, authURL string) *API {
	a := &API{Store: store, Settings: settings, AuthURL: authURL, Environment: processEnv(), selfHostedConsentKey: randomBytes(32)}
	a.Authenticate = a.accountAuthenticate
	a.Repositories = &GitHub{Store: store}
	if settings.Mode == "cloud" && len(settings.desktopUpdateKey) > 0 {
		a.desktopStageVerifier = desktopUpdateWorkflowVerifier()
	}
	return a
}
func readBytes(w http.ResponseWriter, r *http.Request, limit int64) ([]byte, error) {
	// The HTTP server must receive the oversize notification from MaxBytesReader.
	if wrapped, ok := w.(interface{ Unwrap() http.ResponseWriter }); ok {
		w = wrapped.Unwrap()
	}
	data, err := io.ReadAll(http.MaxBytesReader(w, r.Body, limit))
	var oversized *http.MaxBytesError
	if errors.As(err, &oversized) {
		return nil, &HTTPError{Status: 413, Message: "Request exceeds size limit"}
	}
	return data, err
}
func readJSON(w http.ResponseWriter, r *http.Request) (any, error) {
	data, err := readBytes(w, r, 8000000)
	if err != nil {
		return nil, err
	}
	return decode(data)
}
func writeError(w http.ResponseWriter, err error) {
	writeRequestError(w, nil, err)
}
func writeRequestError(w http.ResponseWriter, r *http.Request, err error) {
	status, message, code := 500, "Service unavailable", ""
	body := Object{}
	var failure *HTTPError
	if errors.As(err, &failure) {
		status, code = failure.Status, failure.Code
		if status != 500 {
			message = failure.Message
			body = clone(failure.Detail)
		}
	}
	w.WriteHeader(status)
	body["error"] = message
	if code != "" {
		body["code"] = code
	}
	_, _ = w.Write(jsonBytes(body))
	if status == 500 {
		if r != nil {
			log.Printf("request_failed method=%s path=%s err=%v", r.Method, r.URL.Path, err)
		} else {
			log.Printf("request_failed err=%v", err)
		}
	}
}
func (a *API) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Referrer-Policy", "no-referrer")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'")
	defer func() {
		if p := recover(); p != nil {
			log.Printf("request_panic method=%s path=%s panic=%v\n%s", r.Method, r.URL.Path, p, debug.Stack())
			writeRequestError(w, r, errors.New("unexpected request failure"))
		}
	}()
	if path, ok := strings.CutPrefix(r.URL.Path, dashboardBridgePrefix); ok && (path == "" || strings.HasPrefix(path, "/")) {
		bridge := a.Settings.dashboardRequest(r, path)
		if bridge == nil {
			writeRequestError(w, r, &HTTPError{Status: 404, Message: "Not found"})
			return
		}
		r = bridge
	}
	result, handled, err := a.handle(w, r)
	if err != nil {
		writeRequestError(w, r, err)
		return
	}
	if !handled {
		_, _ = w.Write(jsonBytes(result))
	}
}
func (a *API) handle(w http.ResponseWriter, r *http.Request) (any, bool, error) {
	if a.Settings.teamCompactSessions {
		r = r.WithContext(teamCompactSessionContext(r.Context()))
	}
	path, method, s := r.URL.Path, r.Method, a.Store
	if strings.HasPrefix(r.Header.Get("Authorization"), "Bearer "+agentSeatKeyPrefix) &&
		path != hostedMCPPath && path != hostedMCPInternalPath {
		return nil, false, &HTTPError{Status: 401, Message: "Use this agent key with Hosted MCP"}
	}
	switch path {
	case hostedMCPInternalPath, hostedMCPInternalHealth:
		return a.hostedMCPInternal(w, r)
	case productFeedbackPath:
		result, err := a.productFeedbackAdmin(w, r)
		return result, false, err
	case dashboardAccessPath:
		result, err := a.dashboardAccess(w, r)
		return result, false, err
	case healthAdminPath:
		return a.healthAdmin(w, r)
	case metricsAdminPath:
		return a.metricsAdmin(w, r)
	case desktopUpdatesPath:
		result, err := a.desktopUpdateOffer(r)
		return result, false, err
	case desktopUpdatesAdminPath:
		result, err := a.desktopUpdateAdmin(w, r)
		return result, false, err
	case desktopUpdateStagePath:
		result, err := a.desktopUpdateStage(w, r)
		return result, false, err
	case handoffPublicPath, handoffDownloadPath:
		return a.handoffPublicRequest(w, r)
	}
	if strings.HasPrefix(path, "/mcp/source/") && method == http.MethodGet {
		return nil, true, a.connectorSource(w, r)
	}
	if hostedMCPPathMatch(path) && a.Settings.hostedMCP != nil {
		return a.hostedMCPRequest(w, r)
	}
	if isMCPPath(path) || strings.HasPrefix(path, "/v2/plugin/connection") {
		w.WriteHeader(http.StatusGone)
		return Object{"error": "desktop_required", "error_description": "Open Orka desktop and reconnect the Orka plugin. The desktop account is the only connector login."}, false, nil
	}
	if path == "/v2/instance" && method == http.MethodGet {
		auth := Object{"password": a.Settings.Password, "github": a.Settings.GitHub, "magicLink": a.Settings.MagicLink, "profileRedirect": true, "emailCode": a.Settings.MagicLink}
		instance := Object{"version": 1, "onboarding": 1, "invites": Object{"email": a.invitationEmailAvailable(), "pending": 1, "knowledgeRoles": 1}, "profile": Object{"version": 2, "jobRole": true, "avatarUpload": true, "conditionalSave": 1, "agents": true, "company": true}, "mode": a.Settings.Mode, "repositories": Object{"github": choose(a.Repositories.Settings.Enabled, 1, 0)}, "auth": auth}
		instance["desktopConnector"] = 1
		instance["inbox"] = 1
		// A desktop heartbeats for sync requests only when it sees this.
		instance["syncHeartbeat"] = 1
		// Only me items live in this server's database in every edition.
		instance["privateCloud"] = 1
		instance["privateCloudBulk"] = 1
		instance[oneSpaceCapability] = 1
		instance["cloudSessionPreferences"] = 1
		// Pushes and Only me saves with ?intake=1 answer with receipts, and
		// heartbeats with ?intake=1 deliver them. Every edition serves them.
		instance[intakeCapability] = 1
		instance[intakeQueueCapability] = 1
		instance[skillMergeCapability] = 1
		instance[connectionRevertCapability] = 1
		instance[itemCaptureCapability] = 1
		instance[automaticItemCaptureCapability] = 1
		if a.Settings.dashboardBridgeEnabled() {
			instance["feedback"] = 1
			instance["productFeedback"] = 1
		}
		if a.Settings.teamCompactSessions {
			instance["teamCompactSessions"] = 1
		}
		if a.Settings.hostedMCP != nil {
			origin, err := canonicalOrigin(a.Settings.PublicURL)
			if err != nil {
				return nil, false, err
			}
			instance["hostedMcp"] = 1
			instance["agentSeats"] = 1
			server := Object{"url": a.Settings.hostedMCP.serverURL(origin + hostedMCPPath), "cliLogin": a.cliLoginEnabled()}
			// Clients show a thencee command only for the package the sync tool's command runs.
			if pkg := a.offeredThenceePackage(); pkg != "" {
				server["thenceePackage"] = pkg
			}
			instance["hostedMcpServer"] = server
		}
		if a.cliLoginEnabled() {
			instance["cliLogin"] = 1
		}
		if a.usageAnalyticsEnabled() {
			instance["desktopUsageAnalytics"] = 1
			instance["desktopUsageEventSet"] = 3
			if fromDashboard(r) {
				instance["dashboardUsageAnalytics"] = 1
				instance["dashboardUsageEventSet"] = 3
			}
		}
		if a.Settings.blobLinkKey != nil {
			instance["blobLinks"] = 1
		}
		if a.Settings.dashboardBridgeEnabled() {
			instance["artifactLibrary"] = 1
			instance["artifactDownloads"] = 1
			instance["browserHandoffs"] = 1
			instance["browserHandoffProjects"] = 1
			instance["browserHandoffSkills"] = 1
		}
		if a.browserJoinAvailable() {
			instance["browserJoin"] = 1
		}
		if a.Settings.DashboardURL != "" {
			auth["browserOrigin"] = a.Settings.DashboardURL
			if fromDashboard(r) {
				auth["browserBridge"] = true
			}
		}
		return instance, false, nil
	}
	if path == "/integrations/github/webhook" && method == http.MethodPost {
		raw, err := readBytes(w, r, 1_000_000)
		if err != nil {
			return nil, false, err
		}
		result, err := a.Repositories.Webhook(r.Context(), raw, r.Header.Get("X-Hub-Signature-256"), r.Header.Get("X-GitHub-Delivery"), r.Header.Get("X-GitHub-Event"))
		return result, false, err
	}
	if path == "/auth/hooks/send-email" && method == http.MethodPost && a.Settings.EmailProvider == "resend" {
		data, err := readBytes(w, r, 64000)
		if err != nil {
			return nil, false, err
		}
		return Object{}, false, a.emailHook(r.Context(), data, r.Header)
	}
	if path == "/email-template" && method == http.MethodGet {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		body := desktopEmailHTML("{{ .ConfirmationURL }}", "{{ .Token }}")
		_, err := io.WriteString(w, body.document())
		return nil, true, err
	}
	if path == "/health" {
		result, err := s.read(r.Context(), func(q *Queries) any { q.One("select 1"); return Object{"ok": true, "version": 2} })
		return result, false, err
	}
	if strings.HasPrefix(path, "/join/") && a.Settings.PublicURL != "" {
		return nil, true, a.invitePage(w, r)
	}
	if path == "/v2/invites/preview" {
		result, err := a.previewInvite(w, r)
		return result, false, err
	}
	if path == cliLoginPath {
		result, err := a.cliLogin(w, r)
		return result, false, err
	}
	if strings.HasPrefix(path, blobSignedPrefix) {
		return nil, true, a.signedBlob(w, r)
	}
	if path == "/auth/confirm" && a.AuthURL != "" {
		if method == http.MethodGet && a.Settings.DashboardURL != "" {
			http.Redirect(w, r, a.Settings.DashboardURL+r.URL.RequestURI(), http.StatusTemporaryRedirect)
			return nil, true, nil
		}
		return nil, true, a.confirmEmail(w, r)
	}
	if strings.HasPrefix(path, "/auth/") && a.AuthURL != "" {
		return nil, true, a.proxyAuth(w, r, r.URL, method)
	}
	if path == artifactPublicPath {
		if !fromDashboard(r) || method != http.MethodGet {
			return nil, false, artifactUnavailable()
		}
		result, err := s.publicArtifact(r.Context(), r.URL.Query().Get("token"))
		return result, false, err
	}
	if ((path == artifactsPath || path == artifactDetailPath || path == artifactDownloadPath) && !fromDashboard(r)) ||
		(path == artifactLinksPath && !a.Settings.dashboardBridgeEnabled()) {
		return nil, false, artifactUnavailable()
	}
	if path == lifecyclePath && method == http.MethodPost && a.usageAnalyticsEnabled() {
		return nil, true, a.captureLifecycle(w, r)
	}
	if path == desktopUsagePath || path == connectorUsagePath {
		if method != http.MethodPost || !a.usageAnalyticsEnabled() || fromDashboard(r) {
			return nil, false, &HTTPError{Status: 404, Message: "Not found"}
		}
		return nil, true, a.captureDesktopUsage(w, r)
	}
	if path == dashboardUsagePath {
		if method != http.MethodPost || !a.usageAnalyticsEnabled() || !fromDashboard(r) {
			return nil, false, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
		}
		return nil, true, a.captureUsage(w, r, sourceDashboard, "", dashboardUsageSignals)
	}
	if path == feedbackPath && (method != http.MethodGet || !fromDashboard(r)) {
		return nil, false, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	handoffSender := path == handoffsPath || strings.HasPrefix(path, handoffsPath+"/")
	handoffAccount := path == handoffViewPath || path == handoffViewDownload
	if handoffAccount && (!fromDashboard(r) || method != http.MethodGet) {
		return nil, false, handoffUnavailable()
	}
	if handoffSender && !a.Settings.dashboardBridgeEnabled() {
		return nil, false, handoffUnavailable()
	}
	authorization := r.Header.Get("Authorization")
	if !strings.HasPrefix(authorization, "Bearer ") || len(authorization) == 7 {
		return nil, false, &HTTPError{Status: 401, Message: "Sign in required"}
	}
	token := strings.TrimPrefix(authorization, "Bearer ")
	var cli *cliGrant
	var user string
	var err error
	if strings.HasPrefix(token, cliCredentialPrefix) {
		// A thencee CLI credential never reaches the account sign-in service.
		if cli, err = a.cliAuthenticate(r.Context(), token, true); err == nil {
			err = cli.allowedRoute(method, path)
		}
		if err != nil {
			return nil, false, err
		}
		user = cli.user
		r = r.WithContext(context.WithValue(r.Context(), cliGrantKey{}, cli))
	} else if user, err = a.Authenticate(r.Context(), token); err != nil {
		return nil, false, err
	}
	if !validUUID(user) {
		return nil, false, bad("Invalid request")
	}
	if path == cliCredentialPath {
		result, err := a.cliCredentialRoute(r, cli)
		return result, false, err
	}
	if path == cliHandoffPath {
		result, err := a.cliHandoff(w, r, cli)
		if body, ok := result.([]byte); err == nil && ok {
			_, _ = w.Write(body)
			return nil, true, nil
		}
		return result, false, err
	}
	if path == blobLinksPath {
		result, err := a.blobLinks(w, r, user)
		return result, false, err
	}
	if path == feedbackPath {
		result, err := s.dashboardFeedback(r.Context(), user, r.URL.Query().Get("cursor"))
		return result, false, err
	}
	if messageID, imageID, ok := inboxImageRouteID(path); ok {
		return nil, true, a.serveInboxImage(w, r, user, messageID, imageID)
	}
	if _, _, ok := inboxRouteID(path); ok {
		return a.inboxRoute(w, r, path, user)
	}
	if path == agentSeatsPath {
		result, err := a.agentSeatRoute(w, r, user)
		return result, false, err
	}
	if path == hostedMCPAuthorizationPath || path == hostedMCPConnectionsPath {
		return a.hostedMCPDashboard(w, r, user, path)
	}
	if strings.HasPrefix(path, "/v2/cloud/") {
		return a.privateCloudRoute(w, r, user, path)
	}
	if (path == syncHeartbeatPath || path == syncReportPath) && method == http.MethodPost {
		return a.syncRoute(w, r, user, path)
	}
	if path == syncReceiptsPath && method == http.MethodGet {
		result, err := a.syncReceipts(r, user)
		return result, false, err
	}
	if path == connectionRevertPath {
		result, err := a.connectionRevertRoute(w, r, user)
		return result, false, err
	}
	if handoffAccount {
		return a.handoffAccountRequest(w, r, user)
	}
	if handoffSender {
		return a.handoffSenderRequest(w, r, user)
	}
	if path == artifactDownloadPath {
		written, err := s.serveArtifactDownload(w, r, user)
		if written {
			a.analytics.trackUsage(sourceDashboard, user, "", time.Now(), usageSignal{event: artifactDownloaded})
		}
		return nil, true, err
	}
	if path == artifactsPath || path == artifactDetailPath || path == artifactLinksPath {
		result, err := a.artifactRequest(w, r, user)
		return result, false, err
	}
	if path == deletedResourcesPath || path == restoreResourcePath || path == eraseResourcePath {
		result, err := a.resourceRetentionRoute(w, r, user)
		return result, false, err
	}
	var parsed any
	parsedBody := false
	body := func() (any, error) {
		if !parsedBody {
			var err error
			parsed, err = readJSON(w, r)
			if err != nil {
				return nil, err
			}
			parsedBody = true
		}
		return parsed, nil
	}
	scoped := []string{"/v2/sync/push", "/v2/sharing/selected", "/v2/sharing/selected/reconcile", "/v2/sessions/resolve", "/v2/sessions/copy", "/v2/presence", "/v2/governance/action", "/v2/projects/action", "/v2/projects/sources", "/v2/projects/sources/remove", "/v2/invites", "/v2/invites/revoke", "/v2/github/action"}
	project := r.URL.Query().Get("projectId")
	if strings.HasPrefix(path, "/v2/blobs/") {
		parts := strings.Split(path, "/")
		if len(parts) > 3 {
			project = parts[3]
		}
	}
	if method == http.MethodPost && includes(scoped, path) {
		v, e := body()
		if e != nil {
			return nil, false, e
		}
		project = text(field(v, "projectId"))
		if project == "" {
			project = text(field(field(v, "input"), "projectId"))
		}
	}
	if project != "" && r.Header.Get("X-Orka-Governance") != "1" {
		if !validUUID(project) {
			return nil, false, bad("Invalid request")
		}
		_, err = s.read(r.Context(), func(q *Queries) any {
			row := q.One("select 1 from orka.projects p join orka.members m on m.project_id=p.id where p.id=$1 and m.user_id=$2 and p.governed and p.archived_at is null", project, user)
			q.Require(row == nil, 409, "Update Orka to use this project's resource permissions")
			return nil
		})
		if err != nil {
			return nil, false, err
		}
	}
	read := func(fn func(*Queries) any) (any, bool, error) {
		result, err := s.read(r.Context(), fn)
		return result, false, err
	}
	tx := func(fn func(*Queries) any) (any, bool, error) {
		result, err := s.transaction(r.Context(), fn)
		return result, false, err
	}
	parse := func(shape map[string]Field) (Object, error) {
		v, err := body()
		if err != nil {
			return nil, err
		}
		return parseObject(v, shape)
	}
	contract := func(name string) (Object, error) {
		v, err := body()
		if err != nil {
			return nil, err
		}
		parsed, err := ValidateContract(name, v)
		return object(parsed), err
	}
	switch {
	case path == "/v2/connector/tools" && method == http.MethodGet:
		return Object{"tools": a.availableConnectorTools()}, false, nil
	case path == "/v2/connector/tools" && method == http.MethodPost:
		input, err := parse(map[string]Field{"name": strField(1, 80), "arguments": {Kind: "any"}})
		if err != nil {
			return nil, false, err
		}
		result, err := a.connectorTool(r, user, text(input["name"]), input["arguments"])
		return result, false, err

	case path == "/v2/github/action" && method == http.MethodPost:
		raw, err := body()
		if err != nil {
			return nil, false, err
		}
		result, err := a.Repositories.Action(r.Context(), user, raw)
		return result, false, err
	case path == "/v2/profile" && method == http.MethodGet:
		return read(func(q *Queries) any { return s.getProfile(q, user) })
	case path == "/v2/profile" && method == http.MethodPut:
		raw, err := body()
		if err != nil {
			return nil, false, err
		}
		input, err := parseProfile(raw)
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.putProfile(q, user, input) })
	case path == "/v2/projects/capabilities" && method == http.MethodGet:
		return read(func(q *Queries) any {
			capabilities := Object{"lifecycle": 1, "softDelete": 1, "projectTombstones": 1, "projectRestoreWindowDays": projectRestoreWindowDays(q), "governance": 1, "sources": 1, "sourcesRemoval": 1, "sourceRemoteKey": 1, "rename": 1, "rolePolicies": 1, "policyOperations": 1, "deviceHardware": 1, "privateDeviceNames": 1, "selectedSharing": 1, "selectedSessionReconcile": 1, "resourceDeletion": 1, "sessionLatestOnly": 1, "sessionUploadReconcile": 1, "piSessions": 1, "openCodeSessions": 1, "antigravitySessions": 1, "assistantSources": 1, "memoryDecisionPush": 1, "memoryHold": 1, "knowledgeRoles": 1}
			capabilities["sourcesMerge"] = 1
			capabilities["resourceRestoreWindowDays"] = resourceRetentionDays(q)
			if a.analytics != nil {
				capabilities["desktopAnalytics"] = 1
			}
			if a.Repositories.Settings.Enabled {
				capabilities["sourceRepositoryRecovery"] = 1
			}
			if a.Settings.teamCompactSessions {
				capabilities["teamCompactSessions"] = 1
				capabilities["sessionFiles"] = 1
			}
			capabilities[oneSpaceCapability] = 1
			capabilities[intakeCapability] = 1
			capabilities[intakeQueueCapability] = 1
			capabilities[skillMergeCapability] = 1
			capabilities[itemCaptureCapability] = 1
			capabilities[automaticItemCaptureCapability] = 1
			// Advice to desktops. Validation accepts these plans either way.
			if a.Settings.assistantPlans {
				capabilities["assistantPlans"] = 1
			}
			return capabilities
		})
	case path == "/v2/projects/sources/merge" && method == http.MethodPost:
		input, err := contract("mergeProjectSource")
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.mergeProjectSource(q, user, input) })
	case path == "/v2/projects/sources/remove" && method == http.MethodPost:
		input, err := contract("removeProjectSource")
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.removeSource(q, user, input) })
	case path == "/v2/projects/sources" && method == http.MethodPost:
		input, err := contract("addProjectSources")
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.addSources(q, user, input) })
	case path == "/v2/governance/action" && method == http.MethodPost:
		v, err := parse(map[string]Field{"action": strField(0, 0), "input": {Kind: "any"}})
		if err != nil {
			return nil, false, err
		}
		input := object(v["input"])
		if !validUUID(text(input["projectId"])) {
			return nil, false, bad("Invalid request")
		}
		if cli != nil {
			if write, allowed := cliGovernanceActions[text(v["action"])]; !allowed {
				return nil, false, &HTTPError{Status: 403, Code: "cli_route_unavailable", Message: "thencee can't use this request."}
			} else if write && !cli.write {
				return nil, false, cliNotGranted("This thencee sign-in is read-only.")
			}
		}
		result, err := s.governanceAction(r.Context(), user, text(v["action"]), input)
		if err != nil && v["action"] == "submit" {
			s.recordRefusal(r.Context(), user, changeUpload(object(input["change"]), false), err)
		}
		return result, false, err
	case path == "/v2/projects/action" && method == http.MethodPost:
		raw, err := body()
		if err != nil {
			return nil, false, err
		}
		action := text(field(raw, "action"))
		var input Object
		if action == "set-remote" {
			input, err = parseObject(raw, map[string]Field{"action": enumField("set-remote"), "projectId": uuidField(), "remoteKey": contractField("digest")})
		} else if action == "set-source-remote" {
			input, err = parseObject(raw, map[string]Field{"action": enumField("set-source-remote"), "projectId": uuidField(), "sourceId": uuidField(), "remoteKey": contractField("digest")})
		} else if action == "reset-source-remote" {
			input, err = parseObject(raw, map[string]Field{"action": enumField("reset-source-remote"), "projectId": uuidField(), "sourceId": uuidField()})
		} else {
			input, err = contract("projectLifecycleAction")
		}
		if err != nil {
			return nil, false, err
		}
		if (action == "rename") != (input["name"] != nil) {
			return nil, false, bad("Invalid request")
		}
		result, handled, err := tx(func(q *Queries) any { return s.mutateProject(q, user, input) })
		if err == nil && action == "purge" {
			s.cleanupBlobs(r.Context())
		}
		return result, handled, err
	case path == "/v2/projects" && method == http.MethodGet:
		return read(func(q *Queries) any {
			projects := s.projectCatalog(q, user, r.URL.Query().Get("includeArchived") == "true", r.URL.Query().Get("projectLifecycle") == "1")
			if cli != nil {
				projects = slices.DeleteFunc(projects, func(project Object) bool { return !cli.includesProject(text(project["id"])) })
			}
			return values(projects)
		})
	case path == "/v2/projects" && method == http.MethodPost:
		one := intField(1)
		one.Max = 1
		input, err := parse(map[string]Field{"name": trimmed(strField(1, 100)), "governance": optional(one), "remoteKey": optional(contractField("digest")), "requestId": optional(uuidField()), "rolePolicies": optional(one), "knowledgeRoles": optional(one)})
		if err != nil {
			return nil, false, err
		}
		knowledgeRoles := number(input["knowledgeRoles"]) == 1
		var created bool
		result, handled, err := tx(func(q *Queries) any {
			var id string
			// Knowledge roles need resource permissions.
			id, created = s.createProject(q, user, text(input["name"]), number(input["governance"]) == 1 || knowledgeRoles, input["remoteKey"], input["requestId"], true)
			if created && knowledgeRoles {
				// A client that knows knowledge roles starts the project with them,
				// and its Owner contributes. Older desktops can't choose a role when
				// they invite, so their projects keep role policies until converted.
				q.Exec("update orka.projects set knowledge_roles=true where id=$1", id)
				q.Exec("update orka.members set knowledge_role='contributor' where project_id=$1 and user_id=$2", id, user)
			}
			return Object{"id": id}
		})
		if err == nil && created {
			a.analytics.track(projectCreated, user, "", time.Now())
		}
		return result, handled, err
	case path == "/v2/invites" && method == http.MethodPost:
		input, err := parse(scopeShape(map[string]Field{"email": optional(trimmed(strField(1, 254))), "knowledgeRole": optional(contractField("knowledgeRole"))}))
		if err != nil {
			return nil, false, err
		}
		email := ""
		if input["email"] != nil {
			email, err = normalizeInvitationEmail(text(input["email"]))
			if err != nil {
				return nil, false, err
			}
		}
		result, err := s.transaction(r.Context(), func(q *Queries) any {
			return a.createInvite(q, user, text(input["projectId"]), email, text(input["knowledgeRole"]))
		})
		if err != nil || email == "" {
			return result, false, err
		}
		// Provider acceptance must never precede the invitation's database commit.
		invitation := object(result)
		token := text(invitation["token"])
		expiresAt, err := time.Parse(time.RFC3339Nano, text(invitation["expiresAt"]))
		if err != nil {
			return nil, false, err
		}
		invite := invitationEmail{To: email, Project: text(invitation["projectName"]), Link: a.Settings.PublicURL + "/join/" + token, InviterName: text(invitation["inviterName"]), InviterEmail: text(invitation["inviterEmail"]), ExpiresAt: expiresAt}
		hash := bytesHash([]byte(token))
		deliveryErr := a.sendInvitation(r.Context(), invite, hash)
		if previous := stringsOf(invitation["previousInviteHashes"]); len(previous) > 0 {
			remove := previous
			if deliveryErr != nil {
				var rejection *invitationDeliveryRejected
				if !errors.As(deliveryErr, &rejection) {
					return nil, false, deliveryErr
				}
				remove = []string{hash}
			}
			// Finish a confirmed delivery or rejection even if the caller disconnects.
			ctx, cancel := context.WithTimeout(context.WithoutCancel(r.Context()), 5*time.Second)
			defer cancel()
			_, cleanupErr := s.transaction(ctx, func(q *Queries) any {
				q.Exec("delete from orka.invites where token_hash=any($1)", remove)
				return nil
			})
			if cleanupErr != nil {
				if deliveryErr == nil {
					return nil, false, cleanupErr
				}
				log.Print("rejected_invite_cleanup_failed")
			}
		}
		if deliveryErr != nil {
			return nil, false, deliveryErr
		}
		return Object{"sent": true, "email": email}, false, nil
	case path == "/v2/invites/revoke" && method == http.MethodPost:
		input, err := contract("revokeInvite")
		if err != nil {
			return nil, false, err
		}
		email, err := normalizeInvitationEmail(text(input["email"]))
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.revokeInvites(q, user, text(input["projectId"]), email) })
	case path == "/v2/invites/pending" && method == http.MethodGet:
		email, err := a.invitationAccountEmail(r.Context(), strings.TrimPrefix(authorization, "Bearer "), user)
		if err != nil {
			return nil, false, err
		}
		return read(func(q *Queries) any { return s.pendingInvites(q, user, email) })
	case path == "/v2/invites/accept" && method == http.MethodPost:
		input, err := parse(map[string]Field{"projectId": uuidField()})
		if err != nil {
			return nil, false, err
		}
		email, err := a.invitationAccountEmail(r.Context(), strings.TrimPrefix(authorization, "Bearer "), user)
		if err != nil {
			return nil, false, err
		}
		var joined bool
		result, handled, err := tx(func(q *Queries) any {
			var result Object
			result, joined = s.acceptInvite(q, user, text(input["projectId"]), email, r.Header.Get("X-Orka-Governance") == "1")
			return result
		})
		if err == nil && joined {
			a.analytics.track(projectJoined, user, "", time.Now())
		}
		return result, handled, err
	case path == "/v2/join" && method == http.MethodPost:
		input, err := parse(map[string]Field{"token": strField(48, 48)})
		if err != nil || !inviteToken.MatchString(text(input["token"])) {
			return nil, false, bad("Invalid request")
		}
		result, err := a.join(r.Context(), user, text(input["token"]), r.Header.Get("X-Orka-Governance") == "1", func() (string, error) {
			return a.invitationAccountEmail(r.Context(), strings.TrimPrefix(authorization, "Bearer "), user)
		})
		return result, false, err
	case path == "/v2/devices" && method == http.MethodPost && cli != nil:
		// thencee names its device, such as "thencee on Linux". The name stays
		// private like a Mac's, teammates see its platform, and the device is
		// not a desktop sync.
		input, err := parse(map[string]Field{"id": uuidField(), "name": trimmed(strField(1, 100)), "platform": enumField("macos", "linux", "windows")})
		if err != nil {
			return nil, false, err
		}
		return read(func(q *Queries) any {
			// The Orka plugin's device ID is known before the plugin first uses it.
			if q.Require(text(input["id"]) != operationDeviceID(user), 403, deviceOfTheApp) {
				s.namedDevice(q, user, text(input["id"]), cliDevicePlatforms[text(input["platform"])], text(input["name"]), "generic", "thencee")
			}
			return Object{"ok": true}
		})
	case path == "/v2/devices" && method == http.MethodPost:
		input, err := parse(map[string]Field{"id": uuidField(), "name": strField(1, 100), "privateName": optional(strField(1, 100)), "hardwareFamily": optional(enumField("laptop", "all-in-one", "mac-mini", "mac-studio", "mac-pro", "generic"))})
		if err != nil {
			return nil, false, err
		}
		result, handled, err := read(func(q *Queries) any {
			privateName := text(input["privateName"])
			if privateName == "" && input["name"] != "Mac" {
				privateName = text(input["name"])
			}
			s.device(q, user, text(input["id"]), privateName, input["hardwareFamily"])
			return Object{"ok": true}
		})
		if err == nil {
			a.analytics.track(desktopSyncSeen, user, r.Header.Get(desktopVersionHeader), time.Now())
		}
		return result, handled, err
	case path == "/v2/devices" && method == http.MethodGet:
		return read(func(q *Queries) any {
			// A reset or reinstall registers a Mac again under a new ID. The old row
			// stays valid for queued work but leaves the list once it goes quiet.
			return values(q.Rows(`select id,coalesce(private_name,name) as name,last_seen as seen_at,hardware_family as "hardwareFamily" from orka.devices where owner=$1 and last_seen>now()-interval '30 days' order by name`, user))
		})
	case path == "/v2/sync/push" && method == http.MethodPost:
		input, err := contract("change")
		if err != nil {
			return nil, false, err
		}
		query := r.URL.Query()
		if query.Get("intake") == intakeQueueQuery {
			if cli != nil {
				return nil, false, cliNotGranted("Use a desktop device to queue a team upload.")
			}
			result, err := s.enqueueIntake(r.Context(), user, input, memoryEditFromQuery(query))
			if err != nil {
				if _, _, permanent := intakeFailure(err); permanent {
					s.recordRefusal(r.Context(), user, changeUpload(input, true), err)
				}
				return nil, false, err
			}
			if field(result, "outcome") == intakeQueued {
				w.WriteHeader(http.StatusAccepted)
			}
			return result, false, nil
		}
		intake := query.Get("intake") == "1"
		receipt, err := s.transaction(r.Context(), func(q *Queries) any {
			receipt := s.change(q, user, input, ChangeOptions{memoryEdit: memoryEditFromQuery(query), DropUnchanged: intake, MergeSkills: intake})
			summary := s.recordChange(q, user, input, receipt, intake)
			if intake && receipt != nil {
				receipt = merge(receipt, summary)
			}
			return receipt
		})
		if err != nil {
			s.recordRefusal(r.Context(), user, changeUpload(input, intake), err)
			return nil, false, err
		}
		return compatibleMemoryReceipt(object(receipt), query.Get("memoryDecision")), false, nil
	case path == "/v2/sessions/resolve" && method == http.MethodPost:
		input, err := contract("resolution")
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.resolve(q, user, input) })
	case path == "/v2/sessions/copy" && method == http.MethodPost:
		input, err := contract("sessionCopy")
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.copySession(q, user, input) })
	case (path == "/v2/sessions/reconcile" || path == "/v2/sharing/selected/reconcile") && method == http.MethodPost && cli != nil && !cli.writes("session"):
		// Reconciling an unknown request records its cancellation, which is a session write.
		return nil, false, cliNotGranted("This thencee sign-in can't save sessions.")
	case path == "/v2/sessions/reconcile" && method == http.MethodPost:
		input, err := parse(scopeShape(map[string]Field{"deviceId": uuidField(), "id": uuidField()}))
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.reconcileSessionUpload(q, user, input) })
	case path == "/v2/sharing/selected" && method == http.MethodPost:
		input, err := contract("change")
		if err != nil {
			return nil, false, err
		}
		query := r.URL.Query()
		intake := query.Get("intake") == "1"
		result, err := s.shareSelected(r.Context(), user, input, query.Get("memoryDecision"), memoryEditFromQuery(query), intake)
		if err != nil {
			s.recordRefusal(r.Context(), user, changeUpload(input, intake), err)
		}
		return result, false, err
	case path == "/v2/sharing/selected/reconcile" && method == http.MethodPost:
		input, err := parse(scopeShape(map[string]Field{
			"deviceId": uuidField(), "id": uuidField(), "resourceId": uuidField(),
			"changeHash": contractField("digest"), "reviewHash": contractField("digest"),
		}))
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any { return s.reconcileSelectedSession(q, user, input) })
	case path == "/v2/sync/pull" && method == http.MethodGet:
		project := r.URL.Query().Get("projectId")
		if !validUUID(project) {
			return nil, false, bad("Invalid request")
		}
		cursorText := r.URL.Query().Get("cursor")
		if cursorText == "" {
			cursorText = "0"
		}
		cursor, err := strconv.ParseInt(cursorText, 10, 64)
		if err != nil || cursor < 0 || cursor > 9007199254740991 {
			return nil, false, bad("Invalid request")
		}
		policy, _ := strconv.ParseInt(r.URL.Query().Get("policyRevision"), 10, 64)
		if _, exists := r.URL.Query()["policyRevision"]; !exists {
			policy = -1
		}
		var resetCursor *resetPageCursor
		if value := r.URL.Query().Get("resetCursor"); value != "" {
			parsed, ok := parseResetPageCursor(value)
			if !ok {
				return nil, false, bad("Invalid request")
			}
			resetCursor = &parsed
		}
		resetPage := r.URL.Query().Get("resetPage") == "1"
		result, _, err := tx(func(q *Queries) any {
			return s.pull(q, user, project, cursor, policy, resetCursor, resetPage, r.URL.Query().Get("governance") == "1")
		})
		if err == nil {
			ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
			_, updateErr := s.transaction(ctx, func(q *Queries) any {
				q.Exec("update orka.projects set last_sync_at=greatest(last_sync_at, now()) where id=$1", project)
				return nil
			})
			cancel()
			if updateErr != nil {
				log.Print("project_last_sync_update_failed")
			}
		}
		return result, false, err
	case path == "/v2/presence" && method == http.MethodPost:
		if cli != nil && !cli.reads("session") {
			return nil, false, cliNotGranted("This thencee sign-in can't read sessions.")
		}
		input, err := parse(scopeShape(map[string]Field{"deviceId": uuidField(), "sessions": listField(uuidField(), 0, 100)}))
		if err != nil {
			return nil, false, err
		}
		return tx(func(q *Queries) any {
			project := text(input["projectId"])
			q.Exec("select id from orka.projects where id=$1 for share", project)
			s.member(q, user, project)
			s.checkDevice(q, user, text(input["deviceId"]))
			q.Exec("delete from orka.presence where project_id=$1 and device_id=$2", project, input["deviceId"])
			ids := stringsOf(input["sessions"])
			deleted := map[string]bool{}
			for _, row := range q.Rows("select id from orka.resources where project_id=$1 and id=any($2::uuid[]) and payload->>'deleted'='true'", project, ids) {
				deleted[text(row["id"])] = true
			}
			p := s.projectAccess(q, project, user)
			for _, id := range ids {
				if deleted[strings.ToLower(id)] {
					continue
				}
				if !q.Require(!flag(p["governed"]) && cli == nil || s.canRead(q, user, project, id), 403, "Session access denied") {
					return nil
				}
				q.Exec("insert into orka.presence values($1,$2,$3,$4,now())", project, id, input["deviceId"], user)
			}
			return Object{"ok": true}
		})
	}
	if regexp.MustCompile(`^/v2/blobs/[^/]+/[^/]+$`).MatchString(path) {
		parts := strings.Split(path, "/")
		project, hash := parts[3], parts[4]
		if !validUUID(project) || !validDigest(hash) {
			return nil, false, bad("Invalid request")
		}
		if method == http.MethodPut {
			content, err := readBytes(w, r, 128*1024*1024)
			if err != nil {
				return nil, false, err
			}
			if bytesHash(content) != hash {
				return nil, false, bad("Blob hash mismatch")
			}
			secret := blobSecretKind(content)
			return tx(func(q *Queries) any {
				q.Exec("select id from orka.projects where id=$1 for share", project)
				s.member(q, user, project)
				s.putBlob(q, project, content)
				q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, hash, user)
				q.Exec(`insert into orka.blobs(project_id,hash,size,secret_kind) values($1,$2,$3,$4)
					on conflict(project_id,hash) do update set created_at=now(),secret_kind=coalesce(excluded.secret_kind,orka.blobs.secret_kind)`,
					project, hash, len(content), secret)
				return Object{"hash": hash}
			})
		}
		if method == http.MethodGet {
			content, err := s.readableBlob(r.Context(), user, project, hash)
			if err != nil {
				return nil, false, err
			}
			w.Header().Set("Content-Type", "application/octet-stream")
			w.Header().Set("Content-Length", strconv.Itoa(len(content)))
			_, err = w.Write(content)
			return nil, true, err
		}
	}
	return nil, false, &HTTPError{Status: 404, Message: "Not found"}
}
func (a *API) createInvite(q *Queries, user, project, email, role string) any {
	s, origin := a.Store, a.Settings.PublicURL
	p := q.One("select name,knowledge_roles from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	if !q.Require(s.managesInvites(q, user, project), 403, "Only project owners can invite members") {
		return nil
	}
	if role == "" && email != "" {
		// Sending a pending invite again keeps the role chosen for this address.
		role = text(q.One("select knowledge_role from orka.invites where project_id=$1 and email=$2 and expires_at>now() and knowledge_role is not null order by expires_at desc limit 1", project, email)["knowledge_role"])
	}
	if !q.Require(role != "" || !flag(p["knowledge_roles"]), 422, "Update Orka to choose this person's role before inviting them.") {
		return nil
	}
	if email != "" {
		if !q.Require(a.invitationEmailAvailable(), 409, "Email invitations are unavailable on this service. Use a joining link.") {
			return nil
		}
		if !q.Require(q.One("select 1 from orka.members m join orka.env_profiles p on p.user_id=m.user_id where m.project_id=$1 and lower(p.email)=$2", project, email) == nil, 409, email+" is already a member of this project.") {
			return nil
		}
		q.Exec("delete from orka.invitation_deliveries where project_id=$1 and created_at<=now()-interval '1 hour'", project)
		recent := q.One("select 1 from orka.invitation_deliveries where project_id=$1 and email_hash=$2 and created_at>now()-interval '60 seconds'", project, bytesHash([]byte(email)))
		if !q.Require(recent == nil, 429, "An invite was just sent to this address. Wait a minute before sending it again.") {
			return nil
		}
		volume := q.One("select count(*) as count from orka.invitation_deliveries where project_id=$1", project)
		if !q.Require(number(volume["count"]) < 30, 429, "This project reached its hourly limit for email invites. Try again later or use a joining link.") {
			return nil
		}
	}
	token, err := randomToken(24)
	if !q.Check(err) {
		return nil
	}
	hash := bytesHash([]byte(token))
	invite := q.One("insert into orka.invites(token_hash,project_id,expires_at,email,invited_by,knowledge_role) values($1,$2,now()+interval '1 day',$3,$4,$5) returning expires_at", hash, project, choose(email == "", nil, email), user, choose(role == "", nil, role))
	if email != "" {
		q.Exec("insert into orka.invitation_deliveries(token_hash,project_id,email_hash) values($1,$2,$3)", hash, project, bytesHash([]byte(email)))
	}
	s.appendLog(q, project, Object{"action": "invite.created", "actor": user}, true, nil)
	if email != "" {
		inviter := q.One("select coalesce(profile.display_name,p.label) as name,p.email from orka.members m left join orka.env_profiles p on p.user_id=m.user_id left join orka.profiles profile on profile.user_id=m.user_id where m.user_id=$1 and m.project_id=$2", user, project)
		// Remember which links this send can replace without touching later invites.
		previous := q.One("select array(select token_hash from orka.invites where project_id=$1 and email=$2 and token_hash<>$3) as hashes", project, email, hash)
		return Object{"token": token, "projectName": p["name"], "inviterName": inviter["name"], "inviterEmail": inviter["email"], "expiresAt": invite["expires_at"], "previousInviteHashes": previous["hashes"]}
	}
	result := Object{"token": token}
	if origin != "" {
		result["url"] = origin + "/join/" + token
	}
	return result
}

// managesInvites reports whether user may send and revoke the project's
// invites: the owner, or an admin when role policies are on.
func (s *Store) managesInvites(q *Queries, user, project string) bool {
	return q.One("select 1 from orka.members m join orka.projects p on p.id=m.project_id where m.project_id=$1 and m.user_id=$2 and (m.role='owner' or (m.role='admin' and p.role_policies is not null))", project, user) != nil
}

// revokeInvites deletes every invite sent to email in project. Revoking an
// address with no invites succeeds with a count of zero so retries are safe.
func (s *Store) revokeInvites(q *Queries, user, project, email string) any {
	q.One("select id from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	if !q.Require(s.managesInvites(q, user, project), 403, "Only project owners can revoke invites.") {
		return nil
	}
	row := q.One("with removed as (delete from orka.invites where project_id=$1 and email=$2 returning expires_at) select count(*) filter (where expires_at>now()) as count from removed", project, email)
	revoked := number(row["count"])
	if revoked > 0 {
		s.appendLog(q, project, Object{"action": "invite.revoked", "actor": user}, true, nil)
	}
	return Object{"email": email, "revoked": revoked}
}

// Invite states shared by the join API and the /join page.
const (
	inviteUsed               = "This invite was already used or is no longer valid. Ask the project owner for a new invite."
	inviteExpired            = "This invite has expired. Ask the project owner for a new invite."
	inviteArchived           = "This project is archived, so its invites no longer work."
	invitePreviewUnavailable = "This invite is no longer valid. Ask the project owner for a new invite."
)

// storedInvite is an invite token's row and its project's state.
// KnowledgeRole is the role the seat gets on joining, if any.
type storedInvite struct {
	Project, Name, Email, ExpiresAt, KnowledgeRole, InviterName string
	Found, Expired, Archived                                    bool
}

// joinRole is the knowledge role an invite gives its seat. A seat that joins
// a converted project without one only reads.
func joinRole(invited any, converted bool) any {
	if invited == nil && converted {
		return "consumer"
	}
	return invited
}

func (s *Store) storedInvite(q *Queries, token string) storedInvite {
	row := q.One(`select i.project_id,i.email,p.name,i.expires_at,i.expires_at<=now() as expired,
		p.archived_at is not null as archived,i.knowledge_role,p.knowledge_roles,
		coalesce(profile.display_name,env.label) as inviter_name
		from orka.invites i join orka.projects p on p.id=i.project_id
		left join orka.profiles profile on profile.user_id=i.invited_by
		left join orka.env_profiles env on env.user_id=i.invited_by
		where i.token_hash=$1`, bytesHash([]byte(token)))
	return storedInvite{Project: text(row["project_id"]), Name: text(row["name"]), Email: text(row["email"]),
		ExpiresAt: text(row["expires_at"]), KnowledgeRole: text(joinRole(row["knowledge_role"], flag(row["knowledge_roles"]))),
		InviterName: text(row["inviter_name"]), Found: row != nil, Expired: flag(row["expired"]), Archived: flag(row["archived"])}
}

// preview is the signed-out project view of a usable invite.
func (i storedInvite) preview() (Object, error) {
	if i.unavailable() != "" {
		return nil, &HTTPError{Status: 410, Message: invitePreviewUnavailable}
	}
	return Object{"projectName": i.Name, "projectId": i.Project, "inviterName": choose(i.InviterName != "", i.InviterName, nil),
		"expiresAt": i.ExpiresAt, "knowledgeRole": choose(i.KnowledgeRole == "", nil, i.KnowledgeRole)}, nil
}

func (a *API) previewInvite(w http.ResponseWriter, r *http.Request) (any, error) {
	if r.Method != http.MethodPost {
		w.Header().Set("Allow", http.MethodPost)
		return nil, &HTTPError{Status: 405, Message: "Method not allowed"}
	}
	raw, err := readJSON(w, r)
	if err != nil {
		return nil, err
	}
	input, err := parseObject(raw, map[string]Field{"token": strField(48, 48)})
	if err != nil || !inviteToken.MatchString(text(input["token"])) {
		return nil, bad("Invalid request")
	}
	result, err := a.Store.read(r.Context(), func(q *Queries) any {
		return a.Store.storedInvite(q, text(input["token"]))
	})
	if err != nil {
		return nil, err
	}
	return result.(storedInvite).preview()
}

// unavailable says why the invite can't be used, or "" when it can.
func (i storedInvite) unavailable() string {
	switch {
	case !i.Found:
		return inviteUsed
	case i.Expired:
		return inviteExpired
	case i.Archived:
		return inviteArchived
	}
	return ""
}

func (s *Store) joinProject(q *Queries, user, token string, supported bool, verifiedEmail func() (string, error)) (Object, bool) {
	hash := bytesHash([]byte(token))
	invite := s.storedInvite(q, token)
	// Expiry comes before the email binding; project state comes after it so only the bound account learns it.
	if !q.Require(invite.Found && !invite.Expired, 400, invite.unavailable()) {
		return nil, false
	}
	if invite.Email != "" {
		address, err := verifiedEmail()
		if !q.Check(err) || !q.Require(address == invite.Email, 403, "This invite was sent to "+invite.Email+". Sign in with that verified email address to join.") {
			return nil, false
		}
	}
	if !q.Require(!invite.Archived, 400, inviteArchived) {
		return nil, false
	}
	return s.redeemInvite(q, user, invite.Project, hash, supported)
}

// pendingInvites lists the projects the signed-in, verified address has an unused invite to.
func (s *Store) pendingInvites(q *Queries, user, email string) any {
	if email == "" {
		return Object{"invites": []any{}}
	}
	rows := q.Rows(`select "projectId","projectName","inviterName","expiresAt",members from (
		select distinct on (i.project_id) i.project_id as "projectId",p.name as "projectName",coalesce(profile.display_name,env.label) as "inviterName",i.expires_at as "expiresAt",
			(select count(*)::int from orka.members m where m.project_id=i.project_id) as members
		from orka.invites i
		join orka.projects p on p.id=i.project_id and p.archived_at is null
		left join orka.profiles profile on profile.user_id=i.invited_by
		left join orka.env_profiles env on env.user_id=i.invited_by
		where i.email=$1 and i.expires_at>now()
			and not exists(select 1 from orka.members m where m.project_id=i.project_id and m.user_id=$2)
		order by i.project_id,i.expires_at desc
	) pending order by lower("projectName"),"projectId" limit 50`, email, user)
	return Object{"invites": values(rows)}
}

// acceptInvite joins a project through the invite sent to the signed-in, verified address, without its link.
func (s *Store) acceptInvite(q *Queries, user, project, email string, supported bool) (Object, bool) {
	if !q.Require(email != "", 403, "Sign in with a verified email address to join.") {
		return nil, false
	}
	invite := q.One("select token_hash from orka.invites where project_id=$1 and email=$2 and expires_at>now() order by expires_at desc limit 1", project, email)
	if !q.Require(invite != nil, 400, inviteUsed) {
		return nil, false
	}
	return s.redeemInvite(q, user, project, text(invite["token_hash"]), supported)
}

// redeemInvite spends one usable invite, identified by its hash, for the given account.
func (s *Store) redeemInvite(q *Queries, user, project, hash string, supported bool) (Object, bool) {
	p := q.One("select id,governed,knowledge_roles from orka.projects where id=$1 and archived_at is null for update", project)
	if !q.Require(p != nil, 400, inviteArchived) || !q.Require(!flag(p["governed"]) || supported, 409, "Update Orka to join a project with resource permissions") {
		return nil, false
	}
	// Joins serialize on the project lock, so this sees any redemption that committed while waiting.
	if !q.Require(q.One("select 1 from orka.invites where token_hash=$1 and expires_at>now()", hash) != nil, 400, inviteUsed) {
		return nil, false
	}
	// Existing members keep the invite unused so it stays valid for its recipient and for retries.
	if q.One("select 1 from orka.members where project_id=$1 and user_id=$2", project, user) != nil {
		return Object{"id": project}, false
	}
	invited := q.One("delete from orka.invites where token_hash=$1 returning knowledge_role", hash)["knowledge_role"]
	joined := q.Exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,'member',$3) on conflict do nothing", project, user, joinRole(invited, flag(p["knowledge_roles"]))) == 1
	s.appendLog(q, project, Object{"action": "member.joined", "actor": user, "subject": user}, true, nil)
	q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1 and governed", project)
	return Object{"id": project}, joined
}

// shareSelected shares one selected snapshot, or suggests it when the author
// may only suggest. With intake, the answer's receipt also carries the
// upload's receipt.
func (s *Store) shareSelected(ctx context.Context, user string, input Object, version string, edit memoryEditTime, intake bool) (any, error) {
	result, err := s.shareSnapshot(ctx, user, input, version, edit, intake)
	if err != nil || !intake {
		return result, err
	}
	return s.read(ctx, func(q *Queries) any {
		return latestIntake(q, user, text(input["projectId"]), text(input["id"]), object(result))
	})
}
func (s *Store) shareSnapshot(ctx context.Context, user string, input Object, version string, edit memoryEditTime, intake bool) (any, error) {
	if flag(field(input["resource"], "deleted")) {
		return nil, bad("Select a snapshot to share, not a deletion")
	}
	var pending bool
	_, err := s.read(ctx, func(q *Queries) any {
		pending = q.One("select 1 from orka.review_requests where project_id=$1 and id=$2 and payload->>'decisionKind' is distinct from $3", input["projectId"], input["id"], memoryConflict) != nil
		return nil
	})
	if err != nil {
		return nil, err
	}
	if !pending {
		receipt, err := s.transaction(ctx, func(q *Queries) any {
			receipt := s.change(q, user, input, ChangeOptions{memoryEdit: edit, MergeSkills: intake})
			s.recordChange(q, user, input, receipt, intake)
			return receipt
		})
		if err == nil {
			if heldMemoryReceipt(receipt) && version == "2" {
				return Object{"status": "held", "receipt": receipt}, nil
			}
			receipt = compatibleMemoryReceipt(object(receipt), version)
			status := "published"
			if field(field(receipt, "memoryDecision"), "status") == "rejected" {
				if version != "1" && version != "2" {
					// Older clients can acknowledge a reviewed request, but cannot decode a rejected share receipt.
					request := Object{"id": input["id"], "projectId": input["projectId"], "resourceId": field(input["resource"], "resourceId"), "type": "change", "decisionKind": memoryConflict, "status": "rejected"}
					return Object{"status": "approval_required", "request": request, "receipt": receipt}, nil
				}
				status = "rejected"
			} else if flag(field(receipt, "conflict")) {
				status = "conflict"
			}
			return Object{"status": status, "receipt": receipt}, nil
		}
		// A thencee sign-in may not suggest what its grant leaves out either.
		var failure *HTTPError
		if !errors.As(err, &failure) || failure.Status != 403 || failure.Code == string(deniedNotGranted) {
			return nil, err
		}
	}
	request, err := s.transaction(ctx, func(q *Queries) any {
		request := s.governance(q, user, "submit", Object{"projectId": input["projectId"], "change": input})
		if intake && q.err == nil {
			askForReceipts(q, user, changeUpload(input, true))
		}
		return request
	})
	if err == nil && flag(field(request, "retained")) && version == "2" {
		receipt, err := s.transaction(ctx, func(q *Queries) any { return s.change(q, user, input, ChangeOptions{Preview: true}) })
		if err != nil {
			return nil, err
		}
		return Object{"status": "held", "receipt": receipt}, nil
	}
	return Object{"status": "approval_required", "request": request}, err
}
func isMCPPath(path string) bool {
	return path == "/mcp" || strings.HasPrefix(path, "/mcp/") || includes([]string{"/authorize", "/register", "/token", "/revoke", "/.well-known/oauth-authorization-server", "/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp"}, path)
}
