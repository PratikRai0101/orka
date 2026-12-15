//go:build orka_managed

package server

import (
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"

	"github.com/whysosaket/orka-api/internal/health"
)

type healthTestTransport func(*http.Request) (*http.Response, error)

func (transport healthTestTransport) RoundTrip(r *http.Request) (*http.Response, error) {
	return transport(r)
}

func TestManagedDashboardHealthAccess(t *testing.T) {
	databaseURL := os.Getenv("ORKA_TEST_HEALTH_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("requires the disposable managed integration database")
	}
	store, err := Open(t.Context(), databaseURL, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	viewer, writer := newID(), newID()
	emails := map[string]string{viewer: viewer + "@example.test", writer: writer + "@example.test"}
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		id, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		email, ok := emails[id]
		if r.URL.Path != "/user" || !ok {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(Object{"id": id, "email": email, "email_confirmed_at": stamp()}))
	}))
	defer auth.Close()
	setPermission := func(user string, level dashboardLevel) {
		t.Helper()
		_, err := store.read(t.Context(), func(q *Queries) any {
			permissions := dashboardNoPermissions
			permissions.Health = level
			saveDashboardGrant(q, emails[user], permissions)
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	defer setPermission(viewer, dashboardNone)
	defer setPermission(writer, dashboardNone)
	setPermission(viewer, dashboardView)
	setPermission(writer, dashboardManage)

	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: "dashboard-bridge-fixture"}, auth.URL)
	api.healthKey = "health-access-fixture"
	original := healthClient
	defer func() { healthClient = original }()
	var monitorRequests []string
	healthClient = &http.Client{Transport: healthTestTransport(func(r *http.Request) (*http.Response, error) {
		if r.URL.String() != health.MonitorURL+"/snapshot" || r.Header.Get("Authorization") != "Bearer "+api.healthKey {
			t.Errorf("monitor request has an unexpected URL or authorization")
		}
		monitorRequests = append(monitorRequests, r.Method)
		return &http.Response{
			StatusCode: http.StatusOK,
			Body:       io.NopCloser(strings.NewReader(`{"policy":{"revision":7}}`)),
		}, nil
	})}

	request := func(method, URL, actor string) *httptest.ResponseRecorder {
		r := httptest.NewRequest(method, "/internal/dashboard"+URL, strings.NewReader(`{"revision":7}`))
		r.Header.Set("Authorization", "Bearer "+actor)
		r.Header.Set("X-Orka-Dashboard-Key", api.Settings.dashboardKey)
		response := httptest.NewRecorder()
		api.ServeHTTP(response, r)
		return response
	}
	checkSnapshot := func(method, actor string, canManage bool) {
		t.Helper()
		response := request(method, healthAdminPath, actor)
		result, err := decode(response.Body.Bytes())
		if response.Code != http.StatusOK || err != nil || field(result, "canManage") != canManage ||
			number(field(field(result, "policy"), "revision")) != 7 {
			t.Fatalf("unexpected health snapshot: HTTP %d %s", response.Code, response.Body)
		}
	}
	if got := request(http.MethodGet, healthAdminPath+"?access=1", viewer); got.Code != http.StatusNoContent || got.Body.Len() > 0 {
		t.Fatalf("view access probe: HTTP %d %s", got.Code, got.Body)
	}
	checkSnapshot(http.MethodGet, viewer, false)
	if got := request(http.MethodPost, healthAdminPath, viewer); got.Code != http.StatusForbidden {
		t.Fatalf("read-only alert mutation: HTTP %d %s", got.Code, got.Body)
	}
	checkSnapshot(http.MethodGet, writer, true)
	checkSnapshot(http.MethodPost, writer, true)
	setPermission(writer, dashboardNone)
	if got := request(http.MethodPost, healthAdminPath, writer); got.Code != http.StatusForbidden {
		t.Fatalf("revoked alert mutation: HTTP %d %s", got.Code, got.Body)
	}
	if got := request(http.MethodGet, healthAdminPath+"?access=1", writer); got.Code != http.StatusForbidden {
		t.Fatalf("revoked health probe: HTTP %d %s", got.Code, got.Body)
	}
	if strings.Join(monitorRequests, " ") != "GET GET POST" {
		t.Fatalf("unexpected monitor requests: %v", monitorRequests)
	}
}
