package server

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
)

func TestDashboardUsageRoute(t *testing.T) {
	account := newID()
	var authCalls atomic.Int32
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		authCalls.Add(1)
		if r.URL.Path != "/user" || r.Method != http.MethodGet {
			t.Error("unexpected auth request")
		}
		record := Object{"id": account, "email": "UPPER@Example.Test"}
		switch r.Header.Get("Authorization") {
		case "Bearer valid":
			record["email_confirmed_at"] = "2026-11-24T00:00:00Z"
		case "Bearer malformed-email":
			record["email_confirmed_at"] = "2026-11-24T00:00:00Z"
			record["email"] = "Invalid <invalid@example.test>"
		case "Bearer unverified":
		default:
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(record))
	}))
	defer auth.Close()

	api := NewAPI(nil, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: "trusted"}, auth.URL)
	call := func(method, path, key, bearer, body string) *httptest.ResponseRecorder {
		t.Helper()
		r := httptest.NewRequest(method, path, strings.NewReader(body))
		if key != "" {
			r.Header.Set("X-Orka-Dashboard-Key", key)
		}
		if bearer != "" {
			r.Header.Set("Authorization", "Bearer "+bearer)
		}
		w := httptest.NewRecorder()
		api.ServeHTTP(w, r)
		return w
	}
	checkCapability := func(path, key string, advertised bool) {
		t.Helper()
		w := call(http.MethodGet, path, key, "", "")
		value, err := decode(w.Body.Bytes())
		if w.Code != http.StatusOK || err != nil || (number(object(value)["dashboardUsageAnalytics"]) == 1) != advertised {
			t.Fatalf("capability on %s: HTTP %d %s", path, w.Code, w.Body)
		}
	}

	const path = dashboardBridgePrefix + dashboardUsagePath
	const instance = dashboardBridgePrefix + "/v2/instance"
	const batch = `{"events":["screen:projects","screen:library","screen:account"]}`
	checkCapability(instance, "trusted", false)
	if w := call(http.MethodPost, path, "trusted", "valid", batch); w.Code != http.StatusNotFound {
		t.Fatalf("unconfigured capture returned %d", w.Code)
	}
	api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	checkCapability("/v2/instance", "", false)
	checkCapability(instance, "trusted", true)

	for _, tc := range []struct {
		name, path, key, bearer, body string
		want                          int
	}{
		{"public path", dashboardUsagePath, "trusted", "valid", batch, http.StatusNotFound},
		{"bridge credentials required", path, "", "valid", batch, http.StatusNotFound},
		{"wrong bridge key", path, "wrong", "valid", batch, http.StatusNotFound},
		{"signed out", path, "trusted", "", batch, http.StatusUnauthorized},
		{"expired session", path, "trusted", "invalid", batch, http.StatusUnauthorized},
		{"no query metadata", path + "?source=desktop", "trusted", "valid", batch, http.StatusBadRequest},
		{"no caller source", path, "trusted", "valid", `{"events":["screen:projects"],"source":"desktop"}`, http.StatusBadRequest},
		{"no caller identity", path, "trusted", "valid", `{"events":["screen:projects"],"distinct_id":"another"}`, http.StatusBadRequest},
		{"no caller email", path, "trusted", "valid", `{"events":["screen:projects"],"email":"wrong@example.test"}`, http.StatusBadRequest},
		{"no caller profile properties", path, "trusted", "valid", `{"events":["screen:projects"],"$set":{"email":"wrong@example.test"}}`, http.StatusBadRequest},
		{"no duplicate field", path, "trusted", "valid", `{"events":["screen:projects"],"events":["screen:account"]}`, http.StatusBadRequest},
		{"no caller action", path, "trusted", "valid", `{"events":["feature:artifact_downloaded"]}`, http.StatusBadRequest},
		{"no cross-source screens", path, "trusted", "valid", `{"events":["screen:settings"]}`, http.StatusBadRequest},
		{"bounded batch", path, "trusted", "valid", `{"events":[` + strings.Repeat(`"screen:projects",`, usageBatchLimit) + `"screen:projects"]}`, http.StatusBadRequest},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if w := call(http.MethodPost, tc.path, tc.key, tc.bearer, tc.body); w.Code != tc.want || len(api.analytics.usageQueue) != 0 {
				t.Fatalf("got HTTP %d, want %d. Queue length %d", w.Code, tc.want, len(api.analytics.usageQueue))
			}
		})
	}

	if w := call(http.MethodPost, path, "trusted", "valid", batch); w.Code != http.StatusNoContent || w.Body.Len() != 0 || len(api.analytics.usageQueue) != 3 {
		t.Fatalf("valid bridge batch returned HTTP %d with queue length %d", w.Code, len(api.analytics.usageQueue))
	}
	for i, screen := range []string{"Projects", "Library", "Account"} {
		capture := <-api.analytics.usageQueue
		wantEmail := ""
		if i == 0 {
			wantEmail = "upper@example.test"
		}
		if capture.name != "$screen" || capture.screen != screen || capture.version != "" ||
			capture.source != sourceDashboard || capture.distinctID != api.analytics.distinctID(account) ||
			capture.verifiedEmail != wantEmail {
			t.Fatalf("unexpected Dashboard screen capture for %s", screen)
		}
	}
	for _, bearer := range []string{"unverified", "malformed-email"} {
		body := `{"events":["screen:account"]}`
		w := call(http.MethodPost, path, "trusted", bearer, body)
		if w.Code != http.StatusNoContent || len(api.analytics.usageQueue) != 1 {
			t.Fatalf("signed-in usage for %s should still be accepted", bearer)
		}
		if (<-api.analytics.usageQueue).verifiedEmail != "" {
			t.Fatalf("email should not be accepted for %s", bearer)
		}
	}
	api.Settings.Mode = "self-hosted"
	if w := call(http.MethodPost, path, "trusted", "valid", batch); w.Code != http.StatusNotFound {
		t.Fatalf("self-hosted server accepted Dashboard usage: HTTP %d", w.Code)
	}
	if authCalls.Load() != 4 {
		t.Fatalf("expected one GoTrue call per well-formed request carrying a bearer, got %d", authCalls.Load())
	}
}
