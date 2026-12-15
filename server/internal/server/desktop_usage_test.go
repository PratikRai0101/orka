package server

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestDesktopUsageRoute(t *testing.T) {
	account := newID()
	var authCalls atomic.Int32
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		authCalls.Add(1)
		if r.Method != http.MethodGet || r.URL.Path != "/user" {
			t.Error("unexpected auth request")
		}
		if r.Header.Get("Authorization") != "Bearer fixture-bearer" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(Object{"id": account}))
	}))
	defer auth.Close()
	api := NewAPI(nil, AuthSettings{Mode: "cloud"}, auth.URL)
	call := func(method, path, bearer, version, body string) *httptest.ResponseRecorder {
		t.Helper()
		request := httptest.NewRequest(method, path, strings.NewReader(body))
		if bearer != "" {
			request.Header.Set("Authorization", "Bearer "+bearer)
		}
		if version != "" {
			request.Header.Set(desktopVersionHeader, version)
		}
		response := httptest.NewRecorder()
		api.ServeHTTP(response, request)
		return response
	}
	capability := func(name string) any {
		t.Helper()
		w := call(http.MethodGet, "/v2/instance", "", "", "")
		body, err := decode(w.Body.Bytes())
		if w.Code != http.StatusOK || err != nil {
			t.Fatalf("instance returned %d, %v", w.Code, err)
		}
		return object(body)[name]
	}

	const validBody = `{"events":["screen:projects"]}`
	if capability("desktopUsageAnalytics") != nil || capability("desktopUsageEventSet") != nil {
		t.Fatal("cloud should advertise capture only when configured")
	}
	if response := call(http.MethodPost, desktopUsagePath, "fixture-bearer", "0.3.21", validBody); response.Code != http.StatusNotFound {
		t.Fatalf("disabled capture returned %d", response.Code)
	}
	api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	api.Settings.Mode = "self-hosted"
	if capability("desktopUsageAnalytics") != nil || capability("desktopUsageEventSet") != nil {
		t.Fatal("self-hosted service advertised capture")
	}
	if response := call(http.MethodPost, desktopUsagePath, "fixture-bearer", "0.3.21", validBody); response.Code != http.StatusNotFound {
		t.Fatalf("self-hosted capture returned %d", response.Code)
	}
	api.Settings.Mode = "cloud"
	for name, value := range map[string]int64{"desktopUsageAnalytics": 1, "desktopUsageEventSet": 3} {
		if got := capability(name); number(got) != value {
			t.Fatalf("configured cloud capability %s: %v", name, got)
		}
	}

	for _, tc := range []struct {
		name, bearer, version, query, body string
		want                               int
	}{
		{name: "signed out", version: "0.3.21", body: validBody, want: http.StatusUnauthorized},
		{name: "invalid session", bearer: "wrong", version: "0.3.21", body: validBody, want: http.StatusUnauthorized},
		{name: "version required", bearer: "fixture-bearer", body: validBody, want: http.StatusBadRequest},
		{name: "fixed version shape", bearer: "fixture-bearer", version: "name@example.test", body: validBody, want: http.StatusBadRequest},
		{name: "no query metadata", bearer: "fixture-bearer", version: "0.3.21", query: "?user=private", body: validBody, want: http.StatusBadRequest},
		{name: "no custom props", bearer: "fixture-bearer", version: "0.3.21", body: `{"events":["screen:projects"],"email":"private@example.test"}`, want: http.StatusBadRequest},
		{name: "no duplicate event list", bearer: "fixture-bearer", version: "0.3.21", body: `{"events":["screen:projects"],"events":["screen:settings"]}`, want: http.StatusBadRequest},
		{name: "no extra event fields", bearer: "fixture-bearer", version: "0.3.21", body: `{"events":[{"name":"screen:projects","title":"private"}]}`, want: http.StatusBadRequest},
		{name: "fixed screen labels", bearer: "fixture-bearer", version: "0.3.21", body: `{"events":["screen:projects","screen:private"]}`, want: http.StatusBadRequest},
		{name: "empty batch", bearer: "fixture-bearer", version: "0.3.21", body: `{"events":[]}`, want: http.StatusBadRequest},
		{name: "too many events", bearer: "fixture-bearer", version: "0.3.21", body: `{"events":[` + strings.Repeat(`"screen:projects",`, usageBatchLimit) + `"screen:projects"]}`, want: http.StatusBadRequest},
		{name: "body byte limit", bearer: "fixture-bearer", version: "0.3.21", body: validBody + strings.Repeat(" ", 4096), want: http.StatusRequestEntityTooLarge},
		{name: "no trailing data", bearer: "fixture-bearer", version: "0.3.21", body: validBody + `{}`, want: http.StatusBadRequest},
	} {
		t.Run(tc.name, func(t *testing.T) {
			response := call(http.MethodPost, desktopUsagePath+tc.query, tc.bearer, tc.version, tc.body)
			if response.Code != tc.want || len(api.analytics.usageQueue) != 0 {
				t.Fatalf("status=%d want=%d, queued=%d", response.Code, tc.want, len(api.analytics.usageQueue))
			}
		})
	}
	for _, tc := range []struct {
		version, body string
		count         int
	}{
		{version: "0.3.21", body: `{"events":["screen:projects","feature:session_resumed","feature:memory_shared"]}`, count: 3},
		{version: "0.3.22", body: `{"events":["screen:settings","screen:logs","feature:settings_saved","feature:skill_shared","feature:plan_shared","feature:session_shared","feature:session_forked","feature:source_connected","feature:review_decided"]}`, count: 9},
	} {
		response := call(http.MethodPost, desktopUsagePath, "fixture-bearer", tc.version, tc.body)
		if response.Code != http.StatusNoContent || response.Body.Len() != 0 || len(api.analytics.usageQueue) != tc.count {
			t.Fatalf("valid usage for %s: status=%d body=%q queued=%d", tc.version, response.Code, response.Body.String(), len(api.analytics.usageQueue))
		}
		for range tc.count {
			<-api.analytics.usageQueue
		}
	}
	if authCalls.Load() != 3 {
		t.Fatalf("only well-formed requests with a token should reach GoTrue, saw %d requests", authCalls.Load())
	}
}

func TestDesktopPostHogSettingKeepsIngestion(t *testing.T) {
	account := newID()
	auth := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/user" || r.Header.Get("Authorization") != "Bearer fixture" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		_, _ = w.Write(jsonBytes(Object{"id": account}))
	}))
	defer auth.Close()

	api := NewAPI(nil, AuthSettings{
		Mode: "cloud", DashboardURL: "https://dashboard.example.test", dashboardKey: "bridge-fixture",
	}, auth.URL)
	api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture"), desktopDisabled: true})

	call := func(method, path, body string) *httptest.ResponseRecorder {
		t.Helper()
		request := httptest.NewRequest(method, path, strings.NewReader(body))
		request.Header.Set("Authorization", "Bearer fixture")
		if strings.HasPrefix(path, dashboardBridgePrefix) {
			request.Header.Set("X-Orka-Dashboard-Key", "bridge-fixture")
		} else {
			request.Header.Set(desktopVersionHeader, "0.3.21")
		}
		response := httptest.NewRecorder()
		api.ServeHTTP(response, request)
		return response
	}
	instance := call(http.MethodGet, "/v2/instance", "")
	data, err := decode(instance.Body.Bytes())
	if err != nil || instance.Code != http.StatusOK || number(object(data)["desktopUsageAnalytics"]) != 1 {
		t.Fatalf("desktop ingestion capability unavailable: %d, %v", instance.Code, err)
	}
	for _, tc := range []struct {
		path, body string
	}{
		{desktopUsagePath, `{"events":["screen:projects"]}`},
		{connectorUsagePath, `{"events":["connector_tool_completed:fetch_resource"]}`},
		{lifecyclePath, `{"events":["auth_signout_completed"]}`},
	} {
		response := call(http.MethodPost, tc.path, tc.body)
		if response.Code != http.StatusNoContent {
			t.Fatalf("%s returned %d", tc.path, response.Code)
		}
	}
	now := time.Now()
	api.analytics.track(desktopSyncSeen, account, "0.3.21", now)
	if len(api.analytics.queue) != 0 || len(api.analytics.usageQueue) != 0 {
		t.Fatal("desktop PostHog events were admitted")
	}

	response := call(http.MethodPost, dashboardBridgePrefix+dashboardUsagePath, `{"events":["library_viewed"]}`)
	if response.Code != http.StatusNoContent || len(api.analytics.usageQueue) != 1 || (<-api.analytics.usageQueue).source != sourceDashboard {
		t.Fatal("the desktop setting changed Dashboard capture")
	}
	api.analytics.track(projectCreated, account, "", now)
	if len(api.analytics.queue) != 1 || (<-api.analytics.queue).source != sourceAPI {
		t.Fatal("the desktop setting changed service-origin capture")
	}

	api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	response = call(http.MethodPost, connectorUsagePath,
		`{"events":["connector_tool_completed:open_session","connector_tool_failed:open_session","connector_tool_completed:fetch_resource"]}`)
	if response.Code != http.StatusNoContent || len(api.analytics.usageQueue) != 1 {
		t.Fatal("open_session compatibility should acknowledge the batch without adding a PostHog event")
	}
	capture := <-api.analytics.usageQueue
	if capture.source != sourceConnector || text(capture.properties["tool"]) != "fetch_resource" {
		t.Fatalf("unexpected connector event: %s", capture.name)
	}
}

func TestDesktopUsagePostHogPayload(t *testing.T) {
	received := make(chan Object, analyticsQueueSize)
	sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var payload Object
		if r.Method != http.MethodPost || json.NewDecoder(r.Body).Decode(&payload) != nil {
			t.Error("invalid PostHog capture request")
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		received <- payload
		_, _ = w.Write([]byte(`{"status":1}`))
	}))
	defer sink.Close()

	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", endpoint: sink.URL, idSecret: []byte("fixture")})
	account := newID()
	now := time.Date(2026, 11, 24, 12, 1, 2, 0, time.UTC)
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	done := make(chan struct{})
	go func() { defer close(done); a.run(ctx) }()
	defer func() { cancel(); <-done }()

	var previousTime time.Time
	var distinctID string
	checkCapture := func(wantName, wantScreen string, wantSource analyticsSource) {
		t.Helper()
		select {
		case payload := <-received:
			props := object(payload["properties"])
			id := text(props["distinct_id"])
			if distinctID == "" {
				distinctID = id
			}
			if !strings.HasPrefix(id, "orka:") || id == account || id != distinctID {
				t.Fatal("expected one server-derived account pseudonym for both pipelines")
			}
			expectedProps := Object{
				"distinct_id": distinctID, "$process_person_profile": true, "$geoip_disable": true, "source": string(wantSource),
			}
			if wantSource == sourceDesktop {
				expectedProps["app_version"] = "0.3.21"
			}
			if wantScreen != "" {
				expectedProps["$screen_name"] = wantScreen
			}
			capturedAt, err := time.Parse(time.RFC3339Nano, text(payload["timestamp"]))
			if payload["api_key"] != "phc_fixture" || payload["event"] != wantName ||
				!reflect.DeepEqual(props, expectedProps) || len(payload) != 4 ||
				err != nil || !capturedAt.Truncate(time.Millisecond).After(previousTime) {
				t.Fatalf("unexpected capture for %s %s: %v", wantName, wantScreen, payload)
			}
			previousTime = capturedAt
		case <-ctx.Done():
			t.Fatalf("timed out waiting for %s %s", wantName, wantScreen)
		}
	}

	a.track(desktopSyncSeen, account, "0.3.21", now.Add(-2*time.Second))
	checkCapture(string(desktopSyncSeen), "", sourceDesktop)
	a.track(projectCreated, account, "", now.Add(-time.Second))
	checkCapture(string(projectCreated), "", sourceAPI)
	a.trackUsage(sourceDesktop, account, "0.3.21", now, []usageSignal{
		desktopUsageSignals["screen:projects"],
		desktopUsageSignals["screen:sessions"],
		desktopUsageSignals["feature:session_resumed"],
		desktopUsageSignals["screen:projects"],
	}...)
	// A following batch that arrives in the same millisecond still sorts last.
	a.trackUsage(sourceDesktop, strings.ToUpper(account), "0.3.21", now, []usageSignal{
		desktopUsageSignals["feature:skill_imported"],
		desktopUsageSignals["feature:memory_shared"],
		desktopUsageSignals["feature:settings_saved"],
		desktopUsageSignals["screen:plans"],
		desktopUsageSignals["screen:reviews"],
		desktopUsageSignals["screen:members"],
	}...)
	for _, want := range []struct{ event, screen string }{
		{event: "$screen", screen: "Projects"}, {event: "$screen", screen: "Sessions"},
		{event: "session_resumed", screen: ""}, {event: "$screen", screen: "Projects"},
		{event: "skill_imported", screen: ""}, {event: "memory_shared", screen: ""}, {event: "settings_saved", screen: ""},
		{event: "$screen", screen: "Plans"}, {event: "$screen", screen: "Reviews"}, {event: "$screen", screen: "Members"},
	} {
		checkCapture(want.event, want.screen, sourceDesktop)
	}
	a.trackUsage(sourceDashboard, account, "", now, dashboardUsageSignals["screen:library"], usageSignal{event: artifactDownloaded})
	checkCapture("$screen", "Library", sourceDashboard)
	checkCapture(artifactDownloaded, "", sourceDashboard)
}

func TestDesktopUsageLimitsPreserveMilestones(t *testing.T) {
	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	account := newID()
	now := time.Date(2026, 11, 24, 23, 59, 0, 0, time.UTC)
	batch := make([]usageSignal, usageBatchLimit)
	for i := range batch {
		batch[i] = desktopUsageSignals["feature:settings_saved"]
	}

	for range usageAccountLimit/len(batch) + 2 {
		a.trackUsage(sourceDesktop, account, "0.3.21", now, batch...)
	}
	if len(a.usageQueue) != usageAccountLimit || a.usageCount != usageAccountLimit {
		t.Fatal("desktop account budget failed")
	}

	for range usageQueueSize/len(batch) + 1 {
		a.trackUsage(sourceDesktop, newID(), "0.3.21", now, batch...)
	}
	if len(a.usageQueue) != usageQueueSize || a.usageCount != usageQueueSize {
		t.Fatal("desktop queue budget failed")
	}
	for range analyticsQueueSize {
		a.track(projectCreated, newID(), "", now)
	}
	if len(a.queue) != analyticsQueueSize || a.milestoneCount != analyticsQueueSize {
		t.Fatal("full desktop queue reduced milestone capacity")
	}

	for len(a.usageQueue) > 0 {
		<-a.usageQueue
	}
	a.usageCount = usageDailyLimit - 1
	a.trackUsage(sourceDesktop, newID(), "0.3.21", now, batch...)
	a.trackUsage(sourceDesktop, newID(), "0.3.21", now, batch...)
	if len(a.usageQueue) != 1 || a.usageCount != usageDailyLimit {
		t.Fatal("desktop per-process budget failed")
	}
	a.trackUsage(sourceDesktop, account, "0.3.21", now.Add(time.Minute), batch...)
	a.trackUsage(sourceDesktop, newID(), "0.3.21", now, batch...)
	if len(a.usageQueue) != len(batch)+1 || a.usageCount != len(batch) || len(a.usageAccounts) != 1 || a.milestoneCount != 0 {
		t.Fatal("UTC rollover should reset usage and milestones without accepting stale events")
	}
}

func TestUsageScreensReserveAccountCapacityForActions(t *testing.T) {
	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
	account := newID()
	now := time.Date(2026, 11, 24, 23, 59, 59, 999000000, time.UTC)
	desktopScreen := desktopUsageSignals["screen:projects"]
	dashboardScreen := dashboardUsageSignals["screen:library"]
	settingsSaved := desktopUsageSignals["feature:settings_saved"]
	sessionForked := desktopUsageSignals["feature:session_forked"]
	for i := range usageScreenLimit - 1 {
		if i%2 == 0 {
			a.trackUsage(sourceDesktop, account, "0.3.22", now, desktopScreen)
		} else {
			a.trackUsage(sourceDashboard, account, "", now, dashboardScreen)
		}
	}
	for range usageScreenLimit - 1 {
		<-a.usageQueue
	}

	a.trackUsage(sourceDesktop, account, "0.3.22", now, desktopScreen, settingsSaved, desktopScreen, sessionForked)
	a.trackUsage(sourceDashboard, account, "", now, dashboardScreen)
	if len(a.usageQueue) != 3 || a.usageCount != usageScreenLimit+2 || a.usageAccounts[account].screens != usageScreenLimit {
		t.Fatalf("unexpected screen budget consumption: %+v", a.usageAccounts[account])
	}
	for _, want := range []usageSignal{desktopScreen, settingsSaved, sessionForked} {
		if got := <-a.usageQueue; got.name != want.event || got.screen != want.screen {
			t.Fatal("mixed batch did not retain admissible screens and actions in order")
		}
	}

	for range usageAccountLimit - usageScreenLimit {
		a.trackUsage(sourceDashboard, account, "", now, usageSignal{event: artifactDownloaded})
	}
	if a.usageCount != usageAccountLimit || len(a.usageQueue) != usageAccountLimit-usageScreenLimit-2 {
		t.Fatal("verified dashboard outcomes must share the same total account budget")
	}
	lastAt := a.usageAccounts[account].lastAt
	for len(a.usageQueue) > 0 {
		<-a.usageQueue
	}
	a.trackUsage(sourceDashboard, account, "", now.Add(time.Millisecond), dashboardScreen)
	if len(a.usageQueue) != 1 || a.usageCount != 1 || a.usageAccounts[account].screens != 1 {
		t.Fatal("screen and total budgets should reset at UTC midnight")
	}
	if !(<-a.usageQueue).at.After(lastAt) {
		t.Fatal("budget rollover disturbed path ordering")
	}
}

func TestDesktopUsageDeliveryDoesNotBlockMilestones(t *testing.T) {
	usageStarted := make(chan struct{})
	allowUsage := make(chan struct{})
	milestoneReceived := make(chan struct{})
	sink := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var payload Object
		if json.NewDecoder(r.Body).Decode(&payload) != nil {
			t.Error("invalid PostHog capture request")
			return
		}
		switch payload["event"] {
		case "$screen":
			close(usageStarted)
			<-allowUsage
		case string(projectCreated):
			close(milestoneReceived)
		default:
			t.Errorf("unexpected event %v", payload["event"])
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	defer sink.Close()
	defer close(allowUsage)

	a := newProductAnalytics(analyticsConfig{token: "phc_fixture", endpoint: sink.URL, idSecret: []byte("fixture")})
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	// Keep the desktop request in flight even if the milestone worker regresses.
	a.client.Timeout = 0
	done := make(chan struct{})
	go func() { defer close(done); a.run(ctx) }()
	defer func() { cancel(); <-done }()

	account := newID()
	now := time.Now()
	a.trackUsage(sourceDesktop, account, "0.3.21", now, desktopUsageSignals["screen:projects"])
	select {
	case <-usageStarted:
	case <-ctx.Done():
		t.Fatal("desktop capture did not start")
	}
	a.track(projectCreated, account, "", now)
	select {
	case <-milestoneReceived:
	case <-ctx.Done():
		t.Fatal("in-flight desktop capture blocked milestone delivery")
	}
}

func TestDesktopUsageTimestampOrderingAtUTCMidnight(t *testing.T) {
	midnight := time.Date(2026, 11, 25, 0, 0, 0, 0, time.UTC)
	lastMillisecond := midnight.Add(-time.Millisecond)
	account := newID()
	signal := desktopUsageSignals["screen:sessions"]
	for _, tc := range []struct {
		name        string
		beforeCount int
	}{
		{name: "ends before midnight", beforeCount: 1},
		{name: "ends at midnight", beforeCount: 2},
		{name: "ends after midnight", beforeCount: 3},
	} {
		t.Run(tc.name, func(t *testing.T) {
			a := newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
			before := make([]usageSignal, tc.beforeCount)
			for i := range before {
				before[i] = signal
			}
			a.trackUsage(sourceDesktop, account, "0.3.21", lastMillisecond, before...)
			// A milestone request can advance the day before desktop usage resumes.
			a.track(projectCreated, account, "", midnight)
			a.trackUsage(sourceDesktop, account, "0.3.21", midnight, signal)

			if len(a.usageQueue) != tc.beforeCount+1 || a.usageCount != 1 || a.usageAccounts[account].count != 1 {
				t.Fatal("UTC rollover did not reset the desktop budgets")
			}
			for i := range tc.beforeCount + 1 {
				capture := <-a.usageQueue
				want := lastMillisecond.Add(time.Duration(i) * time.Millisecond)
				if !capture.at.Equal(want) {
					t.Fatalf("timestamp %d: got %s, want %s", i, capture.at, want)
				}
			}
		})
	}
}
