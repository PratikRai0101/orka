package server

import (
	"context"
	"net/http"
	"regexp"
	"slices"
	"strings"
)

// cliGrant is what a thencee CLI credential may do. It is computed from the
// issuing Hosted MCP connection on every request, so a narrower connection
// narrows the CLI at once.
type cliGrant struct {
	hostedMCPGrant
	credentialID, expiresAt string
}

type cliGrantKey struct{}

// reads reports whether the CLI may read a kind. Synced session files hold
// tool records, so reading sessions also needs session tools.
func (g *cliGrant) reads(kind string) bool {
	if kind == "session" {
		return g.allowsSessionTools()
	}
	return g.allows(kind)
}

// writes reports whether the CLI may save a kind. It saves only what it can
// read, because a retry, an update or a reconcile reads the saved item back.
func (g *cliGrant) writes(kind string) bool {
	return g.write && g.reads(kind)
}

// privateKinds lists the Only me kinds a request may read, or save when write
// is set. Without a grant it lists every kind. The list is never nil, so the
// kind=any filter matches no kind, rather than every kind, when it is empty.
func (g *cliGrant) privateKinds(write bool) []string {
	kinds := []string{}
	for _, kind := range hostedMCPPrivateKinds {
		if g == nil || write && g.writes(kind) || !write && g.reads(kind) {
			kinds = append(kinds, kind)
		}
	}
	return kinds
}

func (g *cliGrant) includesProject(project string) bool {
	return slices.ContainsFunc(g.projects, func(id string) bool { return strings.EqualFold(id, project) })
}

func (g *cliGrant) view() Object {
	projects := g.projects
	if projects == nil {
		projects = []string{}
	}
	return Object{"connectionId": g.connectionID, "clientName": g.clientName, "projectIds": projects,
		"personal": g.personal, "kinds": g.privateKinds(false), "write": g.write}
}

func cliGrantFrom(ctx context.Context) *cliGrant {
	grant, _ := ctx.Value(cliGrantKey{}).(*cliGrant)
	return grant
}

// cliCaller returns the grant when this request is a CLI acting for user.
// Checks made for another member are not narrowed.
func (q *Queries) cliCaller(user string) *cliGrant {
	if q.ctx == nil {
		return nil
	}
	if grant := cliGrantFrom(q.ctx); grant != nil && strings.EqualFold(grant.user, user) {
		return grant
	}
	return nil
}

// asAccount computes access for the account itself until the returned function
// runs. Checks that judge a member's standing in the project use it, so a CLI
// grant neither changes whose dispute counts nor rewrites shared state. The
// session handoff uses it to lift, for its read, the rule that sessions need
// session tools, and checks the grant's kinds itself.
func (q *Queries) asAccount() func() {
	saved := q.ctx
	if saved == nil || cliGrantFrom(saved) == nil {
		return func() {}
	}
	q.ctx = context.WithValue(saved, cliGrantKey{}, (*cliGrant)(nil))
	return func() { q.ctx = saved }
}

// capAccess narrows a member's access to what the CLI may do with the
// resource's kind. The Owner and member rules still apply underneath.
func (g *cliGrant) capAccess(r, access Object) Object {
	kind := policyClass(r)
	capped := clone(access)
	capped["canShare"] = false
	if !g.writes(kind) {
		capped["create"] = "hidden"
		if accessRanks[text(capped["mode"])] > accessRanks["read"] {
			capped["mode"] = "read"
		}
	}
	if !g.reads(kind) {
		capped["mode"] = "hidden"
	}
	return capped
}

func cliNotGranted(message string) error {
	return &HTTPError{Status: 403, Code: "not_granted", Message: message}
}

// cliWithoutPersonal refuses a CLI request that needs the Only me items.
func cliWithoutPersonal() error {
	return cliNotGranted("This thencee sign-in doesn't include Only me items.")
}

// cliSavesPrivate refuses a CLI that may not save or delete this kind of Only me item.
func (q *Queries) cliSavesPrivate(user, kind string) bool {
	cli := q.cliCaller(user)
	return cli == nil || q.RequireCode(cli.writes(kind), 403, "not_granted", "This thencee sign-in can't save this kind of item.")
}

// cliDevicePlatforms maps the platform a thencee device registers with to the
// public name teammates see in presence.
var cliDevicePlatforms = map[string]string{"macos": "Mac", "linux": "Linux", "windows": "Windows"}

// cliGovernanceActions are the governance actions a CLI may call, and whether
// each needs write access. Deciding and every policy action stay with people.
var cliGovernanceActions = map[string]bool{"catalog": false, "requests": false, "request": false, "installation": false,
	"read-notification": false, "submit": true}

// thencee reads the Only me settings, and a writing sign-in may change capture
// there. privateCloudSettings refuses allowMcpRead, and asks for the Only me
// items before it records the notice or widens capture.
var (
	cliBlobPath    = regexp.MustCompile(`^/v2/blobs/[^/]+/[^/]+$`)
	cliReadRoutes  = []string{"/v2/projects", "/v2/projects/capabilities", "/v2/profile", "/v2/sync/pull", cliCredentialPath, privateCloudSettingsPath, syncReceiptsPath}
	cliPostRoutes  = []string{"/v2/devices", "/v2/presence", "/v2/governance/action", cliHandoffPath, syncReportPath}
	cliWriteRoutes = []string{"/v2/sync/push", "/v2/sharing/selected", "/v2/sharing/selected/reconcile", "/v2/sessions/copy",
		"/v2/sessions/resolve", "/v2/sessions/reconcile", teamSessionBlobsPath, privateCloudSettingsPath}
)

// cliRoute reports whether a CLI credential may call a route, and what it
// needs: write access, or the Only me items. Every other route is refused.
func cliRoute(method, path string) (allowed, write, personal bool) {
	item := privateCloudID(path) != ""
	switch {
	case method == http.MethodGet && (path == privateCloudItemsPath || item):
		return true, false, true
	case method == http.MethodGet:
		return includes(cliReadRoutes, path) || cliBlobPath.MatchString(path), false, false
	case method == http.MethodPost && includes(cliPostRoutes, path):
		return true, false, false
	case method == http.MethodPost && path == blobLinksPath:
		return true, false, false
	case method == http.MethodPost && (path == privateCloudItemsPath || path == privateCloudProjectsPath):
		return true, true, true
	case method == http.MethodPost && includes(cliWriteRoutes, path), method == http.MethodPut && cliBlobPath.MatchString(path):
		return true, true, false
	case method == http.MethodDelete && item:
		return true, true, true
	case method == http.MethodDelete:
		return path == cliCredentialPath, false, false
	}
	return false, false, false
}

// allowedRoute applies the route list and the grant's write and Only me limits.
func (g *cliGrant) allowedRoute(method, path string) error {
	allowed, write, personal := cliRoute(method, path)
	switch {
	case !allowed:
		return &HTTPError{Status: 403, Code: "cli_route_unavailable", Message: "thencee can't use this request."}
	case write && !g.write:
		return cliNotGranted("This thencee sign-in is read-only.")
	case personal && !g.personal:
		return cliWithoutPersonal()
	}
	return nil
}
