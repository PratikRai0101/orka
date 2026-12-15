package health

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const monitorTestKey = "a-test-secret-key-with-at-least-32-characters"

func TestHealthPolicyAccessPersistenceAndConflict(t *testing.T) {
	env := map[string]string{"DASHBOARD_PROXY_SECRET": monitorTestKey}
	path := filepath.Join(t.TempDir(), "state.json")
	monitor, err := NewMonitor(env, path)
	if err != nil {
		t.Fatal(err)
	}
	request := func(method, key, body string) *httptest.ResponseRecorder {
		r := httptest.NewRequest(method, "/snapshot", strings.NewReader(body))
		r.Header.Set("Authorization", "Bearer "+key)
		w := httptest.NewRecorder()
		monitor.ServeHTTP(w, r)
		return w
	}
	key := Key(monitorTestKey)
	if got := request("GET", monitorTestKey, "").Code; got != http.StatusNotFound {
		t.Fatalf("raw bridge secret accessed monitor: %d", got)
	}
	body := `{"revision":0,"serviceAlerts":false,"diskAlerts":true,"diskFreePercent":23,"errorAlerts":true,"errorPercent":5}`
	if got := request("POST", key, `{"revision":0}`).Code; got != http.StatusBadRequest {
		t.Fatalf("accepted incomplete rule: %d", got)
	}
	if got := request("POST", key, body).Code; got != http.StatusOK {
		t.Fatalf("couldn't save settings: %d", got)
	}
	if got := request("POST", key, body).Code; got != http.StatusConflict {
		t.Fatalf("stale revision could edit the policy: %d", got)
	}
	monitor, err = NewMonitor(env, path)
	if err != nil {
		t.Fatal(err)
	}
	var snapshot Snapshot
	response := request("GET", key, "")
	if response.Code != http.StatusOK || json.Unmarshal(response.Body.Bytes(), &snapshot) != nil ||
		snapshot.Policy.Revision != 1 || snapshot.Policy.DiskFreePercent != 23 || snapshot.Policy.ServiceAlerts {
		t.Fatalf("policy failed to persist: %s", response.Body.String())
	}
}

func TestAlertWaitsAndRecoversOnlyAfterKnownHealthy(t *testing.T) {
	var calls []string
	webhook := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		data, _ := io.ReadAll(r.Body)
		calls = append(calls, string(data))
		_, _ = io.WriteString(w, "ok")
	}))
	defer webhook.Close()
	m, err := NewMonitor(nil, filepath.Join(t.TempDir(), "state.json"))
	if err != nil {
		t.Fatal(err)
	}
	m.slackURLs["default"] = webhook.URL
	m.current.Services = []Service{{ID: "api", Status: "down"}}
	start := time.Now().UTC()
	for i := range 3 {
		changed := m.evaluate(start.Add(time.Duration(i) * pollEvery))
		if changed != (i == 2) {
			t.Fatalf("unexpected transition at observation %d", i+1)
		}
		m.deliver(context.Background())
	}
	m.current.Services[0].Status = "unknown"
	m.evaluate(start.Add(3 * pollEvery))
	m.deliver(context.Background())
	if len(calls) != 1 || !strings.Contains(calls[0], "Firing") {
		t.Fatalf("unexpected Slack calls before recovery: %v", calls)
	}
	m.current.Services[0].Status = "healthy"
	m.evaluate(start.Add(4 * pollEvery))
	m.deliver(context.Background())
	m.deliver(context.Background())
	if len(calls) != 2 || !strings.Contains(calls[1], "Recovered") || len(m.state.Alerts) != 0 {
		t.Fatalf("unexpected Slack calls after recovery: %v", calls)
	}
}

func TestDashboardLivenessAlertStateCanShareVolumeWithPreviousCollector(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.json")
	m, err := NewMonitor(nil, path)
	if err != nil {
		t.Fatal(err)
	}
	state := m.state
	state.Policy.DiskFreePercent = 42
	for _, id := range []string{"service:dashboard", dashboardLivenessAlertID} {
		state.Alerts[id] = alertState{
			Alert:     Alert{ID: id, Since: time.Now().UTC(), Severity: "critical"},
			Delivered: true, Destination: "default",
		}
	}
	if err := m.save(state); err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var legacy persisted
	if err := json.Unmarshal(raw, &legacy); err != nil {
		t.Fatal(err)
	}
	if len(legacy.Alerts) != 1 || !legacy.Alerts["service:dashboard"].Delivered || legacy.Policy.DiskFreePercent != 42 {
		t.Fatalf("old collector would see unexpected state: %+v", legacy)
	}
	m, err = NewMonitor(nil, path)
	if err != nil {
		t.Fatal(err)
	}
	if len(m.state.Alerts) != 2 || !m.state.Alerts[dashboardLivenessAlertID].Delivered {
		t.Fatalf("current collector did not recover liveness alert: %+v", m.state.Alerts)
	}
}

func TestTrafficAggregatesCompletedMinutesWithoutIdentifiers(t *testing.T) {
	start := time.Now().UTC().Truncate(time.Minute)
	stats := NewTraffic(start.Add(-time.Minute))
	route := routeFor("GET", "/join/fixture-secret")
	if route.Path != "/join/{token}" || routeFor("fixture-secret", "/arbitrary-fixture-secret").Method != "Other" {
		t.Fatalf("unsafe labels: %#v", route)
	}
	stats.record(route, http.StatusInternalServerError, start, start.Add(100*time.Millisecond))
	stats.record(route, http.StatusForbidden, start, start.Add(time.Second))
	stats.record(route, http.StatusOK, start, start.Add(2*time.Minute))
	traffic := summarize(stats.completed(start.Add(2 * time.Minute)))
	if traffic.CoveredMinutes != 2 || traffic.Requests != 2 || traffic.ClientErrors != 1 || traffic.Errors != 1 ||
		traffic.P95Millis == nil || *traffic.P95Millis != 1000 || traffic.Series[1].Requests != 0 {
		t.Fatalf("unexpected summary: %#v", traffic)
	}
	if got := mergeMinutes(nil, stats.completed(start.Add(2*time.Minute)), start.Add(61*time.Minute)); len(got) != 1 {
		t.Fatalf("expired history was retained: %v", got)
	}
}
