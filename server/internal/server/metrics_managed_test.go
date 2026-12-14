//go:build orka_managed

package server

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"slices"
	"strings"
	"testing"
	"time"
)

func metricsTestStore(t *testing.T) *Store {
	t.Helper()
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for a disposable PostgreSQL database")
	}
	admin, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	dbName := "orka_metrics_" + strings.ReplaceAll(newID(), "-", "")
	if _, err := admin.Pool.Exec(t.Context(), `create database "`+dbName+`"`); err != nil {
		admin.Pool.Close()
		t.Fatal(err)
	}
	parsed, err := url.Parse(dsn)
	if err != nil {
		admin.Pool.Close()
		t.Fatal(err)
	}
	parsed.Path = "/" + dbName
	store, err := Open(t.Context(), parsed.String(), t.TempDir())
	if err != nil {
		_, _ = admin.Pool.Exec(context.Background(), `drop database if exists "`+dbName+`"`)
		admin.Pool.Close()
		t.Fatal(err)
	}
	t.Cleanup(func() {
		store.Pool.Close()
		_, _ = admin.Pool.Exec(context.Background(), `drop database if exists "`+dbName+`"`)
		admin.Pool.Close()
	})
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	return store
}

type metricsTestHarness struct {
	t      *testing.T
	store  *Store
	api    *API
	key    string
	viewer string
	denied string
	now    time.Time
}

func newMetricsTestHarness(t *testing.T, now time.Time) *metricsTestHarness {
	t.Helper()
	store := metricsTestStore(t)
	viewer, denied := newID(), newID()
	emails := map[string]string{
		viewer: "metrics-viewer-" + viewer + "@example.test",
		denied: "metrics-denied-" + denied + "@example.test",
	}
	if _, err := store.Pool.Exec(t.Context(), "insert into orka.dashboard_access_grants(email,releases,health,manage,metrics) values($1,'none','none','none','view')", emails[viewer]); err != nil {
		t.Fatal(err)
	}
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		token, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		email, ok := emails[token]
		if r.URL.Path != "/user" || !ok {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(Object{"id": token, "email": email, "email_confirmed_at": stamp()}))
	}))
	t.Cleanup(auth.Close)
	const key = "managed-metrics-test-bridge"
	h := &metricsTestHarness{t: t, store: store, key: key, viewer: viewer, denied: denied, now: now}
	h.api = NewAPI(store, AuthSettings{
		Mode:                  "cloud",
		DashboardURL:          "https://dashboard.example.test",
		dashboardKey:          key,
		metricsExcludeDomains: []string{"internal.test"},
	}, auth.URL)
	h.api.metrics.now = func() time.Time { return h.now }
	return h
}

func (h *metricsTestHarness) exec(sql string, args ...any) {
	h.t.Helper()
	if _, err := h.store.Pool.Exec(h.t.Context(), sql, args...); err != nil {
		h.t.Fatal(err)
	}
}

func (h *metricsTestHarness) day(offset int) string {
	return h.now.AddDate(0, 0, -offset).Format(time.DateOnly)
}

func (h *metricsTestHarness) get(path, actor string, want int) []byte {
	h.t.Helper()
	req := httptest.NewRequest(http.MethodGet, dashboardBridgePrefix+path, nil)
	req.Header.Set("Authorization", "Bearer "+actor)
	req.Header.Set("X-Orka-Dashboard-Key", h.key)
	rec := httptest.NewRecorder()
	h.api.ServeHTTP(rec, req)
	if rec.Code != want {
		h.t.Fatalf("GET %s -> %d want %d: %s", path, rec.Code, want, rec.Body)
	}
	return rec.Body.Bytes()
}

func (h *metricsTestHarness) fetch(query string) metricsAdminResponse {
	h.t.Helper()
	var resp metricsAdminResponse
	if err := json.Unmarshal(h.get(metricsAdminPath+"?"+query, h.viewer, http.StatusOK), &resp); err != nil {
		h.t.Fatal(err)
	}
	return resp
}

func TestParseMetricsQueryAndDomains(t *testing.T) {
	for _, tc := range []struct {
		query   string
		window  string
		days    int
		exclude bool
		wantErr bool
	}{
		{"", "30d", 30, true, false},
		{"window=7d", "7d", 7, true, false},
		{"window=14d&excludeInternal=0", "14d", 14, false, false},
		{"window=30d&excludeInternal=false", "30d", 30, false, false},
		{"window=7d&excludeInternal=true", "7d", 7, true, false},
		{"window=90d", "", 0, false, true},
		{"window=7d&window=14d", "", 0, false, true},
		{"excludeInternal=yes", "", 0, false, true},
		{"extra=1", "", 0, false, true},
	} {
		parsed, err := parseMetricsQuery(tc.query)
		if (err != nil) != tc.wantErr || (!tc.wantErr && (parsed.window != tc.window || parsed.windowDays != tc.days || parsed.excludeInternal != tc.exclude)) {
			t.Fatalf("parseMetricsQuery(%q) = (%+v,%v), want (%q,%d,%v,err=%v)", tc.query, parsed, err, tc.window, tc.days, tc.exclude, tc.wantErr)
		}
	}
	if got := parseMetricsExcludeDomains(""); !slices.Equal(got, []string{"quaylabs.dev"}) {
		t.Fatalf("default excluded domains = %v, want [quaylabs.dev]", got)
	}
	if got := parseMetricsExcludeDomains(" @QuayLabs.dev , browserops.ai, quaylabs.dev "); !slices.Equal(got, []string{"quaylabs.dev", "browserops.ai"}) {
		t.Fatalf("parsed excluded domains = %v", got)
	}
}

func TestManagedMetricsAdminGateAndCache(t *testing.T) {
	now := time.Date(2026, 12, 10, 12, 0, 0, 0, time.UTC)
	h := newMetricsTestHarness(t, now)
	h.get(metricsAdminPath+"?window=14d", h.denied, http.StatusForbidden)
	h.get(metricsAdminPath+"?window=90d", h.viewer, http.StatusBadRequest)
	accessBody, err := decode(h.get(dashboardAccessPath, h.viewer, http.StatusOK))
	if err != nil || !flag(field(field(accessBody, "available"), "metrics")) {
		t.Fatalf("expected available.metrics=true in managed build, got %v (%v)", accessBody, err)
	}
	first := h.fetch("window=14d")
	if first.Window != "14d" || first.WindowDays != 14 || !first.ExcludeInternal || first.AsOf != h.day(0) {
		t.Fatalf("unexpected header: %+v", first)
	}
	h.now = now.Add(30 * time.Second)
	if cached := h.fetch("window=14d"); cached.GeneratedAt != first.GeneratedAt {
		t.Fatalf("expected cached response within 60s: %+v vs %+v", cached, first)
	}
	h.now = now.Add(61 * time.Second)
	if refreshed := h.fetch("window=14d"); refreshed.GeneratedAt == first.GeneratedAt {
		t.Fatalf("expected refreshed response after 60s: %+v", refreshed)
	}
}
