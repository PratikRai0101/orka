package server

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"
)

const (
	hostedMCPPath              = "/mcp/hosted"
	hostedMCPResourceMetadata  = "/.well-known/oauth-protected-resource" + hostedMCPPath
	hostedMCPAuthorityMetadata = "/.well-known/oauth-authorization-server/hosted-mcp"
	hostedMCPOAuthPrefix       = "/hosted-mcp/oauth/"
	hostedMCPAuthorizationPath = "/v2/hosted-mcp/authorization"
	hostedMCPConnectionsPath   = "/v2/hosted-mcp/connections"
	hostedMCPConsentPath       = "/hosted-mcp/consent"
	hostedMCPManagePath        = "/hosted-mcp/connections"
	hostedMCPScope             = "orka.read"
	hostedMCPWriteScope        = "orka.write"
	hostedMCPWriteType         = "propose_updates"
	hostedMCPMemoryUpdatesType = "update_memories"
	hostedMCPPrivateWritesType = "write_private_items"
	hostedMCPIssuerPath        = "/hosted-mcp"
	hostedMCPDefaultClientName = "Connected assistant"
)

var hostedMCPDataTypes = []string{"context", hostedMCPWriteType, hostedMCPMemoryUpdatesType, hostedMCPPrivateWritesType, "sessions", "skills", "session_tools", hostedMCPInboxType, hostedMCPInboxManage, hostedMCPFeedbackType,
	handoffMCPRead, handoffMCPWrite, hostedMCPCLILogin, hostedMCPCLIWrites}
var errHostedMCPInvalidScope = errors.New("invalid Hosted MCP scope")

// Only the self-hosted approval route can store this consent marker. Earlier
// servers never enabled text writes on self-hosted connections.
const hostedMCPSelfHostedTextConsent = "self_hosted_text_consent"

var hostedMCPVerifier = regexp.MustCompile(`^[A-Za-z0-9._~-]{43,128}$`)
var hostedMCPChallenge = regexp.MustCompile(`^[A-Za-z0-9_-]{43}$`)

type hostedMCPSettings struct {
	redirectURIs     []string
	cimdURLs         []string
	openRegistration bool
	projectIDs       []string
	standaloneURL    string
	preferStandalone bool
	gatewayKey       string
	cliLogin         bool
	thenceePackage   string
	skillsExtension  bool
}

func loadHostedMCPSettings(enabled, openRegistration, redirects, projects string, settings AuthSettings) (*hostedMCPSettings, error) {
	if enabled == "" || enabled == "false" {
		return nil, nil
	}
	if enabled != "true" || settings.PublicURL == "" || settings.Mode == "cloud" && !settings.dashboardBridgeEnabled() {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_ENABLED requires PUBLIC_URL (and the configured Orka Cloud Dashboard in cloud mode)")
	}
	if openRegistration != "" && openRegistration != "false" && openRegistration != "true" {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_OPEN_REGISTRATION must be true or false")
	}
	if openRegistration == "true" && !settings.dashboardBridgeEnabled() {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_OPEN_REGISTRATION requires the configured Orka Cloud Dashboard")
	}
	config := &hostedMCPSettings{openRegistration: openRegistration == "true"}
	if !config.openRegistration || strings.TrimSpace(redirects) != "" {
		for uri := range strings.SplitSeq(redirects, ",") {
			uri = strings.TrimSpace(uri)
			if !validHostedMCPRedirect(uri) {
				return nil, fmt.Errorf("ORKA_HOSTED_MCP_REDIRECT_URIS requires exact HTTPS callback URIs or HTTP loopback callbacks")
			}
			config.redirectURIs = append(config.redirectURIs, uri)
		}
	}
	if strings.TrimSpace(projects) != "" {
		for project := range strings.SplitSeq(projects, ",") {
			project = strings.ToLower(strings.TrimSpace(project))
			if !validUUID(project) {
				return nil, fmt.Errorf("ORKA_HOSTED_MCP_PROJECT_IDS requires project UUIDs")
			}
			config.projectIDs = append(config.projectIDs, project)
		}
	}
	config.redirectURIs = unique(config.redirectURIs)
	config.projectIDs = unique(config.projectIDs)
	return config, nil
}

func validHostedMCPRedirect(raw string) bool {
	parsed, err := url.Parse(raw)
	if err != nil || parsed.Hostname() == "" || parsed.User != nil || strings.ContainsAny(raw, "#\\") ||
		strings.IndexFunc(raw, unicode.IsSpace) >= 0 || len(raw) > 2048 {
		return false
	}
	query, err := url.ParseQuery(parsed.RawQuery)
	if err != nil || query.Has("code") || query.Has("error") || query.Has("state") || query.Has("iss") {
		return false
	}
	browser, err := parseHTTPURL(raw)
	if err != nil || browser.Username() != "" || browser.Password() != "" {
		return false
	}
	return parsed.Scheme == "https" || parsed.Scheme == "http" && includes([]string{"localhost", "127.0.0.1", "::1"}, parsed.Hostname())
}

func validHostedMCPCIMDURL(raw string) bool {
	parsed, err := url.Parse(raw)
	if err != nil || parsed.Scheme != "https" || !validHostedMCPRedirect(raw) ||
		parsed.Path == "" || parsed.Path == "/" || parsed.RawQuery != "" || parsed.ForceQuery {
		return false
	}
	return parsed.String() == raw
}

func configureHostedMCPCIMD(settings *AuthSettings, env map[string]string) error {
	raw := strings.TrimSpace(env["ORKA_HOSTED_MCP_CIMD_URLS"])
	if raw == "" || settings.hostedMCP == nil {
		return nil
	}
	urls := []string{}
	for entry := range strings.SplitSeq(raw, ",") {
		entry = strings.TrimSpace(entry)
		if !validHostedMCPCIMDURL(entry) {
			return fmt.Errorf("ORKA_HOSTED_MCP_CIMD_URLS requires exact HTTPS client metadata document URLs with a non-root path")
		}
		urls = append(urls, entry)
	}
	settings.hostedMCP.cimdURLs = unique(urls)
	return nil
}

func hostedMCPAllowedRedirects(requested, configured []string) []string {
	allowed := []string{}
	for _, uri := range unique(requested) {
		if includes(configured, uri) {
			allowed = append(allowed, uri)
		}
	}
	return allowed
}

func hostedMCPClientMetadata(input Object, maxRedirects int) ([]string, string, bool) {
	redirects := stringsOf(input["redirect_uris"])
	if len(redirects) < 1 || len(redirects) > maxRedirects {
		return nil, "", false
	}
	for _, redirect := range redirects {
		uri, err := url.Parse(redirect)
		if err != nil || !uri.IsAbs() || uri.Hostname() == "" || len(redirect) > 2048 || strings.IndexFunc(redirect, unicode.IsSpace) >= 0 {
			return nil, "", false
		}
	}
	if method, present := input["token_endpoint_auth_method"]; present && method != "none" {
		return nil, "", false
	}
	var name string
	if value, present := input["client_name"]; present {
		var ok bool
		name, ok = value.(string)
		if !ok || utf8.RuneCountInString(name) > 100 ||
			strings.IndexFunc(name, func(r rune) bool { return unicode.IsControl(r) || unicode.Is(unicode.Bidi_Control, r) }) >= 0 {
			return nil, "", false
		}
		name = strings.TrimSpace(name)
	}
	return redirects, name, true
}

func (a *API) fetchHostedMCPCIMD(ctx context.Context, cimdURL string) ([]byte, error) {
	if a.cimdFetch != nil {
		return a.cimdFetch(ctx, cimdURL)
	}
	response, err := requestHTTP(ctx, http.MethodGet, cimdURL, nil, http.Header{"Accept": []string{"application/json"}}, 5*time.Second)
	if err != nil {
		return nil, err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("client metadata document returned %d", response.StatusCode)
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, 8193))
	if err != nil || len(data) > 8192 {
		return nil, fmt.Errorf("client metadata document unreadable")
	}
	return data, nil
}

func hostedMCPCIMDHash(cimdURL string) string {
	return "cimd:" + Hash(Object{"cimd": cimdURL})
}

func (a *API) resolveHostedMCPCIMD(ctx context.Context, cimdURL, redirect string) (string, error) {
	config := a.Settings.hostedMCP
	if config == nil || !includes(config.cimdURLs, cimdURL) {
		return "", nil
	}
	raw, err := a.fetchHostedMCPCIMD(ctx, cimdURL)
	if err != nil {
		return "", nil
	}
	decoded, err := decode(raw)
	if err != nil {
		return "", nil
	}
	doc := object(decoded)
	redirects, name, valid := hostedMCPClientMetadata(doc, 16)
	if !valid || name == "" || text(doc["client_id"]) != cimdURL {
		return "", nil
	}
	for _, uri := range redirects {
		if !validHostedMCPRedirect(uri) {
			return "", nil
		}
	}
	allowed := hostedMCPAllowedRedirects(redirects, config.redirectURIs)
	if !includes(allowed, redirect) {
		return "", nil
	}
	hash := hostedMCPCIMDHash(cimdURL)
	result, err := a.Store.transaction(ctx, func(q *Queries) any {
		q.Exec("select pg_advisory_xact_lock(hashtextextended('hosted-mcp-registration',0))")
		client := q.One("select id from orka.hosted_mcp_clients where registration_hash=$1 for update", hash)
		if client == nil {
			client = q.One("insert into orka.hosted_mcp_clients(id,registration_hash,name,redirect_uris) values($1,$2,$3,$4) returning id", newID(), hash, name, allowed)
		} else {
			q.Exec("update orka.hosted_mcp_clients set name=$2,redirect_uris=$3,last_registered_at=now() where id=$1", client["id"], name, allowed)
		}
		return client["id"]
	})
	if err != nil {
		return "", err
	}
	return text(result), nil
}

func (a *API) lookupHostedMCPClientID(ctx context.Context, clientParam string) (string, error) {
	if validUUID(clientParam) {
		return clientParam, nil
	}
	if a.Settings.hostedMCP == nil || !includes(a.Settings.hostedMCP.cimdURLs, clientParam) {
		return "", nil
	}
	result, err := a.Store.read(ctx, func(q *Queries) any {
		row := q.One("select id from orka.hosted_mcp_clients where registration_hash=$1", hostedMCPCIMDHash(clientParam))
		if row == nil {
			return nil
		}
		return row["id"]
	})
	if err != nil {
		return "", err
	}
	return text(result), nil
}

func (s *hostedMCPSettings) allowsRedirect(uri string) bool {
	return includes(s.redirectURIs, uri) || s.openRegistration && validHostedMCPRedirect(uri)
}

// The registration hash namespace keeps metadata clients on the exact
// allowlists even when ordinary dynamic registration is open.
func (s *hostedMCPSettings) allowsClientRedirect(uri, registrationHash string) bool {
	if !strings.HasPrefix(registrationHash, "cimd:") {
		return s.allowsRedirect(uri)
	}
	if !includes(s.redirectURIs, uri) {
		return false
	}
	for _, clientID := range s.cimdURLs {
		if hostedMCPCIMDHash(clientID) == registrationHash {
			return true
		}
	}
	return false
}

func (s *hostedMCPSettings) clientLabel(name, uri string) string {
	if !includes(s.redirectURIs, uri) {
		return "Unverified client · " + name
	}
	return name
}

func hostedMCPPathMatch(path string) bool {
	return path == hostedMCPPath || path == hostedMCPResourceMetadata || path == hostedMCPAuthorityMetadata ||
		path == hostedMCPConsentPath || path == hostedMCPManagePath || strings.HasPrefix(path, hostedMCPOAuthPrefix)
}

func writeHostedMCPOAuthError(w http.ResponseWriter, status int, code string) (any, bool, error) {
	w.WriteHeader(status)
	return Object{"error": code}, false, nil
}

func (s *hostedMCPSettings) resourceAllowed(resource, legacy string) bool {
	return resource == legacy || s.standaloneURL != "" && resource == s.standaloneURL
}

// serverURL is the endpoint clients are told to connect to, and the resource
// its OAuth metadata names: the standalone endpoint once the operator prefers
// it, otherwise the API's own.
func (s *hostedMCPSettings) serverURL(legacy string) string {
	if s.preferStandalone && s.standaloneURL != "" {
		return s.standaloneURL
	}
	return legacy
}

func (s *hostedMCPSettings) requestedResource(values url.Values, legacy string) (string, bool) {
	resources := values["resource"]
	if len(resources) != 1 || !s.resourceAllowed(resources[0], legacy) {
		return "", false
	}
	return resources[0], true
}

// Isolate standalone credentials from binaries that predate resource binding.
// The legacy hash format preserves previously issued codes and bearer tokens.
func hostedMCPCredentialHash(raw string, standalone bool) string {
	if standalone {
		return tokenHash("hosted-mcp-standalone:" + raw)
	}
	return tokenHash(raw)
}

func hostedMCPParseScope(raw string) (write, valid bool) {
	if raw == "" {
		return false, true
	}
	for scope := range strings.SplitSeq(raw, " ") {
		switch scope {
		case hostedMCPScope:
		case hostedMCPWriteScope:
			write = true
		default:
			return false, false
		}
	}
	return write, true
}

func hostedMCPScopeFor(write bool) string {
	if write {
		return hostedMCPScope + " " + hostedMCPWriteScope
	}
	return hostedMCPScope
}

func (a *API) hostedMCPManagedWrites() bool {
	return a.Settings.Mode == "cloud" && a.Settings.dashboardBridgeEnabled()
}

func (a *API) hostedMCPSelfHostedTextWrites() bool {
	return a.Settings.Mode == "self-hosted" && a.Settings.Password && a.Settings.hostedMCP != nil
}

func hostedMCPTextWriteType(kind string) bool {
	return kind == hostedMCPWriteType || kind == hostedMCPMemoryUpdatesType || kind == hostedMCPPrivateWritesType
}

func hostedMCPWriteEligible(types, projects []string) bool {
	return len(projects) > 0 && includes(types, "context") && includes(types, hostedMCPWriteType)
}

func hostedMCPInboxWriteEligible(types, projects []string, personal bool) bool {
	return (personal || len(projects) > 0) && includes(types, hostedMCPInboxType) && includes(types, hostedMCPInboxManage)
}

func hostedMCPHandoffWriteEligible(types, projects []string, personal bool) bool {
	return (personal || len(projects) > 0) && includes(types, handoffMCPRead) && includes(types, handoffMCPWrite)
}

// CLI writes need a destination. Unlike updates, they are offered on self-hosted servers too.
func (a *API) hostedMCPCLIWriteEligible(types, projects []string, personal bool) bool {
	return a.cliLoginEnabled() && (personal || len(projects) > 0) && includes(types, hostedMCPCLIWrites)
}

func (a *API) hostedMCPAvailableWrites(q *Queries, user string, types, projects []string, personal bool) (updates, inbox, feedback, handoffs, cli bool) {
	if personal && len(projects) == 0 {
		personal = privateCloudMCPRead(q, user)
	}
	updates = (a.hostedMCPManagedWrites() || a.hostedMCPSelfHostedTextWrites() && includes(types, hostedMCPSelfHostedTextConsent)) && hostedMCPWriteEligible(types, projects)
	inbox = hostedMCPInboxWriteEligible(types, projects, personal)
	feedback = a.Settings.dashboardBridgeEnabled() && includes(types, hostedMCPFeedbackType)
	handoffs = a.Settings.dashboardBridgeEnabled() && hostedMCPHandoffWriteEligible(types, projects, personal)
	cli = a.hostedMCPCLIWriteEligible(types, projects, personal)
	return
}

func hostedMCPDataTypesForWrite(types []string, updates, privateWrites, inbox, feedback, handoffs, cli bool) []string {
	available := make([]string, 0, len(types))
	for _, kind := range types {
		if (kind != hostedMCPWriteType && kind != hostedMCPMemoryUpdatesType && kind != hostedMCPSelfHostedTextConsent || updates) &&
			(kind != hostedMCPPrivateWritesType || updates && privateWrites) && (kind != hostedMCPInboxManage || inbox) &&
			(kind != hostedMCPFeedbackType || feedback) && (kind != handoffMCPWrite || handoffs) &&
			(kind != hostedMCPCLIWrites || cli) && kind != "submit_feedback" {
			available = append(available, kind)
		}
	}
	return available
}

func (a *API) hostedMCPRequest(w http.ResponseWriter, r *http.Request) (any, bool, error) {
	config := a.Settings.hostedMCP
	if config == nil {
		return nil, false, &HTTPError{Status: 404, Message: "Not found"}
	}
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, false, err
	}
	issuer, resource := origin+hostedMCPIssuerPath, origin+hostedMCPPath
	if header := r.Header.Get("Origin"); header != "" && header != origin {
		return nil, false, &HTTPError{Status: 403, Message: "Invalid hosted MCP origin"}
	}
	switch {
	case r.URL.Path == hostedMCPPath:
		return a.serveHostedMCP(w, r, origin)
	case r.URL.Path == hostedMCPResourceMetadata && r.Method == http.MethodGet:
		return hostedMCPResourceDocument(resource, issuer), false, nil
	case r.URL.Path == hostedMCPAuthorityMetadata && r.Method == http.MethodGet:
		scopes := []string{hostedMCPScope, hostedMCPWriteScope}
		metadata := Object{
			"issuer": issuer, "authorization_endpoint": origin + hostedMCPOAuthPrefix + "authorize",
			"authorization_response_iss_parameter_supported": true,
			"registration_endpoint":                          origin + hostedMCPOAuthPrefix + "register",
			"token_endpoint":                                 origin + hostedMCPOAuthPrefix + "token", "revocation_endpoint": origin + hostedMCPOAuthPrefix + "revoke",
			"response_types_supported": []string{"code"}, "grant_types_supported": []string{"authorization_code", "refresh_token"},
			"code_challenge_methods_supported": []string{"S256"}, "token_endpoint_auth_methods_supported": []string{"none"},
			"revocation_endpoint_auth_methods_supported": []string{"none"}, "scopes_supported": scopes,
		}
		if len(config.cimdURLs) > 0 {
			metadata["client_id_metadata_document_supported"] = true
		}
		return metadata, false, nil
	case r.URL.Path == hostedMCPOAuthPrefix+"register" && r.Method == http.MethodPost:
		return a.hostedMCPRegister(w, r, config)
	case r.URL.Path == hostedMCPOAuthPrefix+"authorize" && r.Method == http.MethodGet:
		return a.hostedMCPAuthorize(w, r, resource)
	case r.URL.Path == hostedMCPOAuthPrefix+"token" && r.Method == http.MethodPost:
		return a.hostedMCPToken(w, r, resource)
	case r.URL.Path == hostedMCPOAuthPrefix+"revoke" && r.Method == http.MethodPost:
		return a.hostedMCPRevoke(w, r)
	case r.URL.Path == hostedMCPConsentPath:
		return a.serveSelfHostedMCPConsent(w, r, origin, resource)
	case r.URL.Path == hostedMCPManagePath:
		return a.serveSelfHostedMCPConnections(w, r, origin, resource)
	default:
		return nil, false, &HTTPError{Status: 404, Message: "Not found"}
	}
}

func (a *API) hostedMCPRegister(w http.ResponseWriter, r *http.Request, config *hostedMCPSettings) (any, bool, error) {
	raw, err := readBytes(w, r, 8192)
	if err != nil {
		return nil, false, err
	}
	decoded, err := decode(raw)
	input := object(decoded)
	requested, name, valid := hostedMCPClientMetadata(input, 8)
	if err != nil || !valid {
		return writeHostedMCPOAuthError(w, 400, "invalid_client_metadata")
	}
	// Registration metadata describes the client and has no effect on consent.
	rawScope, supplied := input["scope"]
	scope, stringScope := rawScope.(string)
	write, validScope := hostedMCPParseScope(scope)
	write = !supplied || (stringScope && validScope && (scope == "" || write))
	allowed := []string{}
	for _, uri := range unique(requested) {
		if config.allowsRedirect(uri) {
			allowed = append(allowed, uri)
		}
	}
	if len(allowed) == 0 {
		return writeHostedMCPOAuthError(w, 400, "invalid_redirect_uri")
	}
	if name == "" {
		name = hostedMCPDefaultClientName
	}
	registrationHash := Hash(Object{"name": name, "redirectUris": allowed})
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		q.Exec("select pg_advisory_xact_lock(hashtextextended('hosted-mcp-registration',0))")
		client := q.One("select id from orka.hosted_mcp_clients where registration_hash=$1 for update", registrationHash)
		if client == nil {
			count := number(q.One("select count(*) as count from orka.hosted_mcp_clients where created_at > now()-interval '1 day'")["count"])
			if !q.Require(count < 1000, 429, "Hosted MCP registrations are temporarily limited") {
				return nil
			}
			client = q.One("insert into orka.hosted_mcp_clients(id,registration_hash,name,redirect_uris) values($1,$2,$3,$4) returning id", newID(), registrationHash, name, allowed)
		} else {
			q.Exec("update orka.hosted_mcp_clients set last_registered_at=now() where id=$1", client["id"])
		}
		return Object{"client_id": client["id"], "client_name": name, "redirect_uris": allowed, "token_endpoint_auth_method": "none", "grant_types": []string{"authorization_code", "refresh_token"}, "response_types": []string{"code"}, "scope": hostedMCPScopeFor(write)}
	})
	if err == nil {
		w.WriteHeader(http.StatusCreated)
	}
	return result, false, err
}

func (a *API) hostedMCPAuthorize(w http.ResponseWriter, r *http.Request, legacy string) (any, bool, error) {
	params, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return writeHostedMCPOAuthError(w, 400, "invalid_request")
	}
	clientParam, redirect := params.Get("client_id"), params.Get("redirect_uri")
	state, challenge := params.Get("state"), params.Get("code_challenge")
	scope := params.Get("scope")
	writeRequested, validScope := hostedMCPParseScope(scope)
	if !validScope || len(params["scope"]) > 1 {
		return writeHostedMCPOAuthError(w, 400, "invalid_scope")
	}
	writeRequested = writeRequested || scope == ""
	resource, validResource := a.Settings.hostedMCP.requestedResource(params, legacy)
	validClientParam := validUUID(clientParam) || includes(a.Settings.hostedMCP.cimdURLs, clientParam)
	if !validClientParam || !a.Settings.hostedMCP.allowsRedirect(redirect) || len(state) < 1 || len(state) > 2048 ||
		!hostedMCPChallenge.MatchString(challenge) || params.Get("code_challenge_method") != "S256" || params.Get("response_type") != "code" ||
		!validResource {
		return writeHostedMCPOAuthError(w, 400, "invalid_request")
	}
	client := clientParam
	if !validUUID(client) {
		resolved, err := a.resolveHostedMCPCIMD(r.Context(), clientParam, redirect)
		if err != nil {
			return nil, false, err
		}
		if resolved == "" {
			return writeHostedMCPOAuthError(w, 400, "invalid_client")
		}
		client = resolved
	}
	transaction := hex.EncodeToString(randomBytes(32))
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "hosted-mcp-authorize:"+client)
		registered := q.One("select registration_hash from orka.hosted_mcp_clients where id=$1 and $2=any(redirect_uris) for key share", client, redirect)
		if registered == nil || !a.Settings.hostedMCP.allowsClientRedirect(redirect, text(registered["registration_hash"])) {
			return nil
		}
		count := number(q.One("select count(*) as count from orka.hosted_mcp_authorizations where client_id=$1 and expires_at>now()", client)["count"])
		if !q.Require(count < 100, 429, "Too many active connection requests. Try again shortly.") {
			return nil
		}
		q.Exec(`insert into orka.hosted_mcp_authorizations(transaction_hash,client_id,redirect_uri,challenge,state,resource_uri,write_requested,expires_at)
			values($1,$2,$3,$4,$5,$6,$7,now()+interval '10 minutes')`, hostedMCPCredentialHash(transaction, resource != legacy), client, redirect, challenge, state, resource, writeRequested)
		return true
	})
	if err != nil {
		return nil, false, err
	}
	if result == nil {
		return writeHostedMCPOAuthError(w, 400, "invalid_client")
	}
	consentURL := a.Settings.DashboardURL + "/connections/authorize?transaction=" + transaction
	if !a.Settings.dashboardBridgeEnabled() {
		origin, err := canonicalOrigin(a.Settings.PublicURL)
		if err != nil {
			return nil, false, err
		}
		consentURL = origin + hostedMCPConsentPath + "?transaction=" + transaction
	}
	http.Redirect(w, r, consentURL, http.StatusSeeOther)
	return nil, true, nil
}

func hostedMCPForm(w http.ResponseWriter, r *http.Request) bool {
	r.Body = http.MaxBytesReader(w, r.Body, 8192)
	return strings.HasPrefix(r.Header.Get("Content-Type"), "application/x-www-form-urlencoded") && r.ParseForm() == nil
}

func hostedMCPNewTokens() (string, string) {
	return base64.RawURLEncoding.EncodeToString(randomBytes(32)), base64.RawURLEncoding.EncodeToString(randomBytes(32))
}

// A retry needs both the original bearer and the server's per-rotation key.
// A database snapshot alone cannot recover either issued token.
func hostedMCPRotatedTokens(key []byte, previous string) (string, string) {
	token := func(kind string) string {
		mac := hmac.New(sha256.New, key)
		mac.Write([]byte("hosted-mcp-rotation:" + kind + ":" + previous))
		return base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
	}
	return token("access"), token("refresh")
}

func (a *API) hostedMCPToken(w http.ResponseWriter, r *http.Request, legacy string) (any, bool, error) {
	if !hostedMCPForm(w, r) {
		return writeHostedMCPOAuthError(w, 400, "invalid_request")
	}
	form := r.PostForm
	clientParam := form.Get("client_id")
	resource, validResource := a.Settings.hostedMCP.requestedResource(form, legacy)
	validClientParam := validUUID(clientParam) || includes(a.Settings.hostedMCP.cimdURLs, clientParam)
	if !validResource || !validClientParam || form.Has("client_secret") || r.Header.Get("Authorization") != "" {
		return writeHostedMCPOAuthError(w, 400, "invalid_request")
	}
	scope := form.Get("scope")
	writeRequested, validScope := hostedMCPParseScope(scope)
	if !validScope || len(form["scope"]) > 1 {
		return writeHostedMCPOAuthError(w, 400, "invalid_scope")
	}
	client, err := a.lookupHostedMCPClientID(r.Context(), clientParam)
	if err != nil {
		return nil, false, err
	}
	if client == "" {
		return writeHostedMCPOAuthError(w, 400, "invalid_client")
	}
	standalone := resource != legacy
	var access, refresh string
	var issued any
	switch form.Get("grant_type") {
	case "authorization_code":
		code, verifier, redirect := form.Get("code"), form.Get("code_verifier"), form.Get("redirect_uri")
		if !validDigest(code) || !hostedMCPVerifier.MatchString(verifier) || !a.Settings.hostedMCP.allowsRedirect(redirect) {
			return writeHostedMCPOAuthError(w, 400, "invalid_grant")
		}
		challenge := sha256.Sum256([]byte(verifier))
		expected := base64.RawURLEncoding.EncodeToString(challenge[:])
		codeHash := hostedMCPCredentialHash(code, standalone)
		access, refresh = hostedMCPNewTokens()
		accessHash, refreshHash := hostedMCPCredentialHash(access, standalone), hostedMCPCredentialHash(refresh, standalone)
		issued, err = a.Store.transaction(r.Context(), func(q *Queries) any {
			pending := q.One(`select c.user_id,c.project_ids::text[] as project_ids,c.data_types,c.personal_cloud,c.challenge,c.write_requested,d.registration_hash,
				`+hostedMCPActiveProjectIDs+` as active_projects
				from orka.hosted_mcp_authorizations c join orka.hosted_mcp_clients d on d.id=c.client_id
				where c.code_hash=$1 and c.client_id=$3 and c.redirect_uri=$4
				and coalesce(c.resource_uri,$5)=$6 and c.expires_at>now() for update of c`,
				codeHash, a.Settings.hostedMCP.projectIDs, client, redirect, legacy, resource)
			if pending == nil || !a.Settings.hostedMCP.allowsClientRedirect(redirect, text(pending["registration_hash"])) ||
				subtle.ConstantTimeCompare([]byte(text(pending["challenge"])), []byte(expected)) != 1 {
				return nil
			}
			if writeRequested && !flag(pending["write_requested"]) {
				q.Check(errHostedMCPInvalidScope)
				return nil
			}
			types := stringsOf(pending["data_types"])
			updates, inbox, feedback, handoffs, cli := false, false, false, false, false
			if flag(pending["write_requested"]) && (scope == "" || writeRequested) {
				updates, inbox, feedback, handoffs, cli = a.hostedMCPAvailableWrites(q, text(pending["user_id"]), types, stringsOf(pending["active_projects"]), flag(pending["personal_cloud"]))
			}
			q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "hosted-mcp-connections:"+text(pending["user_id"]))
			count := number(q.One("select count(*) as count from orka.hosted_mcp_connections where user_id=$1 and revoked_at is null and expires_at>now()", pending["user_id"])["count"])
			if !q.Require(count < 100, 429, "Revoke an existing Orka connection before connecting another assistant") {
				return nil
			}
			return q.One(`with consumed as (delete from orka.hosted_mcp_authorizations where code_hash=$1 returning consented_at)
				insert into orka.hosted_mcp_connections(id,user_id,client_id,redirect_uri,project_ids,data_types,personal_cloud,
					access_hash,refresh_hash,access_expires_at,expires_at,consented_at,resource_uri,write_granted,write_access_hash)
				select $2,$3,$4,$5,$6::text[]::uuid[],$7,$8,$9,$10,now()+interval '15 minutes',now()+interval '30 days',consented_at,$11,$12,
					case when $12 then $9 end from consumed returning id,write_access_hash=access_hash as access_write`,
				codeHash, newID(), pending["user_id"], client, redirect, stringsOf(pending["project_ids"]),
				hostedMCPDataTypesForWrite(types, updates, flag(pending["personal_cloud"]), inbox, feedback, handoffs, cli), pending["personal_cloud"], accessHash, refreshHash, resource,
				updates || inbox || feedback || handoffs || cli)
		})
	case "refresh_token":
		presented := form.Get("refresh_token")
		if !hostedMCPChallenge.MatchString(presented) {
			return writeHostedMCPOAuthError(w, 400, "invalid_grant")
		}
		hash := hostedMCPCredentialHash(presented, standalone)
		issued, err = a.Store.transaction(r.Context(), func(q *Queries) any {
			q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "hosted-mcp-refresh:"+client)
			connection := q.One(`select c.id,c.user_id,c.redirect_uri,c.write_granted,c.data_types,c.personal_cloud,d.registration_hash,
				c.refresh_hash=$3 as current_refresh,c.refresh_hash,c.access_hash,c.write_access_hash=c.access_hash as access_write,
				case when c.refresh_retry_until>statement_timestamp() and least(c.expires_at,c.access_expires_at)>statement_timestamp()
					then c.refresh_retry_key end as retry_key,
				greatest(0,extract(epoch from c.access_expires_at-statement_timestamp())::int) as expires_in,
				`+hostedMCPActiveProjectIDs+` as active_projects
				from orka.hosted_mcp_connections c join orka.hosted_mcp_clients d on d.id=c.client_id
				where c.client_id=$1 and ((c.refresh_hash=$3 and c.expires_at>statement_timestamp())
					or c.id=(select connection_id from orka.hosted_mcp_refresh_history where refresh_hash=$3))
				and coalesce(c.resource_uri,$4)=$5 and c.revoked_at is null for update of c`,
				client, a.Settings.hostedMCP.projectIDs, hash, legacy, resource)
			if connection == nil {
				return nil
			}
			id := connection["id"]
			current := flag(connection["current_refresh"])
			if !current {
				key, _ := connection["retry_key"].([]byte)
				if len(key) != 0 {
					access, refresh = hostedMCPRotatedTokens(key, presented)
				}
				// Only the predecessor that produced the current pair can retry.
				if len(key) == 0 || connection["refresh_hash"] != hostedMCPCredentialHash(refresh, standalone) ||
					connection["access_hash"] != hostedMCPCredentialHash(access, standalone) {
					q.Exec(`update orka.hosted_mcp_connections set revoked_at=now(),refresh_retry_key=null,
						refresh_retry_until=null where id=$1`, id)
					return nil
				}
			}
			if !a.Settings.hostedMCP.allowsClientRedirect(text(connection["redirect_uri"]), text(connection["registration_hash"])) {
				return nil
			}
			if writeRequested && !flag(connection["write_granted"]) {
				q.Check(errHostedMCPInvalidScope)
				return nil
			}
			// Access can narrow without changing the original refresh grant.
			accessWrite := false
			if flag(connection["write_granted"]) && (scope == "" || writeRequested) {
				updates, inbox, feedback, handoffs, cli := a.hostedMCPAvailableWrites(q, text(connection["user_id"]), stringsOf(connection["data_types"]),
					stringsOf(connection["active_projects"]), flag(connection["personal_cloud"]))
				accessWrite = updates || inbox || feedback || handoffs || cli
			}
			if !current {
				if accessWrite != flag(connection["access_write"]) {
					q.Check(errHostedMCPInvalidScope)
					return nil
				}
				return connection
			}
			key := randomBytes(32)
			access, refresh = hostedMCPRotatedTokens(key, presented)
			accessHash, refreshHash := hostedMCPCredentialHash(access, standalone), hostedMCPCredentialHash(refresh, standalone)
			q.Exec("insert into orka.hosted_mcp_refresh_history(refresh_hash,connection_id) values($1,$2)", hash, id)
			// Bind the scope to this access token so older servers can still rotate read tokens.
			return q.One(`update orka.hosted_mcp_connections set access_hash=$2,refresh_hash=$3,
				write_access_hash=case when $4 then $2 end,
				refresh_retry_key=$5,refresh_retry_until=clock_timestamp()+interval '60 seconds',
				access_expires_at=least(expires_at,now()+interval '15 minutes') where id=$1
				returning id,write_access_hash=access_hash as access_write,extract(epoch from access_expires_at-now())::int as expires_in`, id, accessHash, refreshHash, accessWrite, key)
		})
	default:
		return writeHostedMCPOAuthError(w, 400, "unsupported_grant_type")
	}
	if errors.Is(err, errHostedMCPInvalidScope) {
		return writeHostedMCPOAuthError(w, 400, "invalid_scope")
	}
	if err != nil {
		return nil, false, err
	}
	if issued == nil {
		return writeHostedMCPOAuthError(w, 400, "invalid_grant")
	}
	expires := number(field(issued, "expires_in"))
	if form.Get("grant_type") == "authorization_code" {
		expires = 900
	}
	return Object{"access_token": access, "refresh_token": refresh, "token_type": "Bearer", "expires_in": expires, "scope": hostedMCPScopeFor(flag(field(issued, "access_write")))}, false, nil
}

func (a *API) hostedMCPRevoke(w http.ResponseWriter, r *http.Request) (any, bool, error) {
	if !hostedMCPForm(w, r) {
		return writeHostedMCPOAuthError(w, 400, "invalid_request")
	}
	clientParam := r.PostForm.Get("client_id")
	if !validUUID(clientParam) && !includes(a.Settings.hostedMCP.cimdURLs, clientParam) {
		return writeHostedMCPOAuthError(w, 400, "invalid_request")
	}
	client, err := a.lookupHostedMCPClientID(r.Context(), clientParam)
	if err != nil {
		return nil, false, err
	}
	if client == "" {
		w.WriteHeader(http.StatusOK)
		return nil, true, nil
	}
	token := r.PostForm.Get("token")
	_, err = a.Store.transaction(r.Context(), func(q *Queries) any {
		q.Exec(`update orka.hosted_mcp_connections c set revoked_at=now() where client_id=$1 and revoked_at is null and
			(access_hash in ($2,$3) or refresh_hash in ($2,$3) or exists(select 1 from orka.hosted_mcp_refresh_history h
			where h.connection_id=c.id and h.refresh_hash in ($2,$3)))`, client, hostedMCPCredentialHash(token, false), hostedMCPCredentialHash(token, true))
		return nil
	})
	if err == nil {
		w.WriteHeader(http.StatusOK)
	}
	return nil, true, err
}

func hostedMCPValidDataTypes(value any) []string {
	types := stringsOf(value)
	if len(types) == 0 || len(types) > len(hostedMCPDataTypes) || len(types) != len(array(value)) {
		return nil
	}
	for _, kind := range types {
		if !includes(hostedMCPDataTypes, kind) {
			return nil
		}
	}
	if includes(types, "session_tools") && !includes(types, "sessions") {
		return nil
	}
	if includes(types, hostedMCPInboxManage) && !includes(types, hostedMCPInboxType) {
		return nil
	}
	if includes(types, hostedMCPWriteType) && !includes(types, "context") {
		return nil
	}
	if (includes(types, hostedMCPMemoryUpdatesType) || includes(types, hostedMCPPrivateWritesType)) && !includes(types, hostedMCPWriteType) {
		return nil
	}
	if includes(types, handoffMCPWrite) && !includes(types, handoffMCPRead) {
		return nil
	}
	if includes(types, hostedMCPCLILogin) && !hostedMCPCLIReadable(types) || includes(types, hostedMCPCLIWrites) && !includes(types, hostedMCPCLILogin) {
		return nil
	}
	return unique(types)
}

// hostedMCPCLIReadable reports whether a CLI sign-in could read any kind:
// context, skills, or sessions with their tool records.
func hostedMCPCLIReadable(types []string) bool {
	return includes(types, "context") || includes(types, "skills") || includes(types, "sessions") && includes(types, "session_tools")
}

// hostedMCPCLINeedsReadable is what consent says, in both editions, to a user
// who chose CLI sign-in without a kind it could read.
const hostedMCPCLINeedsReadable = "To sign in the thencee CLI, also choose memories, skills, or sessions with their tool calls."

// hostedMCPProjectRows selects a member's active projects with their sources,
// for a condition that follows it.
const hostedMCPProjectRows = `select p.id,p.name,m.role,` + knowledgeRoleColumn + ` as "knowledgeRole",coalesce((select jsonb_agg(jsonb_build_object('id',s.id,'name',s.name)
	order by s.name,s.id) from orka.project_sources s where s.project_id=p.id and s.removed_at is null),'[]'::jsonb) as sources
	from orka.projects p join orka.members m on m.project_id=p.id
	left join orka.hosted_mcp_project_access h on h.project_id=p.id
	where m.user_id=$1 and p.archived_at is null and p.deleted_at is null and `

// hostedMCPProjects lists the projects with Hosted MCP on, which consent offers.
func (a *API) hostedMCPProjects(q *Queries, user string, allowed []string) []Object {
	return q.Rows(hostedMCPProjectRows+`coalesce(h.enabled,p.id=any($2::text[]::uuid[])) order by p.name,p.id`, user, allowed)
}

func (a *API) setHostedMCPProjectAccess(r *http.Request, user, project string, enabled bool) (any, error) {
	return a.Store.transaction(r.Context(), func(q *Queries) any {
		// A project owner controls availability. Inactive projects cannot be changed.
		owner := q.One(`select p.id from orka.projects p join orka.members m on m.project_id=p.id
			where p.id=$1 and m.user_id=$2 and m.role='owner' and p.archived_at is null and p.deleted_at is null
			for update of p,m`, project, user)
		if !q.Require(owner != nil, 403, "Only an active project owner can change Hosted MCP access") {
			return nil
		}
		q.Exec(`insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,$2,clock_timestamp())
			on conflict(project_id) do update set enabled=excluded.enabled,changed_at=excluded.changed_at
			where hosted_mcp_project_access.enabled is distinct from excluded.enabled`, project, enabled)
		return Object{"enabled": enabled}
	})
}

// hostedMCPGrantable reports whether user may give a connection each of
// projects, given in lowercase: an active project they belong to whose Owner
// lets assistants reach it.
func (a *API) hostedMCPGrantable(q *Queries, user string, projects []string) bool {
	available := map[string]bool{}
	for _, project := range a.hostedMCPProjects(q, user, a.Settings.hostedMCP.projectIDs) {
		available[text(project["id"])] = true
	}
	for _, project := range projects {
		if !available[project] {
			return false
		}
	}
	return true
}

func hostedMCPProjectList(q *Queries, list any) []string {
	listed := array(list)
	if !q.Require(listed != nil, 400, "Invalid project list") ||
		!q.Require(len(listed) <= selfHostedMCPProjectLimit, 400, fmt.Sprintf("Choose up to %d team projects for this connection", selfHostedMCPProjectLimit)) {
		return nil
	}
	projects := make([]string, 0, len(listed))
	for _, value := range listed {
		project := strings.ToLower(text(value))
		if !q.Require(validUUID(project) && !includes(projects, project), 400, "Invalid project list") {
			return nil
		}
		projects = append(projects, project)
	}
	return projects
}

// updateHostedMCPConnectionProjects replaces the team projects of user's
// connection with the complete list they confirmed, checks it as consent does
// and consents again to every listed project. A project turned off and on
// again since consent is active only once it is listed here, so re-enabling
// still needs fresh consent. It returns the stored list.
func (a *API) updateHostedMCPConnectionProjects(q *Queries, user, id string, list, expected any) []string {
	projects := hostedMCPProjectList(q, list)
	if projects == nil {
		return nil
	}
	connection := q.One(`select c.revoked_at is null and c.expires_at>now() as live,c.personal_cloud,c.data_types,c.redirect_uri,d.registration_hash,`+hostedMCPActiveProjectIDs+` as projects
		from orka.hosted_mcp_connections c join orka.hosted_mcp_clients d on d.id=c.client_id
		where c.id=$1 and c.user_id=$3 for update of c`, id, a.Settings.hostedMCP.projectIDs, user)
	if !q.Require(connection != nil, 404, "Connection unavailable") {
		return nil
	}
	// Assistants and thencee can't use a connection whose client callback the
	// server no longer allows, so it has ended too.
	live := flag(connection["live"]) && a.Settings.hostedMCP.allowsClientRedirect(text(connection["redirect_uri"]), text(connection["registration_hash"]))
	if !q.Require(live, 409, "This connection has ended. Connect the assistant again.") {
		return nil
	}
	if expected != nil {
		before := hostedMCPProjectList(q, expected)
		if before == nil {
			return nil
		}
		current := stringsOf(connection["projects"])
		slices.Sort(before)
		slices.Sort(current)
		if !q.Require(slices.Equal(before, current), 409, "The connection’s projects changed. Review them and try again.") {
			return nil
		}
	}
	types := stringsOf(connection["data_types"])
	feedbackOnly := len(types) == 1 && types[0] == hostedMCPFeedbackType
	if !q.Require(len(projects) > 0 || flag(connection["personal_cloud"]) || feedbackOnly, 400, "Choose at least one project, or revoke the connection") {
		return nil
	}
	if includes(types, hostedMCPWriteType) && !q.Require(len(projects) > 0, 400, "Choose at least one team project to allow updates") {
		return nil
	}
	if !q.Require(a.hostedMCPGrantable(q, user, projects), 400, "Project is unavailable for hosted MCP") {
		return nil
	}
	q.Exec("update orka.hosted_mcp_connections set project_ids=$3::text[]::uuid[],consented_at=transaction_timestamp() where id=$1 and user_id=$2", id, user, projects)
	return projects
}

func hostedMCPOwnedProjects(q *Queries, user string, configured []string) []Object {
	return q.Rows(`select p.id,p.name,coalesce(h.enabled,p.id=any($2::text[]::uuid[])) as enabled
		from orka.projects p join orka.members m on m.project_id=p.id
		left join orka.hosted_mcp_project_access h on h.project_id=p.id
		where m.user_id=$1 and m.role='owner' and p.archived_at is null and p.deleted_at is null
		order by p.name,p.id`, user, configured)
}

func (a *API) hostedMCPDashboard(w http.ResponseWriter, r *http.Request, user, path string) (any, bool, error) {
	config := a.Settings.hostedMCP
	// A desktop session may read its own account's connections. Consent and
	// every change stay with the Dashboard.
	desktopRead := path == hostedMCPConnectionsPath && r.Method == http.MethodGet
	if config == nil || !fromDashboard(r) && !desktopRead {
		return nil, false, &HTTPError{Status: 404, Message: "Not found"}
	}
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, false, err
	}
	legacy := origin + hostedMCPPath
	if path == hostedMCPConnectionsPath {
		if r.Method == http.MethodGet {
			result, err := a.Store.read(r.Context(), func(q *Queries) any {
				rows := q.Rows(`select c.id,d.name as "clientName",c.redirect_uri,d.registration_hash,`+hostedMCPActiveProjectIDs+` as "projectIds",c.data_types as "dataTypes",
					c.write_granted,c.write_access_hash=c.access_hash and c.access_expires_at>now() as access_write,
					c.personal_cloud as "personalCloud",c.created_at as "createdAt",c.expires_at as "expiresAt",c.last_used_at as "lastUsedAt",
					c.expires_at<=now() as "mcpExpired",coalesce(c.resource_uri,$3) as resource
					from orka.hosted_mcp_connections c join orka.hosted_mcp_clients d on d.id=c.client_id
					where c.user_id=$1 and `+hostedMCPListedConnection+` order by c.created_at desc limit 100`, user, config.projectIDs, legacy)
				personalAvailable := privateCloudMCPRead(q, user)
				logins := cliLoginsByConnection(q, user)
				for _, row := range rows {
					uri := text(row["redirect_uri"])
					types, projects := a.offeredTypes(stringsOf(row["dataTypes"])), stringsOf(row["projectIds"])
					writeGranted := flag(row["write_granted"]) &&
						config.allowsClientRedirect(uri, text(row["registration_hash"])) && config.resourceAllowed(text(row["resource"]), legacy)
					updates := writeGranted && a.hostedMCPManagedWrites() && hostedMCPWriteEligible(types, projects)
					inbox := writeGranted && hostedMCPInboxWriteEligible(types, projects, personalAvailable && flag(row["personalCloud"]))
					feedback := writeGranted && a.Settings.dashboardBridgeEnabled() && includes(types, hostedMCPFeedbackType)
					handoffs := writeGranted && a.Settings.dashboardBridgeEnabled() && hostedMCPHandoffWriteEligible(types, projects, personalAvailable && flag(row["personalCloud"]))
					cli := writeGranted && a.hostedMCPCLIWriteEligible(types, projects, personalAvailable && flag(row["personalCloud"]))
					row["writeGranted"] = updates || inbox || feedback || handoffs || cli
					row["writeAllowed"] = flag(row["writeGranted"]) && flag(row["access_write"])
					row["dataTypes"] = hostedMCPDataTypesForWrite(types, updates, personalAvailable && flag(row["personalCloud"]), inbox, feedback, handoffs, cli)
					// A sign-in saves through its own routes, so its write is the live
					// grant's, without the endpoint or destination checks above.
					signInWrites := config.cliWrites(row, types)
					cliLogins := []any{}
					for _, login := range logins[text(row["id"])] {
						login["write"] = flag(login["write"]) && signInWrites
						cliLogins = append(cliLogins, login)
					}
					row["cliLogins"] = cliLogins
					delete(row, "access_write")
					delete(row, "write_granted")
					callback, _ := parseHTTPURL(uri)
					if callback != nil {
						row["redirectHost"] = callback.Host()
					}
					row["clientName"] = config.clientLabel(text(row["clientName"]), uri)
					delete(row, "redirect_uri")
					delete(row, "registration_hash")
				}
				projects := hostedMCPOwnedProjects(q, user, config.projectIDs)
				// While sign-in is off, the sign-ins stay listed so they can be signed out.
				// "projects" lists those a connection's owner can choose for it.
				return Object{"items": rows, "serverUrl": config.serverURL(legacy), "ownedProjects": projects, "cliLoginAvailable": a.cliLoginEnabled(),
					"projects": a.hostedMCPProjects(q, user, config.projectIDs)}
			})
			return result, false, err
		}
		if r.Method == http.MethodPost {
			input, err := readHostedMCPInput(w, r)
			id := text(input["id"])
			if err != nil || !validUUID(id) {
				return nil, false, bad("Invalid connection action")
			}
			switch text(input["action"]) {
			case "set_project_access":
				enabled, ok := input["enabled"].(bool)
				if !ok {
					return nil, false, bad("Invalid project access")
				}
				result, err := a.setHostedMCPProjectAccess(r, user, id, enabled)
				return result, false, err
			case "revoke_cli_login":
				result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
					if !revokeCLILogin(q, user, id) {
						return nil
					}
					return Object{"revoked": true}
				})
				return result, false, err
			case "update_projects":
				expected, supplied := input["expectedProjectIds"]
				if supplied && expected == nil {
					return nil, false, bad("Invalid project list")
				}
				result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
					return Object{"projectIds": a.updateHostedMCPConnectionProjects(q, user, id, input["projectIds"], expected)}
				})
				return result, false, err
			case "revoke":
			default:
				return nil, false, bad("Invalid connection action")
			}
			result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
				changed := q.Exec("update orka.hosted_mcp_connections set revoked_at=coalesce(revoked_at,now()) where id=$1 and user_id=$2", id, user)
				if !q.Require(changed == 1, 404, "Connection unavailable") {
					return nil
				}
				return Object{"revoked": true}
			})
			return result, false, err
		}
		return nil, false, &HTTPError{Status: 405, Message: "Method not allowed"}
	}
	if r.Method == http.MethodGet {
		transaction := r.URL.Query().Get("transaction")
		if !validDigest(transaction) {
			return nil, false, bad("Invalid connection request")
		}
		_, email, _ := a.verifiedAccount(r)
		result, err := a.Store.read(r.Context(), func(q *Queries) any {
			pending := q.One(`select c.name,c.registration_hash,a.redirect_uri,a.write_requested,coalesce(a.resource_uri,$3) as resource
				from orka.hosted_mcp_authorizations a join orka.hosted_mcp_clients c on c.id=a.client_id
				where a.transaction_hash in ($1,$2) and a.expires_at>now() and a.code_hash is null`,
				hostedMCPCredentialHash(transaction, false), hostedMCPCredentialHash(transaction, true), legacy)
			uri := text(pending["redirect_uri"])
			resource := text(pending["resource"])
			if !q.Require(pending != nil && config.allowsClientRedirect(uri, text(pending["registration_hash"])) && config.resourceAllowed(resource, legacy), 404, "Connection request expired") {
				return nil
			}
			callback, _ := parseHTTPURL(uri)
			projects := a.hostedMCPProjects(q, user, config.projectIDs)
			writeRequested := flag(pending["write_requested"])
			personal := privateCloudMCPRead(q, user)
			destination := personal || len(projects) > 0
			return Object{"clientName": config.clientLabel(text(pending["name"]), uri), "redirectHost": callback.Host(), "accountEmail": email, "resource": resource,
				"projects": projects, "personalCloud": personal, "writeRequested": writeRequested,
				"dataTypes": hostedMCPDataTypesForWrite(a.offeredTypes(hostedMCPDataTypes), writeRequested && len(projects) > 0, personal,
					writeRequested && destination, writeRequested, writeRequested && destination, writeRequested && destination)}
		})
		return result, false, err
	}
	if r.Method != http.MethodPost {
		return nil, false, &HTTPError{Status: 405, Message: "Method not allowed"}
	}
	input, err := readHostedMCPInput(w, r)
	transaction, decision := text(input["transaction"]), text(input["decision"])
	if err != nil || !validDigest(transaction) || !includes([]string{"approve", "deny"}, decision) {
		return nil, false, bad("Invalid connection decision")
	}
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		pending := q.One(`select a.transaction_hash,a.redirect_uri,a.state,a.write_requested,coalesce(a.resource_uri,$3) as resource,c.registration_hash
			from orka.hosted_mcp_authorizations a join orka.hosted_mcp_clients c on c.id=a.client_id
			where a.transaction_hash in ($1,$2) and a.expires_at>now() and a.code_hash is null for update of a`,
			hostedMCPCredentialHash(transaction, false), hostedMCPCredentialHash(transaction, true), legacy)
		uri := text(pending["redirect_uri"])
		resource := text(pending["resource"])
		if !q.Require(pending != nil && config.allowsClientRedirect(uri, text(pending["registration_hash"])) && config.resourceAllowed(resource, legacy), 404, "Connection request expired") {
			return nil
		}
		callback, _ := url.Parse(uri)
		params := callback.Query()
		params.Set("state", text(pending["state"]))
		params.Set("iss", origin+hostedMCPIssuerPath)
		if decision == "deny" {
			q.Exec("delete from orka.hosted_mcp_authorizations where transaction_hash=$1", pending["transaction_hash"])
			if !includes(config.redirectURIs, uri) {
				return Object{"redirectUrl": a.Settings.DashboardURL + "/connections"}
			}
			params.Set("error", "access_denied")
		} else {
			projects, types, personal := stringsOf(input["projectIds"]), hostedMCPValidDataTypes(input["dataTypes"]), flag(input["personalCloud"])
			feedbackOnly := len(types) == 1 && types[0] == hostedMCPFeedbackType
			if chosen := stringsOf(input["dataTypes"]); config.cliLogin && includes(chosen, hostedMCPCLILogin) && !q.Require(hostedMCPCLIReadable(chosen), 400, hostedMCPCLINeedsReadable) {
				return nil
			}
			if !q.Require(types != nil && (personal || len(projects) > 0 || feedbackOnly) && len(projects) <= 100 && len(projects) == len(array(input["projectIds"])), 400, "Choose at least one audience and data type") {
				return nil
			}
			if !q.Require(len(a.offeredTypes(types)) == len(types), 400, "thencee CLI sign-in is unavailable on this service") {
				return nil
			}
			if (includes(types, hostedMCPWriteType) || includes(types, hostedMCPInboxManage) || includes(types, hostedMCPFeedbackType) ||
				includes(types, handoffMCPWrite) || includes(types, hostedMCPCLIWrites)) &&
				!q.Require(flag(pending["write_requested"]), 400, "The client did not request write access") {
				return nil
			}
			if includes(types, hostedMCPWriteType) && !q.Require(len(projects) > 0, 400, "Choose at least one team project to allow updates") {
				return nil
			}
			if includes(types, hostedMCPPrivateWritesType) && !q.Require(personal, 400, "Choose Only me items to allow Only me saves") {
				return nil
			}
			if personal && !q.Require(privateCloudMCPRead(q, user), 409, "MCP access to your Only me items is paused") {
				return nil
			}
			for index, project := range projects {
				projects[index] = strings.ToLower(project)
			}
			if !q.Require(a.hostedMCPGrantable(q, user, projects), 403, "Project is unavailable for hosted MCP") {
				return nil
			}
			code := hex.EncodeToString(randomBytes(32))
			// Keep empty arrays distinct from SQL NULL on a personal-only grant.
			q.Exec(`update orka.hosted_mcp_authorizations set code_hash=$2,user_id=$3,project_ids=$4::text[]::uuid[],data_types=$5,
				personal_cloud=$6,consented_at=transaction_timestamp(),expires_at=now()+interval '2 minutes' where transaction_hash=$1`,
				pending["transaction_hash"], hostedMCPCredentialHash(code, resource != legacy), user, append([]string{}, unique(projects)...), types, personal)
			params.Set("code", code)
		}
		callback.RawQuery = params.Encode()
		return Object{"redirectUrl": callback.String()}
	})
	return result, false, err
}

func readHostedMCPInput(w http.ResponseWriter, r *http.Request) (Object, error) {
	raw, err := readBytes(w, r, 16384)
	if err != nil {
		return nil, err
	}
	decoded, err := decode(raw)
	if err != nil {
		return nil, err
	}
	input := object(decoded)
	if input == nil {
		return nil, bad("Expected a JSON object")
	}
	return input, nil
}

func (s *Store) cleanupHostedMCP(ctx context.Context) error {
	_, err := s.transaction(ctx, func(q *Queries) any {
		q.Exec(`delete from orka.hosted_mcp_authorizations where transaction_hash in
			(select transaction_hash from orka.hosted_mcp_authorizations where expires_at<=now() order by expires_at limit 500 for update skip locked)`)
		q.Exec(`update orka.hosted_mcp_connections set refresh_retry_key=null,refresh_retry_until=null where id in
			(select id from orka.hosted_mcp_connections where refresh_retry_until<=now()
			order by refresh_retry_until limit 500 for update skip locked)`)
		// A connection whose MCP access ran out stays while its thencee sign-ins
		// last, and while a ticket it issued can still be exchanged.
		q.Exec(`delete from orka.hosted_mcp_connections where id in
			(select c.id from orka.hosted_mcp_connections c where c.revoked_at<=now()-interval '1 day' or c.expires_at<=now() and
			(c.revoked_at is not null or not exists(select 1 from orka.cli_credentials k where k.connection_id=c.id and k.revoked_at is null and k.expires_at>now())
			and not exists(select 1 from orka.cli_tickets t where t.connection_id=c.id and t.consumed_at is null and t.expires_at>now()))
			order by c.expires_at limit 500 for update skip locked)`)
		q.Exec(`delete from orka.cli_credentials where id in
			(select id from orka.cli_credentials where expires_at<=now()-interval '1 day' or revoked_at<=now()-interval '1 day'
			order by expires_at limit 500 for update skip locked)`)
		q.Exec(`delete from orka.cli_tickets where ticket_hash in
			(select ticket_hash from orka.cli_tickets where expires_at<=now()-interval '1 day' order by expires_at limit 500 for update skip locked)`)
		q.Exec(`delete from orka.hosted_mcp_clients where id in
			(select d.id from orka.hosted_mcp_clients d where d.last_registered_at<now()-interval '90 days'
			and not exists(select 1 from orka.hosted_mcp_authorizations a where a.client_id=d.id)
			and not exists(select 1 from orka.hosted_mcp_connections c where c.client_id=d.id)
			order by d.last_registered_at limit 500 for update skip locked)`)
		return nil
	})
	return err
}
