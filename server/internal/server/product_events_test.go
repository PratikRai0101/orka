package server

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestProductCataloguePrivacy(t *testing.T) {
	for name, definition := range catalogue {
		if strings.HasPrefix(name, "orka_") || len(strings.Split(name, "_")) < 2 {
			t.Fatalf("invalid catalogue name %q", name)
		}
		wire := name
		for _, dimension := range definition.dimensions {
			_, choices, ok := strings.Cut(dimension, "=")
			if !ok {
				t.Fatal(dimension)
			}
			wire += ":" + strings.Split(choices, ",")[0]
		}
		for _, origin := range strings.Split(definition.origins, ",") {
			if _, ok := productSignal(analyticsSource(origin), wire); !ok {
				t.Fatal(wire)
			}
		}
		if _, ok := productSignal(sourceDesktop, wire+":fixture@example.test"); ok {
			t.Fatalf("accepted extra dimension on %s", name)
		}
	}
	for _, wire := range []string{"settings_sharing_changed:session:secret", "connector_tool_completed:fetch_resource", "settings_section_viewed:fixture@example.test", "project_created", "settings_sync_interval_changed:1:12345"} {
		if _, ok := productSignal(sourceDesktop, wire); ok {
			t.Fatal(wire)
		}
	}
	signal, ok := productSignal(sourceDesktop, "settings_sync_interval_changed:15:5")
	if !ok || signal.properties["from_minutes"] != 15 || signal.properties["to_minutes"] != 5 {
		t.Fatal(signal)
	}
	if _, ok := productSignal(sourceConnector, "connector_tool_completed:fetch_resource"); !ok {
		t.Fatal("missing connector")
	}
}

func TestAnonymousAuthPrivacyAndBudget(t *testing.T) {
	var sent Object
	sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if err := json.NewDecoder(r.Body).Decode(&sent); err != nil {
			t.Error(err)
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	defer sink.Close()
	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", endpoint: sink.URL, idSecret: []byte("fixture")})
	account := newID()
	body := jsonBytes(Object{"access_token": "private-credential", "user": Object{"id": account, "email": "private@example.test"}})
	a.authResponse("/token", "POST", "refresh_token", 200, body, false)
	if len(a.usageQueue) != 0 {
		t.Fatal("automatic refresh counted")
	}
	a.authResponse("/token", "POST", "password", 200, body, false)
	started, completed := <-a.usageQueue, <-a.usageQueue
	if !started.anonymous || started.distinctID == completed.distinctID || completed.anonymous || completed.distinctID != a.distinctID(account) {
		t.Fatal("invalid auth identity boundary")
	}
	started.verifiedEmail = "private@example.test" // Even an erroneous caller cannot attach email to an anonymous event.
	if !a.send(t.Context(), started) {
		t.Fatal("capture failed")
	}
	props := object(sent["properties"])
	if props["$process_person_profile"] != false || props["$set"] != nil || strings.Contains(string(jsonBytes(sent)), "private") {
		t.Fatal("anonymous capture disclosed account data")
	}
	now := time.Now()
	for range 500 {
		a.anonymousAuth(sourceDesktop, "auth_signin_cancelled", "", now)
	}
	if len(a.usageQueue) > 10 {
		t.Fatal("anonymous capture budget exceeded")
	}
	a.authResponse("/token", "POST", "pkce", 200, []byte(`{"user":{"email":"private@example.test"}}`), false)
	for len(a.usageQueue) > 0 {
		if event := <-a.usageQueue; !event.anonymous {
			t.Fatal("untrusted identity accepted")
		}
	}
}
func TestProductCatalogueCrossSurfacePath(t *testing.T) {
	account := newID()
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/user" || r.Header.Get("Authorization") != "Bearer test" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_ = json.NewEncoder(w).Encode(Object{"id": account, "email": "verified@example.test", "email_confirmed_at": "2026-11-01T10:00:00Z"})
	}))
	defer auth.Close()
	received := make(chan Object, 6)
	var payloads []Object
	sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var event Object
		if err := json.NewDecoder(r.Body).Decode(&event); err != nil {
			t.Error(err)
		}
		received <- event
		w.WriteHeader(http.StatusNoContent)
	}))
	defer sink.Close()
	api := NewAPI(nil, AuthSettings{Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: "fixture"}, auth.URL)
	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", endpoint: sink.URL, idSecret: []byte("test-secret")})
	api.analytics = a
	routes := []struct {
		path   string
		events []string
	}{
		{desktopUsagePath, []string{"project_home_viewed", "settings_section_viewed:sync", "settings_sync_interval_changed:15:5"}},
		{dashboardBridgePrefix + dashboardUsagePath, []string{"library_viewed", "artifact_viewed"}},
		{connectorUsagePath, []string{"connector_tool_completed:get_project_context"}},
	}
	for _, route := range routes {
		r := httptest.NewRequest("POST", route.path, strings.NewReader(string(jsonBytes(Object{"events": route.events}))))
		r.Header.Set("Authorization", "Bearer test")
		if strings.HasPrefix(route.path, dashboardBridgePrefix) {
			r.Header.Set("X-Orka-Dashboard-Key", "fixture")
		} else {
			r.Header.Set(desktopVersionHeader, "0.3.23")
		}
		w := httptest.NewRecorder()
		api.ServeHTTP(w, r)
		if w.Code != 204 {
			t.Fatalf("%s: %d", route.path, w.Code)
		}
		for _, wire := range route.events {
			capture := <-a.usageQueue
			if capture.name != strings.Split(wire, ":")[0] || capture.distinctID != a.distinctID(account) {
				t.Fatal("event name or account changed in transport")
			}
			if !a.send(t.Context(), capture) {
				t.Fatal("delivery failed")
			}
			payloads = append(payloads, <-received)
		}
	}
	if len(payloads) != 6 || field(payloads[1]["properties"], "section") != "sync" || number(field(payloads[2]["properties"], "to_minutes")) != 5 || field(payloads[5]["properties"], "tool") != "get_project_context" {
		t.Fatal("incomplete cross-surface path")
	}
}

func TestProductCatalogueCoalescesConnectorProcesses(t *testing.T) {
	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	account := newID()
	now := time.Now()
	signal, _ := productSignal(sourceConnector, "connector_tool_completed:get_project_context")
	for range 200 {
		a.trackUsage(sourceConnector, account, "", now, signal)
	}
	a.trackUsage(sourceConnector, account, "", now.Add(5*time.Minute), signal)
	if len(a.usageQueue) != 2 || a.usageCount != 2 {
		t.Fatal("repeated tool calls exhausted account budget")
	}
}
