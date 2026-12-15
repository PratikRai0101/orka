package health

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"maps"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
)

const pollEvery = 30 * time.Second
const dashboardLivenessAlertID = "service:" + dashboardLivenessProbe

type Policy struct {
	Revision        int                     `json:"revision"`
	ServiceAlerts   bool                    `json:"serviceAlerts"`
	DiskAlerts      bool                    `json:"diskAlerts"`
	DiskFreePercent int                     `json:"diskFreePercent"`
	ErrorAlerts     bool                    `json:"errorAlerts"`
	ErrorPercent    int                     `json:"errorPercent"`
	CPUAlerts       bool                    `json:"cpuAlerts"`
	CPUPercent      int                     `json:"cpuPercent"`
	LatencyAlerts   bool                    `json:"latencyAlerts"`
	LatencyMillis   int                     `json:"latencyMs"`
	Notifications   map[string]Notification `json:"notifications"`
}

type Alert struct {
	ID       string    `json:"id"`
	Since    time.Time `json:"since"`
	Severity string    `json:"severity,omitempty"`
}

type alertState struct {
	Alert
	Delivered   bool   `json:"delivered"`
	Resolved    bool   `json:"resolved"`
	Destination string `json:"destination,omitempty"`
}

type persisted struct {
	Policy  Policy                `json:"policy"`
	Minutes []Minute              `json:"minutes"`
	Alerts  map[string]alertState `json:"alerts"`
}

// A rolled-back collector ignores this field. An active liveness alert would
// otherwise remain in its regular alert map without a corresponding probe.
type persistedFile struct {
	persisted
	DashboardLivenessAlert *alertState `json:"dashboardLivenessAlert,omitempty"`
}

type Snapshot struct {
	SampledAt         *time.Time     `json:"sampledAt"`
	Services          []Service      `json:"services"`
	Host              Host           `json:"host"`
	Traffic           TrafficSummary `json:"traffic"`
	TrafficOnline     bool           `json:"trafficOnline"`
	Policy            Policy         `json:"policy"`
	Alerts            []Alert        `json:"alerts"`
	Slack             string         `json:"slack"`
	SlackDestinations []string       `json:"slackDestinations,omitempty"`
}

type Monitor struct {
	mu          sync.Mutex
	key         string
	probes      []serviceProbe
	statePath   string
	slackURLs   map[string]string
	slackStatus string
	state       persisted
	stateDirty  bool
	streaks     map[string]int
	current     Snapshot
	hostSampler hostSampler
}

func ValidSlackWebhook(raw string) bool {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "https" || u.User != nil || u.Host != "hooks.slack.com" ||
		u.RawQuery != "" || u.Fragment != "" || u.ForceQuery || u.RawPath != "" {
		return false
	}
	parts := strings.Split(u.Path, "/")
	if len(parts) != 5 || parts[1] != "services" {
		return false
	}
	for _, part := range parts[2:] {
		if part == "" || strings.ContainsFunc(part, func(r rune) bool {
			return !('a' <= r && r <= 'z' || 'A' <= r && r <= 'Z' || '0' <= r && r <= '9')
		}) {
			return false
		}
	}
	return true
}

func NewMonitor(env map[string]string, path string) (*Monitor, error) {
	webhooks, err := configuredSlackWebhooks(env)
	if err != nil {
		return nil, err
	}
	m := &Monitor{
		key: Key(env["DASHBOARD_PROXY_SECRET"]), probes: probes(env["PUBLIC_URL"], env["DASHBOARD_URL"]),
		statePath: path, slackURLs: webhooks, slackStatus: "not_configured",
		streaks: make(map[string]int),
		state:   persisted{Policy: defaultPolicy(), Alerts: map[string]alertState{}},
	}
	if len(webhooks) > 0 {
		m.slackStatus = "configured"
	}
	bytes, err := os.ReadFile(path)
	if err == nil {
		stored := persistedFile{persisted: m.state}
		if json.Unmarshal(bytes, &stored) != nil || !validPolicy(stored.Policy) || stored.Alerts == nil {
			return nil, errors.New("invalid monitor state")
		}
		m.state = stored.persisted
		if stored.DashboardLivenessAlert != nil {
			m.state.Alerts[dashboardLivenessAlertID] = *stored.DashboardLivenessAlert
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, errors.New("cannot read monitor state")
	}
	if m.state.Policy.Notifications == nil {
		m.state.Policy.Notifications = map[string]Notification{}
	}
	for id, alert := range m.state.Alerts {
		if alert.Destination == "" {
			alert.Destination = "default"
		}
		if alert.Severity == "" {
			alert.Severity = (Policy{}).notificationFor(id).Severity
		}
		m.state.Alerts[id] = alert
	}
	m.current.Services = []Service{}
	for _, probe := range m.probes {
		m.current.Services = append(m.current.Services, Service{ID: probe.id, Status: "unknown"})
	}
	m.current.Traffic = summarize(m.state.Minutes)
	m.current.Alerts = []Alert{}
	return m, nil
}

func (m *Monitor) save(next persisted) error {
	tmp, err := os.CreateTemp(filepath.Dir(m.statePath), "health-*.tmp")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	stored := persistedFile{persisted: next}
	if alert, ok := next.Alerts[dashboardLivenessAlertID]; ok {
		stored.DashboardLivenessAlert = &alert
		stored.Alerts = maps.Clone(next.Alerts)
		delete(stored.Alerts, dashboardLivenessAlertID)
	}
	err = json.NewEncoder(tmp).Encode(stored)
	if err == nil {
		err = tmp.Sync()
	}
	closeErr := tmp.Close()
	if err = errors.Join(err, closeErr); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), m.statePath)
}

func (m *Monitor) flushState() {
	m.stateDirty = m.save(m.state) != nil
	if m.stateDirty {
		log.Print("health_monitor_state_write_failed")
	}
}

func (m *Monitor) Run(ctx context.Context) {
	ticker := time.NewTicker(pollEvery)
	defer ticker.Stop()
	for {
		m.sample(ctx)
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}

func (m *Monitor) sample(parent context.Context) {
	services := make([]Service, len(m.probes))
	var wg sync.WaitGroup
	for i, probe := range m.probes {
		wg.Go(func() { services[i] = probe.check(parent) })
	}
	ctx, cancel := context.WithTimeout(parent, defaultProbeTimeout)
	minutes, online := scrapeTraffic(ctx, m.key)
	cancel()
	host := m.hostSampler.sample()
	wg.Wait()
	if parent.Err() != nil {
		return
	}
	now := time.Now().UTC()
	m.recordSample(now, Snapshot{Services: services, Host: host, TrafficOnline: online}, minutes)
	m.deliver(parent)
}

func (m *Monitor) recordSample(now time.Time, snapshot Snapshot, minutes []Minute) {
	m.mu.Lock()
	defer m.mu.Unlock()
	previous := m.state.Minutes
	history := mergeMinutes(previous, minutes, now)
	snapshot.SampledAt, snapshot.Traffic = &now, summarize(history)
	m.current = snapshot
	m.state.Minutes = history
	historyChanged := len(history) != len(previous) ||
		len(history) > 0 && !history[len(history)-1].At.Equal(previous[len(previous)-1].At)
	if m.evaluate(now) || historyChanged || m.stateDirty {
		m.flushState()
	}
}

func mergeMinutes(previous, fetched []Minute, now time.Time) []Minute {
	cutoff := now.Truncate(time.Minute)
	cached := make(map[time.Time]Minute, 60)
	for _, list := range [][]Minute{previous, fetched} {
		for _, item := range list {
			at := item.At.UTC().Truncate(time.Minute)
			if !at.Before(cutoff.Add(-window)) && at.Before(cutoff) {
				item.At = at
				cached[at] = item
			}
		}
	}
	result := make([]Minute, 0, len(cached))
	for at := cutoff.Add(-window); at.Before(cutoff); at = at.Add(time.Minute) {
		if minute, exists := cached[at]; exists {
			result = append(result, minute)
		}
	}
	return result
}

func (m *Monitor) evaluate(now time.Time) bool {
	policy := m.state.Policy
	changed := false
	dashboardReachable := slices.ContainsFunc(m.current.Services, func(s Service) bool {
		return s.ID == dashboardLivenessProbe && s.Status == "healthy"
	})
	for _, s := range m.current.Services {
		// A failed bridge probe during a Dashboard outage cannot identify a separate API problem.
		bad := (s.Status == "down" || s.Status == "degraded") && (s.ID != dashboardBridgeProbe || dashboardReachable)
		changed = m.updateAlert("service:"+s.ID, policy.ServiceAlerts, bad, s.Status == "healthy", now) || changed
	}
	for id, disk := range map[string]*Capacity{"disk:root": m.current.Host.Root, "disk:data": m.current.Host.Data} {
		low := disk != nil && disk.freePercent() < float64(policy.DiskFreePercent)
		changed = m.updateAlert(id, policy.DiskAlerts, low, disk != nil && !low, now) || changed
	}
	counts, complete := recentTraffic(m.state.Minutes, now)
	fresh := m.current.TrafficOnline && complete
	high := counts.Requests >= 20 && float64(counts.Errors)*100/float64(counts.Requests) >= float64(policy.ErrorPercent)
	changed = m.updateAlert("errors", policy.ErrorAlerts, fresh && high, fresh && !high, now) || changed
	cpu := m.current.Host.CPUPercent
	changed = m.updateAlert("cpu", policy.CPUAlerts, cpu != nil && *cpu >= float64(policy.CPUPercent), cpu != nil && *cpu < float64(policy.CPUPercent), now) || changed
	badLatency, goodLatency := latencySignal(counts, policy.LatencyMillis)
	changed = m.updateAlert("latency", policy.LatencyAlerts, fresh && badLatency, fresh && goodLatency, now) || changed
	return changed
}

func (m *Monitor) updateAlert(id string, enabled, bad, good bool, now time.Time) bool {
	previous, exists := m.state.Alerts[id]
	if !bad || !enabled {
		delete(m.streaks, id)
	}
	if !enabled {
		delete(m.state.Alerts, id)
		return exists
	}
	if bad {
		if exists && !previous.Resolved {
			return false
		}
		m.streaks[id]++
		if m.streaks[id] < 3 {
			return false
		}
		notification := m.state.Policy.notificationFor(id)
		m.state.Alerts[id] = alertState{
			Alert: Alert{ID: id, Since: now, Severity: notification.Severity}, Destination: notification.Destination,
		}
		return true
	}
	if !good || !exists || previous.Resolved {
		return false
	}
	if previous.Delivered {
		previous.Resolved = true
		m.state.Alerts[id] = previous
	} else {
		delete(m.state.Alerts, id)
	}
	return true
}

func alertLabel(id string) string {
	switch id {
	case "disk:root":
		return "EC2 root disk low"
	case "disk:data":
		return "Orka EBS data disk low"
	case "errors":
		return "API server error rate high"
	case "cpu":
		return "EC2 CPU utilization high"
	case "latency":
		return "API p95 latency high"
	case "service:api":
		return "Orka API unavailable"
	case "service:auth":
		return "GoTrue unavailable"
	case "service:database":
		return "PostgreSQL unavailable"
	case "service:ingress":
		return "Caddy unavailable"
	case "service:monitor":
		return "Orka health monitor unavailable"
	case "service:publicAPI":
		return "Public API health check failed"
	case dashboardLivenessAlertID:
		return "Dashboard liveness check failed"
	case "service:" + dashboardBridgeProbe:
		return "Dashboard API readiness check failed"
	default:
		return "Health check failed"
	}
}

func (m *Monitor) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if r.Method == http.MethodGet && r.URL.Path == "/health" {
		writeJSON(w, map[string]bool{"ok": true})
		return
	}
	if r.URL.Path != "/snapshot" || !authorized(r, m.key) {
		http.NotFound(w, r)
		return
	}
	switch r.Method {
	case http.MethodGet:
		m.mu.Lock()
		view := m.current
		view.Policy = m.state.Policy
		view.Slack = m.slackStatus
		for _, destination := range slackDestinations {
			if m.slackURLs[destination.name] != "" {
				view.SlackDestinations = append(view.SlackDestinations, destination.name)
			}
		}
		view.Alerts = []Alert{}
		for _, state := range m.state.Alerts {
			if !state.Resolved {
				view.Alerts = append(view.Alerts, state.Alert)
			}
		}
		m.mu.Unlock()
		slices.SortFunc(view.Alerts, func(a, b Alert) int { return strings.Compare(a.ID, b.ID) })
		writeJSON(w, view)
	case http.MethodPost:
		m.updatePolicy(w, r)
	default:
		http.NotFound(w, r)
	}
}

func (m *Monitor) updatePolicy(w http.ResponseWriter, r *http.Request) {
	raw, err := io.ReadAll(http.MaxBytesReader(w, r.Body, PolicyBodyLimit))
	var form policyUpdate
	if err != nil || json.Unmarshal(raw, &form) != nil {
		http.Error(w, "Invalid alert settings", http.StatusBadRequest)
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	next, valid := form.apply(m.state.Policy)
	if !valid {
		http.Error(w, "Invalid alert settings", http.StatusBadRequest)
		return
	}
	if next.Revision != m.state.Policy.Revision {
		http.Error(w, "Alert settings changed", http.StatusConflict)
		return
	}
	next.Revision++
	state := m.state
	state.Policy = next
	state.Alerts = make(map[string]alertState, len(m.state.Alerts))
	for id, alert := range m.state.Alerts {
		if next.enabled(id) {
			if !alert.Delivered {
				notice := next.notificationFor(id)
				alert.Severity, alert.Destination = notice.Severity, notice.Destination
			}
			state.Alerts[id] = alert
		}
	}
	if err := m.save(state); err != nil {
		log.Print("health_monitor_policy_write_failed")
		http.Error(w, "Unable to save alert settings", http.StatusServiceUnavailable)
		return
	}
	m.state = state
	m.stateDirty = false
	clear(m.streaks)
	writeJSON(w, next)
}

func Run(ctx context.Context, env map[string]string) error {
	monitor, err := NewMonitor(env, "/var/lib/orka-health/state.json")
	if err != nil {
		return err
	}
	server := &http.Server{Addr: ":8081", Handler: monitor, ReadHeaderTimeout: 3 * time.Second, ReadTimeout: 5 * time.Second, WriteTimeout: 12 * time.Second, IdleTimeout: 20 * time.Second, MaxHeaderBytes: 8192}
	go monitor.Run(ctx)
	go func() {
		<-ctx.Done()
		shutdown, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		defer cancel()
		_ = server.Shutdown(shutdown)
	}()
	if err := server.ListenAndServe(); !errors.Is(err, http.ErrServerClosed) {
		return fmt.Errorf("health monitor: %w", err)
	}
	return nil
}
