package server

import (
	"context"
	"crypto/ed25519"
	"encoding/json"
	"net/http"
)

const dashboardAccessPath = "/v2/dashboard/access"

// managedAdminEmail is the Dashboard's permanent owner. Orka Cloud's managed
// build sets it in staff_managed.go, which the public export leaves out.
var managedAdminEmail string

// isDashboardOwner reports whether email belongs to the Dashboard's permanent
// owner. An unset owner matches nobody, not even an account without an email.
func isDashboardOwner(email string) bool {
	return managedAdminEmail != "" && email == managedAdminEmail
}

type dashboardLevel string

const (
	dashboardNone   dashboardLevel = "none"
	dashboardView   dashboardLevel = "view"
	dashboardManage dashboardLevel = "manage"
)

func (level dashboardLevel) rank() int {
	switch level {
	case dashboardNone:
		return 0
	case dashboardView:
		return 1
	case dashboardManage:
		return 2
	default:
		return -1
	}
}

func (level dashboardLevel) allows(required dashboardLevel) bool {
	return level.rank() >= required.rank()
}

type dashboardPermissions struct {
	Releases dashboardLevel `json:"releases"`
	Health   dashboardLevel `json:"health"`
	Manage   dashboardLevel `json:"manage"`
	Metrics  dashboardLevel `json:"metrics"`
}

var dashboardNoPermissions = dashboardPermissions{Releases: dashboardNone, Health: dashboardNone, Manage: dashboardNone, Metrics: dashboardNone}
var dashboardOwnerPermissions = dashboardPermissions{Releases: dashboardManage, Health: dashboardManage, Manage: dashboardManage, Metrics: dashboardView}

func (p dashboardPermissions) allows(other dashboardPermissions) bool {
	return p.Releases.allows(other.Releases) && p.Health.allows(other.Health) && p.Manage.allows(other.Manage) && p.Metrics.allows(other.Metrics)
}

func (p dashboardPermissions) valid() bool {
	return p.Releases.rank() >= 0 && p.Health.rank() >= 0 && p.Manage.rank() >= 0 &&
		(p.Metrics == dashboardNone || p.Metrics == dashboardView)
}

type dashboardPerson struct {
	Email       string               `json:"email"`
	Permissions dashboardPermissions `json:"permissions"`
	Owner       bool                 `json:"owner"`
	Editable    bool                 `json:"editable"`
}

func (actor dashboardPerson) canEdit(email string, permissions dashboardPermissions) bool {
	return !isDashboardOwner(email) && email != actor.Email &&
		actor.Permissions.Manage.allows(dashboardManage) && actor.Permissions.allows(permissions)
}

func dashboardGrant(row Object) dashboardPermissions {
	if row == nil {
		return dashboardNoPermissions
	}
	return dashboardPermissions{
		Releases: dashboardLevel(text(row["releases"])),
		Health:   dashboardLevel(text(row["health"])),
		Manage:   dashboardLevel(text(row["manage"])),
		Metrics:  dashboardLevel(text(row["metrics"])),
	}
}

func dashboardPermissionsForEmail(q *Queries, email string) dashboardPermissions {
	switch {
	case isDashboardOwner(email):
		return dashboardOwnerPermissions
	case email == "":
		return dashboardNoPermissions
	default:
		return dashboardGrant(q.One("select releases, health, manage, metrics from orka.dashboard_access_grants where email = $1", email))
	}
}

func (a *API) readDashboardPermissions(ctx context.Context, email string) (dashboardPermissions, error) {
	var permissions dashboardPermissions
	_, err := a.Store.read(ctx, func(q *Queries) any {
		permissions = dashboardPermissionsForEmail(q, email)
		return nil
	})
	return permissions, err
}

func lockDashboardAccessForRead(q *Queries) Object {
	return q.One("select revision from orka.dashboard_access_control where singleton for share")
}

func (a *API) dashboardAccess(w http.ResponseWriter, r *http.Request) (any, error) {
	if a.Settings.Mode != "cloud" || !fromDashboard(r) || !includes([]string{http.MethodGet, http.MethodPost}, r.Method) {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	_, email, err := a.verifiedAccount(r)
	if err != nil {
		return nil, err
	}
	detailed := r.URL.RawQuery == "people=1"
	if r.URL.RawQuery != "" && !detailed {
		return nil, bad("Invalid Dashboard access query.")
	}
	if r.Method == http.MethodGet {
		if !detailed {
			return a.Store.read(r.Context(), func(q *Queries) any {
				return a.dashboardAccessState(email, dashboardPermissionsForEmail(q, email))
			})
		}
		return a.Store.transaction(r.Context(), func(q *Queries) any {
			control := lockDashboardAccessForRead(q)
			actor := dashboardPerson{Email: email, Permissions: dashboardPermissionsForEmail(q, email)}
			if !q.Require(actor.Permissions.Manage.allows(dashboardView), http.StatusForbidden, "Dashboard access administration is restricted.") {
				return nil
			}
			return a.dashboardPeopleState(q, actor, number(control["revision"]))
		})
	}

	permissions, err := a.readDashboardPermissions(r.Context(), email)
	if err != nil {
		return nil, err
	}
	if !permissions.Manage.allows(dashboardManage) {
		return nil, &HTTPError{Status: http.StatusForbidden, Message: "Manage access is required to change Dashboard permissions."}
	}
	raw, err := readBytes(w, r, 2048)
	if err != nil {
		return nil, err
	}
	var input struct {
		Revision    *int64 `json:"revision"`
		Email       string `json:"email"`
		Permissions struct {
			dashboardPermissions
			Metrics json.RawMessage `json:"metrics"`
		} `json:"permissions"`
	}
	if !decodeStrictJSON(raw, &input) || input.Revision == nil || *input.Revision < 0 {
		return nil, bad("Check the Dashboard access settings and try again.")
	}
	requested := input.Permissions.dashboardPermissions
	updatesMetrics := input.Permissions.Metrics != nil
	if updatesMetrics {
		if json.Unmarshal(input.Permissions.Metrics, &requested.Metrics) != nil {
			return nil, bad("Check the Dashboard access settings and try again.")
		}
	} else {
		requested.Metrics = dashboardNone
	}
	if !requested.valid() {
		return nil, bad("Check the Dashboard access settings and try again.")
	}
	target, err := normalizeInvitationEmail(input.Email)
	if err != nil {
		return nil, err
	}
	return a.Store.transaction(r.Context(), func(q *Queries) any {
		control := q.One("select revision from orka.dashboard_access_control where singleton for update")
		actor := dashboardPerson{Email: email, Permissions: dashboardPermissionsForEmail(q, email)}
		if !q.Require(actor.Permissions.Manage.allows(dashboardManage), http.StatusForbidden, "Manage access is required to change Dashboard permissions.") {
			return nil
		}
		current := dashboardPermissionsForEmail(q, target)
		if !updatesMetrics {
			requested.Metrics = current.Metrics
		}
		if !q.Require(actor.canEdit(target, current) && actor.Permissions.allows(requested),
			http.StatusForbidden, "You can't change these Dashboard permissions.") {
			return nil
		}
		revision := number(control["revision"])
		if !q.RequireCode(revision == *input.Revision, http.StatusConflict, "dashboard_access_conflict", "Dashboard access changed. Refresh the page and try again.") {
			return nil
		}
		if current != requested {
			saveDashboardGrant(q, target, requested)
			revision++
			q.Exec("update orka.dashboard_access_control set revision = $1 where singleton", revision)
		}
		state := a.dashboardPeopleState(q, actor, revision)
		state["legacyAccessChanged"] = current.Releases != requested.Releases ||
			current.Health != requested.Health || current.Manage != requested.Manage
		return state
	})
}

func saveDashboardGrant(q *Queries, email string, permissions dashboardPermissions) {
	if permissions == dashboardNoPermissions {
		q.Exec("delete from orka.dashboard_access_grants where email = $1", email)
		return
	}
	q.Exec(`insert into orka.dashboard_access_grants(email, releases, health, manage, metrics) values ($1, $2, $3, $4, $5)
		on conflict (email) do update set releases = excluded.releases, health = excluded.health, manage = excluded.manage, metrics = excluded.metrics`,
		email, permissions.Releases, permissions.Health, permissions.Manage, permissions.Metrics)
}

func (a *API) dashboardAccessState(email string, permissions dashboardPermissions) Object {
	return Object{
		"permissions": permissions,
		"owner":       isDashboardOwner(email),
		"available":   Object{"releases": len(a.Settings.desktopUpdateKey) == ed25519.PublicKeySize, "health": a.healthKey != "", "metrics": a.metricsAvailable()},
	}
}

func (a *API) dashboardPeopleState(q *Queries, actor dashboardPerson, revision int64) Object {
	state := a.dashboardAccessState(actor.Email, actor.Permissions)
	people := []dashboardPerson{}
	if managedAdminEmail != "" {
		people = append(people, dashboardPerson{Email: managedAdminEmail, Permissions: dashboardOwnerPermissions, Owner: true})
	}
	for _, row := range q.Rows("select email, releases, health, manage, metrics from orka.dashboard_access_grants order by email collate \"C\"") {
		email, permissions := text(row["email"]), dashboardGrant(row)
		people = append(people, dashboardPerson{Email: email, Permissions: permissions, Editable: actor.canEdit(email, permissions)})
	}
	state["revision"] = revision
	state["people"] = people
	return state
}
