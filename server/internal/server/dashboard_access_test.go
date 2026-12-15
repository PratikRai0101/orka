package server

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

// withDashboardOwner makes email the Dashboard's permanent owner for one test.
func withDashboardOwner(t *testing.T, email string) {
	t.Helper()
	previous := managedAdminEmail
	managedAdminEmail = email
	t.Cleanup(func() { managedAdminEmail = previous })
}

func TestDashboardOwnerMatchesOnlyItsEmail(t *testing.T) {
	api := NewAPI(nil, AuthSettings{Mode: "cloud"}, "")
	admin := dashboardPerson{Email: "admin@example.com", Permissions: dashboardOwnerPermissions}
	t.Run("unset", func(t *testing.T) {
		withDashboardOwner(t, "")
		if dashboardPermissionsForEmail(&Queries{}, "") != dashboardNoPermissions {
			t.Error("an account without an email received the owner's permissions")
		}
		for _, email := range []string{"", "member@example.com"} {
			if flag(api.dashboardAccessState(email, dashboardNoPermissions)["owner"]) || !admin.canEdit(email, dashboardNoPermissions) {
				t.Errorf("%q was treated as the Dashboard owner", email)
			}
		}
	})
	t.Run("set", func(t *testing.T) {
		const owner = "owner@example.com"
		withDashboardOwner(t, owner)
		if dashboardPermissionsForEmail(&Queries{}, owner) != dashboardOwnerPermissions ||
			!flag(api.dashboardAccessState(owner, dashboardOwnerPermissions)["owner"]) || admin.canEdit(owner, dashboardNoPermissions) {
			t.Error("the owner lost its permanent access")
		}
		if dashboardPermissionsForEmail(&Queries{}, "") != dashboardNoPermissions || flag(api.dashboardAccessState("", dashboardNoPermissions)["owner"]) {
			t.Error("an account without an email was treated as the owner")
		}
	})
}

func TestDashboardPeopleWithoutOwner(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for a disposable PostgreSQL database")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	withDashboardOwner(t, "")
	manager, missing, empty := newID(), newID(), newID()
	managerEmail := "people-manager-" + manager + "@example.test"
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.dashboard_access_grants(email,releases,health,manage) values($1,'none','none','view')", managerEmail); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_, _ = store.Pool.Exec(context.Background(), "delete from orka.dashboard_access_grants where email=$1", managerEmail)
	})
	accounts := map[string]Object{
		manager: {"id": manager, "email": managerEmail, "email_confirmed_at": stamp()},
		missing: {"id": missing},
		empty:   {"id": empty, "email": "", "email_confirmed_at": stamp()},
	}
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		user, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		if account, ok := accounts[user]; ok && r.URL.Path == "/user" {
			_, _ = w.Write(jsonBytes(account))
			return
		}
		w.WriteHeader(http.StatusUnauthorized)
	}))
	defer auth.Close()
	const key = "dashboard-without-owner-fixture"
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: key}, auth.URL)
	get := func(user, query string) Object {
		t.Helper()
		req := httptest.NewRequest(http.MethodGet, dashboardBridgePrefix+dashboardAccessPath+query, nil)
		req.Header.Set("Authorization", "Bearer "+user)
		req.Header.Set("X-Orka-Dashboard-Key", key)
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != http.StatusOK {
			t.Fatalf("GET %s%s -> %d: %s", dashboardAccessPath, query, rec.Code, rec.Body)
		}
		state, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(state)
	}

	for _, user := range []string{missing, empty} {
		if state := get(user, ""); flag(state["owner"]) || text(field(state["permissions"], "manage")) != string(dashboardNone) {
			t.Errorf("an account without an email was treated as the owner: %v", state)
		}
	}
	for _, person := range array(get(manager, "?people=1")["people"]) {
		if text(field(person, "email")) == "" || flag(field(person, "owner")) {
			t.Errorf("the people list has an owner row without an owner: %v", person)
		}
	}
}

func TestDashboardMetricsPermission(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for a disposable PostgreSQL database")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}

	const ownerEmail = "metrics-owner@example.com"
	withDashboardOwner(t, ownerEmail)
	owner, managerOnly, metricsManager, viewer := newID(), newID(), newID(), newID()
	emails := map[string]string{
		owner:          ownerEmail,
		managerOnly:    "manager-only-" + managerOnly + "@example.test",
		metricsManager: "metrics-manager-" + metricsManager + "@example.test",
		viewer:         "metrics-viewer-" + viewer + "@example.test",
	}
	t.Cleanup(func() {
		ctx := context.Background()
		for _, email := range emails {
			if email != ownerEmail {
				_, _ = store.Pool.Exec(ctx, "delete from orka.dashboard_access_grants where email=$1", email)
			}
		}
	})

	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		token, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		email, ok := emails[token]
		if r.URL.Path != "/user" || !ok {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(Object{"id": token, "email": email, "email_confirmed_at": stamp()}))
	}))
	defer auth.Close()

	const key = "dashboard-metrics-access-fixture"
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: key}, auth.URL)
	call := func(method, path, actor string, body any, want int) Object {
		t.Helper()
		var reader *bytes.Reader
		if body != nil {
			reader = bytes.NewReader(jsonBytes(body))
		} else {
			reader = bytes.NewReader(nil)
		}
		req := httptest.NewRequest(method, dashboardBridgePrefix+path, reader)
		req.Header.Set("Authorization", "Bearer "+actor)
		req.Header.Set("X-Orka-Dashboard-Key", key)
		rec := httptest.NewRecorder()
		api.ServeHTTP(rec, req)
		if rec.Code != want {
			t.Fatalf("%s %s -> %d want %d: %s", method, path, rec.Code, want, rec.Body)
		}
		parsed, err := decode(rec.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(parsed)
	}
	postGrant := func(actor string, rev int64, email string, perms Object, want int) Object {
		t.Helper()
		return call(http.MethodPost, dashboardAccessPath, actor, Object{
			"revision":    rev,
			"email":       email,
			"permissions": perms,
		}, want)
	}
	metricsPerms := func(manage, metrics any) Object {
		return Object{"releases": "none", "health": "none", "manage": manage, "metrics": metrics}
	}

	ownerState := call(http.MethodGet, dashboardAccessPath+"?people=1", owner, nil, http.StatusOK)
	if text(field(ownerState["permissions"], "metrics")) != string(dashboardView) {
		t.Fatalf("owner metrics permission = %v, want view", ownerState["permissions"])
	}
	if flag(field(ownerState["available"], "metrics")) != api.metricsAvailable() {
		t.Fatalf("available.metrics = %v, want %v", ownerState["available"], api.metricsAvailable())
	}
	rev := number(ownerState["revision"])

	// Explicit invalid, empty, or null metrics levels are rejected with 400.
	for _, invalid := range []any{"manage", "", "admin", nil} {
		postGrant(owner, rev, emails[viewer], metricsPerms("none", invalid), http.StatusBadRequest)
	}

	// Owner can grant a metrics-only view permission.
	metricsOnly := postGrant(owner, rev, emails[viewer], metricsPerms("none", "view"), http.StatusOK)
	if changed, ok := metricsOnly["legacyAccessChanged"].(bool); !ok || changed {
		t.Fatalf("Metrics-only grant reported a change to existing access: %v", metricsOnly)
	}
	rev = number(metricsOnly["revision"])
	viewerState := call(http.MethodGet, dashboardAccessPath, viewer, nil, http.StatusOK)
	if text(field(viewerState["permissions"], "metrics")) != string(dashboardView) ||
		text(field(viewerState["permissions"], "releases")) != string(dashboardNone) {
		t.Fatalf("viewer permissions = %v, want metrics-only view", viewerState["permissions"])
	}

	// A manager without metrics:view cannot grant metrics:view or edit a user who holds it.
	legacy := func(releases, manage string) Object {
		return Object{"releases": releases, "health": "none", "manage": manage}
	}
	legacyChange := postGrant(owner, rev, emails[managerOnly], legacy("none", "manage"), http.StatusOK)
	if !flag(legacyChange["legacyAccessChanged"]) {
		t.Fatalf("Manage grant did not report a change to existing access: %v", legacyChange)
	}
	rev = number(legacyChange["revision"])
	postGrant(managerOnly, rev, emails[viewer], legacy("none", "none"), http.StatusForbidden)
	rev = number(postGrant(owner, rev, emails[viewer], legacy("view", "none"), http.StatusOK)["revision"])
	preserved := call(http.MethodGet, dashboardAccessPath, viewer, nil, http.StatusOK)
	if text(field(preserved["permissions"], "metrics")) != string(dashboardView) ||
		text(field(preserved["permissions"], "releases")) != string(dashboardView) {
		t.Fatalf("legacy update did not preserve Metrics: %v", preserved["permissions"])
	}
	rev = number(postGrant(owner, rev, emails[viewer], legacy("none", "none"), http.StatusOK)["revision"])
	preserved = call(http.MethodGet, dashboardAccessPath, viewer, nil, http.StatusOK)
	if text(field(preserved["permissions"], "metrics")) != string(dashboardView) ||
		text(field(preserved["permissions"], "releases")) != string(dashboardNone) {
		t.Fatalf("clearing legacy grants did not preserve Metrics: %v", preserved["permissions"])
	}
	postGrant(managerOnly, rev, emails[metricsManager], metricsPerms("none", "view"), http.StatusForbidden)
	postGrant(managerOnly, rev, emails[viewer], metricsPerms("none", "none"), http.StatusForbidden)

	// A manager with metrics:view can revoke a metrics-only grant, deleting the row.
	rev = number(postGrant(owner, rev, emails[metricsManager], metricsPerms("manage", "view"), http.StatusOK)["revision"])
	postGrant(metricsManager, rev, emails[viewer], metricsPerms("none", "none"), http.StatusOK)
	revokedState := call(http.MethodGet, dashboardAccessPath, viewer, nil, http.StatusOK)
	if text(field(revokedState["permissions"], "metrics")) != string(dashboardNone) {
		t.Fatalf("revoked viewer permissions = %v, want none", revokedState["permissions"])
	}
	var remaining int
	if err := store.Pool.QueryRow(t.Context(), "select count(*) from orka.dashboard_access_grants where email=$1", emails[viewer]).Scan(&remaining); err != nil || remaining != 0 {
		t.Fatalf("expected revoked grant row to be deleted, count=%d err=%v", remaining, err)
	}
}
