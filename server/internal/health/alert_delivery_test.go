package health

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestPolicyUpgradePreservesLegacyEditsAndValidatesNotifications(t *testing.T) {
	path := filepath.Join(t.TempDir(), "state.json")
	legacy := `{"policy":{"revision":7,"serviceAlerts":true,"diskAlerts":true,"diskFreePercent":15,"errorAlerts":true,"errorPercent":5},"alerts":{"service:api":{"id":"service:api","since":"2026-11-20T14:00:00Z","delivered":true,"resolved":false}}}`
	if err := os.WriteFile(path, []byte(legacy), 0600); err != nil {
		t.Fatal(err)
	}
	env := map[string]string{
		"DASHBOARD_PROXY_SECRET":             monitorTestKey,
		"ORKA_HEALTH_SLACK_CRITICAL_WEBHOOK": "https://hooks.slack.com/services/fixture/fixture/fixture",
	}
	monitor, err := NewMonitor(env, path)
	if err != nil {
		t.Fatal(err)
	}
	if policy := monitor.state.Policy; policy.Revision != 7 || policy.CPUAlerts || policy.LatencyAlerts ||
		policy.CPUPercent != 85 || policy.LatencyMillis != 1000 || len(policy.Notifications) != 0 {
		t.Fatalf("invalid legacy defaults: %+v", policy)
	}
	if alert := monitor.state.Alerts["service:api"]; alert.Destination != "default" || alert.Severity != "critical" || !alert.Delivered {
		t.Fatalf("legacy active incident did not retain default routing: %+v", alert)
	}
	request := func(method, body string) *httptest.ResponseRecorder {
		r := httptest.NewRequest(method, "/snapshot", strings.NewReader(body))
		r.Header.Set("Authorization", "Bearer "+Key(monitorTestKey))
		w := httptest.NewRecorder()
		monitor.ServeHTTP(w, r)
		return w
	}
	base := `{"revision":7,"serviceAlerts":true,"diskAlerts":true,"diskFreePercent":15,"errorAlerts":true,"errorPercent":5`
	invalid := []string{
		`,"cpuPercent":101`,
		`,"latencyMs":30001`,
		`,"notifications":null`,
		`,"notifications":{"service":{"severity":"critical","destination":"critical","message":"hello","mentions":["<@U123>"],"includeContext":true}}`,
		`,"notifications":{"errors":{"severity":"critical","destination":"https://example.test","message":"hello","mentions":[],"includeContext":true}}`,
		`,"notifications":{"disk":{"severity":"critical","destination":"critical","message":"https://hooks.slack.com/services/a/b/c","mentions":[],"includeContext":false}}`,
		`,"notifications":{"cpu":{"severity":"critical","destination":"critical","message":"hello","mentions":[]}}`,
		`,"notifications":{"unknown":{"severity":"critical","destination":"critical","message":"hello","mentions":[],"includeContext":true}}`,
	}
	for _, fields := range invalid {
		if w := request(http.MethodPost, base+fields+"}"); w.Code != http.StatusBadRequest {
			t.Fatalf("accepted invalid policy fields %s: HTTP %d", fields, w.Code)
		}
	}
	message := strings.Repeat("é", 251)
	if validNotification("errors", Notification{Severity: "critical", Destination: "critical", Message: message, Mentions: []string{}}) {
		t.Fatal("allowed a message exceeding its UTF-8 size bound")
	}
	advanced := base + `,"cpuAlerts":true,"cpuPercent":91,"latencyAlerts":true,"latencyMs":850,"notifications":{"errors":{"severity":"critical","destination":"critical","message":"Page ops","mentions":["U123","W456","#C123","#G456","here","channel"],"includeContext":true}}}`
	if w := request(http.MethodPost, advanced); w.Code != http.StatusOK {
		t.Fatalf("could not save extended policy: HTTP %d %s", w.Code, w.Body)
	}
	legacyUpdate := strings.Replace(base, `"revision":7`, `"revision":8`, 1) + "}"
	if w := request(http.MethodPost, legacyUpdate); w.Code != http.StatusOK {
		t.Fatalf("legacy policy update failed: HTTP %d", w.Code)
	}
	monitor, err = NewMonitor(env, path)
	if err != nil {
		t.Fatal(err)
	}
	var snapshot Snapshot
	response := request(http.MethodGet, "")
	if response.Code != http.StatusOK || json.Unmarshal(response.Body.Bytes(), &snapshot) != nil ||
		snapshot.Policy.Revision != 9 || !snapshot.Policy.CPUAlerts || snapshot.Policy.CPUPercent != 91 ||
		!snapshot.Policy.LatencyAlerts || snapshot.Policy.LatencyMillis != 850 ||
		snapshot.Policy.Notifications["errors"].Message != "Page ops" || !slices.Equal(snapshot.SlackDestinations, []string{"critical"}) ||
		strings.Contains(response.Body.String(), "hooks.slack.com") {
		t.Fatalf("extended state failed to survive legacy update and restart: %s", response.Body)
	}
	reset := strings.Replace(base, `"revision":7`, `"revision":9`, 1) + `,"notifications":{}}`
	if w := request(http.MethodPost, reset); w.Code != http.StatusOK || len(monitor.state.Policy.Notifications) != 0 {
		t.Fatalf("could not clear notification overrides: %s", w.Body)
	}
}

func TestAlertDeliveryRetriesAndRoutesRecoveryAfterReload(t *testing.T) {
	var mutex sync.Mutex
	webhooks := make(map[string][]slackMessage)
	receiver := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var notice slackMessage
		if r.Method != http.MethodPost || json.NewDecoder(r.Body).Decode(&notice) != nil {
			http.Error(w, "invalid delivery", http.StatusBadRequest)
			return
		}
		mutex.Lock()
		webhooks[r.URL.Path] = append(webhooks[r.URL.Path], notice)
		failure := r.URL.Path == "/critical" && len(webhooks[r.URL.Path]) == 1
		mutex.Unlock()
		if failure {
			http.Error(w, "temporary outage", http.StatusServiceUnavailable)
			return
		}
		_, _ = io.WriteString(w, "ok")
	}))
	defer receiver.Close()
	path := filepath.Join(t.TempDir(), "state.json")
	load := func() *Monitor {
		t.Helper()
		monitor, err := NewMonitor(nil, path)
		if err != nil {
			t.Fatal(err)
		}
		for _, alias := range []string{"default", "critical", "warning"} {
			monitor.slackURLs[alias] = receiver.URL + "/" + alias
		}
		return monitor
	}
	monitor := load()
	now := time.Now().UTC().Truncate(time.Minute)
	monitor.state.Policy.Notifications["errors"] = Notification{
		Severity: "critical", Destination: "critical", Message: "Plain text <@U999> @channel & status",
		Mentions: []string{"U123", "U123", "#C123", "here"}, IncludeContext: true,
	}
	monitor.state.Minutes = trafficFixture(now, 5, 10)
	monitor.current = Snapshot{SampledAt: &now, Host: Host{Root: &Capacity{TotalBytes: 100, AvailableBytes: 5}}, TrafficOnline: true,
		Traffic: TrafficSummary{RecentErrors: []ErrorEvent{
			{At: now.Add(-time.Minute), Route: Route{Method: "GET", Path: "/join/token-must-not-escape"}, Status: 503, DurationMillis: 123},
		}},
	}
	for range 3 {
		monitor.evaluate(now)
	}
	monitor.deliver(t.Context())
	if monitor.state.Alerts["errors"].Delivered || !monitor.state.Alerts["disk:root"].Delivered || monitor.slackStatus != "delivery_failed" {
		t.Fatal("a rejected delivery affected a different destination or was acknowledged")
	}
	monitor.deliver(t.Context())
	if !monitor.state.Alerts["errors"].Delivered || monitor.slackStatus != "delivered" {
		t.Fatal("the pending notification did not retry")
	}
	mutex.Lock()
	firing := webhooks["/critical"][1]
	defaultCalls := len(webhooks["/default"])
	mutex.Unlock()
	if defaultCalls != 1 || len(firing.Blocks) != 2 || firing.Parse != "none" || firing.UnfurlLinks || firing.UnfurlMedia ||
		firing.Blocks[0].Text.Type != "plain_text" || !strings.Contains(firing.Blocks[0].Text.Text, "<@U999> @channel") ||
		!strings.Contains(firing.Blocks[0].Text.Text, "GET /join/{token} · HTTP 503 · 123 ms") ||
		strings.Contains(firing.Blocks[0].Text.Text, "token-must-not-escape") ||
		firing.Blocks[1].Text.Type != "mrkdwn" || !firing.Blocks[1].Text.Verbatim ||
		firing.Blocks[1].Text.Text != "<@U123> <#C123> <!here>" {
		t.Fatalf("unexpected Slack message: %+v", firing)
	}
	edit := monitor.state.Policy
	edit.Notifications = map[string]Notification{
		"errors": {Severity: "warning", Destination: "warning", Mentions: []string{"channel"}},
	}
	if w := postPolicy(t, monitor, edit); w.Code != http.StatusOK {
		t.Fatalf("failed to update routing: HTTP %d %s", w.Code, w.Body)
	}
	monitor = load()
	monitor.state.Minutes = trafficFixture(now, 5, 0)
	monitor.current.TrafficOnline = true
	if !monitor.evaluate(now) || !monitor.state.Alerts["errors"].Resolved {
		t.Fatal("healthy traffic failed to recover the firing alert")
	}
	monitor.deliver(t.Context())
	mutex.Lock()
	defer mutex.Unlock()
	if len(webhooks["/critical"]) != 3 || len(webhooks["/warning"]) != 0 ||
		len(webhooks["/critical"][2].Blocks) != 1 || !strings.Contains(webhooks["/critical"][2].Text, "Recovered") {
		t.Fatalf("recovery did not retain the incident destination: %+v", webhooks)
	}
}

func TestCPUAndLatencyAlertsRequireKnownSignals(t *testing.T) {
	monitor, err := NewMonitor(nil, filepath.Join(t.TempDir(), "state.json"))
	if err != nil {
		t.Fatal(err)
	}
	monitor.state.Policy.CPUAlerts = true
	monitor.state.Policy.LatencyAlerts = true
	now := time.Now().UTC().Truncate(time.Minute)
	cpu := float64(monitor.state.Policy.CPUPercent)
	monitor.current.Host.CPUPercent = &cpu
	monitor.current.TrafficOnline = true
	monitor.state.Minutes = trafficFixture(now, 4, 0)
	for range 3 {
		monitor.evaluate(now)
	}
	if _, firing := monitor.state.Alerts["cpu"]; !firing {
		t.Fatal("CPU did not fire at the configured threshold")
	}
	if _, firing := monitor.state.Alerts["latency"]; firing {
		t.Fatal("incomplete traffic triggered latency alert")
	}
	monitor.state.Minutes = trafficFixture(now, 5, 0)
	for range 3 {
		monitor.evaluate(now)
	}
	if _, firing := monitor.state.Alerts["latency"]; !firing {
		t.Fatal("latency did not fire when the entire p95 bucket exceeded the threshold")
	}
	monitor.current.Host.CPUPercent = nil
	monitor.current.TrafficOnline = false
	monitor.evaluate(now)
	if len(monitor.state.Alerts) != 2 {
		t.Fatal("unknown signals recovered alerts")
	}
	cpu--
	monitor.current.Host.CPUPercent = &cpu
	monitor.current.TrafficOnline = true
	monitor.state.Minutes = trafficFixture(now, 5, 0)
	for i := range monitor.state.Minutes {
		buckets := &monitor.state.Minutes[i].Routes[0].LatencyBuckets
		clear(buckets[:])
		buckets[0] = 20
	}
	monitor.evaluate(now)
	if len(monitor.state.Alerts) != 0 {
		t.Fatal("known healthy signals failed to recover")
	}
	var overflow Counts
	overflow.Requests = 20
	overflow.Latency[len(latencyBounds)] = overflow.Requests
	if bad, good := latencySignal(overflow, latencyBounds[len(latencyBounds)-1]); !bad || good {
		t.Fatal("the overflow bucket failed to fire the largest supported latency threshold")
	}
}

func TestLatencyAlertOnlyTransitionsOnKnownThresholdComparison(t *testing.T) {
	now := time.Now().UTC().Truncate(time.Minute)
	start := now.Add(-time.Minute)
	for _, test := range []struct {
		name        string
		millis      []int
		bucketsOnly bool
		firing      bool
		recovered   bool
	}{
		{"501 ms with exact maximum", slices.Repeat([]int{501}, 20), false, false, true},
		{"501 ms legacy bucket only", slices.Repeat([]int{501}, 20), true, false, false},
		{"1000 ms with exact uniform samples", slices.Repeat([]int{1000}, 20), false, true, false},
		{"1000 ms legacy bucket only", slices.Repeat([]int{1000}, 20), true, false, false},
		{"mixed uncertain p95", append(slices.Repeat([]int{501}, 19), 1100), false, false, false},
		{"p95 bucket clearly above", append(slices.Repeat([]int{501}, 18), 1100, 1250), false, true, false},
		{"p95 bucket clearly below", append(slices.Repeat([]int{500}, 19), 1100), true, false, true},
	} {
		t.Run(test.name, func(t *testing.T) {
			traffic := NewTraffic(start.Add(-time.Minute))
			for _, millis := range test.millis {
				traffic.record(Route{Method: "GET", Path: "/v2/projects"}, http.StatusOK, start, start.Add(time.Duration(millis)*time.Millisecond))
			}
			minutes := traffic.completed(now)
			if test.bucketsOnly {
				minutes[0].Routes[0].LatencySample = nil
			}
			encoded, err := json.Marshal(minutes)
			if err != nil {
				t.Fatal(err)
			}
			var wireMinutes []Minute
			if err := json.Unmarshal(encoded, &wireMinutes); err != nil {
				t.Fatal(err)
			}
			counts, _ := recentTraffic(wireMinutes, now)
			firing, recovered := latencySignal(counts, 1000)
			if firing != test.firing || recovered != test.recovered {
				t.Fatalf("threshold result: firing=%t recovered=%t", firing, recovered)
			}
		})
	}
}

func TestDiskAlertContinuesWhenStateWritesFail(t *testing.T) {
	delivered := make(chan struct{}, 2)
	webhook := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		delivered <- struct{}{}
		_, _ = io.WriteString(w, "ok")
	}))
	defer webhook.Close()
	dir := filepath.Join(t.TempDir(), "unavailable")
	path := filepath.Join(dir, "state.json")
	monitor, err := NewMonitor(nil, path)
	if err != nil {
		t.Fatal(err)
	}
	monitor.slackURLs["default"] = webhook.URL
	snapshot := Snapshot{Host: Host{Root: &Capacity{TotalBytes: 100, AvailableBytes: 1}}}
	now := time.Now().UTC()
	for range 3 {
		monitor.recordSample(now, snapshot, nil)
	}
	if !monitor.stateDirty {
		t.Fatal("failed write did not schedule a retry")
	}
	monitor.deliver(t.Context())
	if len(delivered) != 1 || !monitor.state.Alerts["disk:root"].Delivered || !monitor.stateDirty {
		t.Fatal("disk alert stopped working when persistence failed")
	}
	edit := monitor.state.Policy
	edit.DiskAlerts = false
	if w := postPolicy(t, monitor, edit); w.Code != http.StatusServiceUnavailable ||
		!monitor.state.Policy.DiskAlerts || monitor.state.Policy.Revision != edit.Revision {
		t.Fatalf("failed policy write changed live settings: HTTP %d", w.Code)
	}
	if err := os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	monitor.recordSample(now, snapshot, nil)
	monitor.deliver(t.Context())
	reloaded, err := NewMonitor(nil, path)
	if err != nil {
		t.Fatal(err)
	}
	if len(delivered) != 1 || monitor.stateDirty || !reloaded.state.Alerts["disk:root"].Delivered {
		t.Fatal("restored persistence did not save the acknowledgement")
	}
}

func TestUndeliveredAlertCanMoveToWorkingDestination(t *testing.T) {
	delivered := make(chan slackMessage, 1)
	webhook := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var posted slackMessage
		if json.NewDecoder(r.Body).Decode(&posted) != nil {
			http.Error(w, "invalid delivery", http.StatusBadRequest)
			return
		}
		delivered <- posted
		_, _ = io.WriteString(w, "ok")
	}))
	defer webhook.Close()
	monitor, err := NewMonitor(nil, filepath.Join(t.TempDir(), "state.json"))
	if err != nil {
		t.Fatal(err)
	}
	monitor.slackURLs["warning"] = webhook.URL
	monitor.state.Policy.Notifications["service"] = Notification{Severity: "critical", Destination: "critical", Mentions: []string{}}
	snapshot := Snapshot{Services: []Service{{ID: "api", Status: "down"}}}
	now := time.Now().UTC()
	for range 3 {
		monitor.recordSample(now, snapshot, nil)
	}
	monitor.deliver(t.Context())
	if monitor.slackStatus != "delivery_failed" || monitor.state.Alerts["service:api"].Delivered {
		t.Fatal("unconfigured alias incorrectly acknowledged an alert")
	}
	edit := monitor.state.Policy
	edit.Notifications = map[string]Notification{
		"service": {Severity: "warning", Destination: "warning", Mentions: []string{}},
	}
	if w := postPolicy(t, monitor, edit); w.Code != http.StatusOK {
		t.Fatalf("could not reroute the alert: HTTP %d %s", w.Code, w.Body)
	}
	monitor.deliver(t.Context())
	if len(delivered) != 1 {
		t.Fatal("pending alert did not reach its working destination")
	}
	notice := <-delivered
	alert := monitor.state.Alerts["service:api"]
	if !alert.Delivered || alert.Destination != "warning" || alert.Severity != "warning" ||
		!strings.Contains(notice.Blocks[0].Text.Text, "warning") {
		t.Fatalf("unexpected rerouted alert: %+v", alert)
	}
}

func postPolicy(t *testing.T, monitor *Monitor, policy Policy) *httptest.ResponseRecorder {
	t.Helper()
	body, err := json.Marshal(policy)
	if err != nil {
		t.Fatal(err)
	}
	w := httptest.NewRecorder()
	monitor.updatePolicy(w, httptest.NewRequest(http.MethodPost, "/snapshot", strings.NewReader(string(body))))
	return w
}

func trafficFixture(now time.Time, minutes int, errors uint64) []Minute {
	var result []Minute
	for i := minutes; i > 0; i-- {
		entry := Minute{At: now.Add(-time.Duration(i) * time.Minute), Routes: []RouteCounts{{Counts: Counts{Requests: 20, Errors: errors}}}}
		entry.Routes[0].LatencyBuckets[6] = 20
		result = append(result, entry)
	}
	return result
}
