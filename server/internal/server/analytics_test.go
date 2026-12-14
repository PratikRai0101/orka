package server

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func TestPostHogSettings(t *testing.T) {
	config, err := postHogSettings(map[string]string{"ORKA_POSTHOG_REGION": "us"})
	if err != nil || newProductAnalytics(config) != nil {
		t.Fatal("capture must be off without a project token")
	}

	env := map[string]string{
		"ORKA_POSTHOG_PROJECT_TOKEN": "phc_fixture",
		"ORKA_POSTHOG_REGION":        "us",
		"ORKA_POSTHOG_ID_SECRET":     strings.Repeat("fa", 32),
	}
	for _, region := range []string{"us", "eu"} {
		env["ORKA_POSTHOG_REGION"] = region
		config, err := postHogSettings(env)
		if err != nil || config.endpoint != "https://"+region+".i.posthog.com/i/v0/e/" {
			t.Fatalf("regional configuration failed: %v", err)
		}
	}
	for key, invalid := range map[string]string{
		"ORKA_POSTHOG_PROJECT_TOKEN":   "phx_personal_secret",
		"ORKA_POSTHOG_REGION":          "",
		"ORKA_POSTHOG_ID_SECRET":       "abcd",
		"ORKA_POSTHOG_DESKTOP_ENABLED": "off",
	} {
		previous := env[key]
		env[key] = invalid
		if _, err := postHogSettings(env); err == nil || !strings.Contains(err.Error(), key) {
			t.Fatalf("expected a configuration error for %s", key)
		}
		env[key] = previous
	}
	for _, enabled := range []string{"", "true", "false"} {
		env["ORKA_POSTHOG_DESKTOP_ENABLED"] = enabled
		config, err := postHogSettings(env)
		if err != nil || config.desktopDisabled != (enabled == "false") {
			t.Fatalf("desktop setting %q: config mismatch or error %v", enabled, err)
		}
	}
}

func TestProductAnalyticsBounds(t *testing.T) {
	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	now := time.Date(2026, 11, 23, 23, 59, 0, 0, time.UTC)
	account := newID()

	a.track(productEvent("unexpected"), account, "", now)
	a.track(desktopSyncSeen, account, "name@example.test", now)
	var calls sync.WaitGroup
	for range 30 {
		calls.Go(func() { a.track(desktopSyncSeen, account, "0.3.19", now) })
	}
	calls.Wait()
	if len(a.queue) != 1 {
		t.Fatalf("queued %d events for one desktop account", len(a.queue))
	}
	first := <-a.queue
	a.track(projectCreated, account, "ignored", now)
	if len(a.queue) != 1 {
		t.Fatal("dedupe suppressed a different event kind")
	}
	second := <-a.queue
	if first.distinctID != second.distinctID || first.distinctID == account || second.version != "" {
		t.Fatal("expected one pseudonymous ID across event kinds and no version on API events")
	}
	a.track(desktopSyncSeen, account, "0.3.20", now.Add(time.Minute))
	if len(a.queue) != 1 {
		t.Fatal("dedupe suppressed a registration on a new UTC day")
	}
	nextDay := <-a.queue
	if nextDay.distinctID != first.distinctID || nextDay.version != "0.3.20" {
		t.Fatal("a new UTC day should allow another registration")
	}

	for range analyticsQueueSize + 5 {
		a.track(projectJoined, newID(), "", now.Add(time.Minute))
	}
	if len(a.queue) != analyticsQueueSize || a.milestoneCount != analyticsQueueSize+1 {
		t.Fatal("a full queue must drop events without growing the dedupe map")
	}
	for range analyticsQueueSize {
		<-a.queue
	}
	for range analyticsDailyLimit - a.milestoneCount {
		a.track(projectJoined, newID(), "", now.Add(time.Minute))
		if len(a.queue) != 1 {
			t.Fatal("daily budget rejected an event before it was full")
		}
		<-a.queue
	}
	a.track(projectJoined, newID(), "", now.Add(time.Minute))
	if len(a.queue) != 0 || a.milestoneCount != analyticsDailyLimit {
		t.Fatal("daily budget must bound the number of accepted events")
	}
}

func TestProductAnalyticsCaptureAcknowledgment(t *testing.T) {
	for _, tc := range []struct {
		name, body string
		status     int
		delivered  bool
	}{
		{name: "current response", body: `{"status":"Ok"}`, status: 200, delivered: true},
		{name: "legacy response", body: `{"status":1}`, status: 200, delivered: true},
		{name: "quota limited", body: `{"status":"Ok","quota_limited":["events"]}`, status: 200},
		{name: "unavailable", status: 503},
		{name: "malformed response", body: `{"status":`, status: 200},
	} {
		t.Run(tc.name, func(t *testing.T) {
			sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
				w.WriteHeader(tc.status)
				_, _ = w.Write([]byte(tc.body))
			}))
			defer sink.Close()
			a := newProductAnalytics(analyticsConfig{token: "phc_fixture", endpoint: sink.URL})
			if got := a.send(t.Context(), analyticsCapture{name: string(projectCreated)}); got != tc.delivered {
				t.Fatalf("send returned %t, want %t", got, tc.delivered)
			}
		})
	}
}

func TestProductAnalyticsVerifiedEmailUpdates(t *testing.T) {
	const initial = "confirmed@example.test"
	const changed = "updated@example.test"
	var requests atomic.Int32
	received := make(chan Object, 8)
	sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var payload Object
		if json.NewDecoder(r.Body).Decode(&payload) != nil {
			t.Error("invalid PostHog capture request")
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		received <- payload
		if requests.Add(1) == 1 {
			w.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		_, _ = w.Write([]byte(`{"status":1}`))
	}))
	defer sink.Close()

	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", endpoint: sink.URL, idSecret: []byte("fixture")})
	account := newID()
	now := time.Now()
	for _, request := range []struct {
		source  analyticsSource
		version string
		email   string
	}{
		{sourceDesktop, "0.3.22", initial}, // Delivery failure.
		{sourceDashboard, "", initial},     // Recovers on the next admitted batch.
		{sourceDesktop, "0.3.22", initial}, // Unchanged, already acknowledged.
		{sourceDashboard, "", ""},          // The account is still signed in.
		{sourceDashboard, "", changed},     // Confirmed address change.
		{sourceDesktop, "0.3.22", changed}, // Shared identity across clients.
	} {
		a.trackUsageWithVerifiedEmail(request.source, account, request.version, request.email, now, usageSignal{event: "$screen", screen: "Projects"})
	}

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	done := make(chan struct{})
	go func() { defer close(done); a.run(ctx) }()
	defer func() { cancel(); <-done }()

	for i, expected := range []string{initial, initial, "", "", changed, ""} {
		select {
		case payload := <-received:
			props := object(payload["properties"])
			set := object(props["$set"])
			if len(payload) != 4 || payload["event"] != "$screen" || props["distinct_id"] != a.distinctID(account) ||
				props["email"] != nil || payload["email"] != nil {
				t.Fatalf("capture %d changed the event shape or identity", i)
			}
			if expected == "" && props["$set"] != nil || expected != "" && (len(set) != 1 || set["email"] != expected) {
				t.Fatalf("capture %d had an unexpected PostHog person update", i)
			}
		case <-ctx.Done():
			t.Fatalf("timed out waiting for capture %d", i)
		}
	}
}

func TestProductAnalyticsPostgres(t *testing.T) {
	databaseURL := os.Getenv("ORKA_TEST_ANALYTICS_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("requires the disposable API integration database")
	}
	store, err := Open(t.Context(), databaseURL, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	owner, member := newID(), newID()
	api := NewAPI(store, AuthSettings{Mode: "cloud"}, "")
	api.Authenticate = func(_ context.Context, bearer string) (string, error) {
		if bearer == owner || bearer == member {
			return bearer, nil
		}
		return "", &HTTPError{Status: 401, Message: "Sign in required"}
	}
	call := func(status int, actor, method, path, version string, body Object) Object {
		t.Helper()
		r := httptest.NewRequest(method, path, bytes.NewReader(jsonBytes(body)))
		if actor != "" {
			r.Header.Set("Authorization", "Bearer "+actor)
		}
		r.Header.Set("X-Orka-Governance", "1")
		if version != "" {
			r.Header.Set(desktopVersionHeader, version)
		}
		w := httptest.NewRecorder()
		api.ServeHTTP(w, r)
		if w.Code != status {
			t.Fatalf("%s %s gave %d, want %d: %s", method, path, w.Code, status, w.Body)
		}
		result, err := decode(w.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(result)
	}

	if caps := call(200, owner, "GET", "/v2/projects/capabilities", "", nil); caps["desktopAnalytics"] != nil {
		t.Fatal("capture capability was advertised while disabled")
	}
	previous := Object{"name": "Preexisting project", "requestId": newID()}
	earlier := call(200, owner, "POST", "/v2/projects", "", previous)

	captured := make(chan Object, analyticsQueueSize)
	sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var payload Object
		if r.URL.Path != "/i/v0/e/" || r.Method != http.MethodPost ||
			json.NewDecoder(r.Body).Decode(&payload) != nil {
			t.Error("invalid capture request")
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		captured <- payload
		if payload["event"] == string(desktopSyncSeen) {
			w.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		_, _ = w.Write([]byte(`{"status":1}`))
	}))
	defer sink.Close()

	a := newProductAnalytics(analyticsConfig{
		token: "phc_fixture", endpoint: sink.URL + "/i/v0/e/", idSecret: []byte("fixture"),
	})
	api.analytics = a
	if caps := call(200, owner, "GET", "/v2/projects/capabilities", "", nil); number(caps["desktopAnalytics"]) != 1 {
		t.Fatal("configured capture capability missing")
	}
	device := Object{"id": newID(), "name": "Mac", "privateName": "Private device"}
	call(401, "", "POST", "/v2/devices", "0.3.19", device)
	call(200, owner, "POST", "/v2/devices", "", device)
	call(200, owner, "POST", "/v2/devices", "0.3.19 private@example.test", device)
	call(403, member, "POST", "/v2/devices", "0.3.19", device)
	call(200, owner, "POST", "/v2/devices", "0.3.19", device)
	call(200, owner, "POST", "/v2/devices", "0.3.19", Object{"id": newID(), "name": "Mac"})

	if replay := call(200, owner, "POST", "/v2/projects", "", previous); replay["id"] != earlier["id"] {
		t.Fatal("idempotent creation returned a different project")
	}
	call(400, owner, "POST", "/v2/projects", "", Object{"name": ""})
	project := call(200, owner, "POST", "/v2/projects", "", Object{"name": "Private title"})
	invite := call(200, owner, "POST", "/v2/invites", "", Object{"projectId": project["id"]})
	call(400, member, "POST", "/v2/join", "", Object{"token": strings.Repeat("a", 48)})
	call(200, owner, "POST", "/v2/join", "", Object{"token": invite["token"]})
	call(200, member, "POST", "/v2/join", "", Object{"token": invite["token"]})

	if len(a.queue) != 3 {
		t.Fatalf("expected exactly three milestone events, queued %d", len(a.queue))
	}
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	done := make(chan struct{})
	go func() {
		defer close(done)
		a.run(ctx)
	}()
	defer func() { cancel(); <-done }()

	var desktopID string
	for _, want := range []productEvent{desktopSyncSeen, projectCreated, projectJoined} {
		select {
		case payload := <-captured:
			if payload["event"] != string(want) || payload["api_key"] != "phc_fixture" || len(payload) != 4 {
				t.Fatalf("unexpected capture payload for %s: %v", want, payload)
			}
			props := object(payload["properties"])
			id := text(props["distinct_id"])
			if len(id) != len("orka:")+64 || !strings.HasPrefix(id, "orka:") ||
				props["$process_person_profile"] != true || props["$geoip_disable"] != true {
				t.Fatalf("unexpected capture privacy properties: %v", props)
			}
			switch want {
			case desktopSyncSeen:
				desktopID = id
				if len(props) != 5 || props["app_version"] != "0.3.19" || props["source"] != "desktop" {
					t.Fatalf("unexpected desktop properties: %v", props)
				}
			case projectCreated:
				if len(props) != 4 || props["source"] != "api" || id != desktopID {
					t.Fatalf("unexpected project creation properties: %v", props)
				}
			case projectJoined:
				if len(props) != 4 || props["source"] != "api" || id == desktopID {
					t.Fatalf("unexpected project join properties: %v", props)
				}
			}
		case <-ctx.Done():
			t.Fatalf("timed out waiting for %s", want)
		}
	}
}
