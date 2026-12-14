//go:build !orka_managed

package server

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestOSSBuildHasNoMetricsAdminRoute(t *testing.T) {
	const key = "oss-metrics-bridge-key"
	api := NewAPI(nil, AuthSettings{
		Mode:         "cloud",
		DashboardURL: "https://dashboard.example.test",
		dashboardKey: key,
	}, "")
	if api.metricsAvailable() {
		t.Fatalf("expected metricsAvailable()=false in OSS build")
	}
	req := httptest.NewRequest(http.MethodGet, dashboardBridgePrefix+metricsAdminPath+"?window=7d", nil)
	req.Header.Set("X-Orka-Dashboard-Key", key)
	rec := httptest.NewRecorder()
	api.ServeHTTP(rec, req)
	if rec.Code != http.StatusNotFound {
		t.Fatalf("GET %s in OSS build -> %d, want 404: %s", metricsAdminPath, rec.Code, rec.Body)
	}
}
