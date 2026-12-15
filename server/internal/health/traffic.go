package health

import (
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"io"
	"net/http"
	"slices"
	"strings"
	"sync"
	"time"
)

const MonitorURL = "http://health-monitor:8081"
const TrafficURL = "http://api:8082/traffic"
const window = 60 * time.Minute
const errorsPerMinute = 10
const recentErrorLimit = 30

var latencyBounds = [...]int{25, 50, 100, 250, 500, 1000, 2500, 5000, 10000, 30000}

type Counts struct {
	Requests     uint64                         `json:"requests"`
	ClientErrors uint64                         `json:"clientErrors"`
	Errors       uint64                         `json:"errors"`
	Latency      [len(latencyBounds) + 1]uint64 `json:"-"`
	latency      latencySample
}

func (c *Counts) add(b Counts) {
	if !c.latency.validFor(c.Requests) || !b.latency.validFor(b.Requests) || !c.latency.add(b.latency) {
		c.latency = latencySample{}
	}
	c.Requests += b.Requests
	c.ClientErrors += b.ClientErrors
	c.Errors += b.Errors
	for i, n := range b.Latency {
		c.Latency[i] += n
	}
}

type Route struct {
	Method string `json:"method"`
	Path   string `json:"path"`
}

type RouteCounts struct {
	Route
	Counts
	LatencyBuckets [len(latencyBounds) + 1]uint64 `json:"latencyBuckets"`
	LatencySample  *latencySample                 `json:"latencySample,omitempty"`
}

type ErrorEvent struct {
	Route
	At             time.Time `json:"at"`
	Status         int       `json:"status"`
	DurationMillis float64   `json:"durationMillis"`
}

type Minute struct {
	At           time.Time     `json:"at"`
	Routes       []RouteCounts `json:"routes"`
	RecentErrors []ErrorEvent  `json:"recentErrors,omitempty"`
}

type trafficMinute struct {
	routes       map[Route]Counts
	recentErrors []ErrorEvent
}

type Traffic struct {
	mu      sync.Mutex
	first   time.Time
	minutes map[time.Time]*trafficMinute
}

func NewTraffic(now time.Time) *Traffic {
	return &Traffic{first: now.UTC().Truncate(time.Minute).Add(time.Minute), minutes: make(map[time.Time]*trafficMinute)}
}

// Only fixed routes and templates leave the API. Paths, queries and methods
// supplied by a caller never become labels.
func routeFor(method, path string) Route {
	switch method {
	case "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS":
	default:
		method = "Other"
	}
	path = strings.TrimPrefix(path, "/internal/dashboard")
	switch path {
	case "/v2/health/admin", "/health":
		return Route{}
	case "/v2/instance", "/v2/sync/pull", "/v2/sync/push",
		"/v2/projects", "/v2/projects/action", "/v2/projects/capabilities", "/v2/projects/sources", "/v2/projects/sources/remove",
		"/v2/invites", "/v2/invites/preview", "/v2/invites/revoke", "/v2/join", "/v2/github/action", "/integrations/github/webhook",
		"/v2/governance/action", "/v2/sharing/selected", "/v2/sessions/copy", "/v2/sessions/resolve", "/v2/sessions/reconcile",
		"/v2/profile", "/v2/devices", "/v2/presence", "/v2/connector/tools",
		"/authorize", "/auth/authorize", "/auth/callback", "/auth/confirm", "/auth/verify", "/auth/otp", "/auth/token", "/auth/logout",
		"/auth/hooks/send-email", "/email-template", "/v2/desktop-updates", "/v2/desktop-updates/admin",
		"/v2/desktop-updates/automation/stage", "/v2/dashboard/access",
		"/v2/artifacts", "/v2/artifacts/detail", "/v2/artifacts/public", "/v2/artifacts/download", "/v2/artifact-links",
		"/v2/handoffs", "/v2/handoffs/public", "/v2/handoffs/public/download":
	default:
		switch {
		case strings.HasPrefix(path, "/v2/blobs/"):
			path = "/v2/blobs/{…}"
		case strings.HasPrefix(path, "/join/"):
			path = "/join/{token}"
		case strings.HasPrefix(path, "/v2/handoffs/") && strings.Count(path, "/") == 3:
			path = "/v2/handoffs/{id}"
		case strings.HasPrefix(path, "/mcp/source/"):
			path = "/mcp/source/{…}"
		default:
			path = "Other routes"
		}
	}
	return Route{Method: method, Path: path}
}

func (event ErrorEvent) valid(at time.Time) bool {
	return event.Status >= 500 && event.Status < 600 && event.DurationMillis >= 0 &&
		event.Route.Path != "" && event.Route.Path != "Other routes" && event.Route.Method != "Other" &&
		!event.At.IsZero() && event.At.Truncate(time.Minute).Equal(at) && routeFor(event.Method, event.Path) == event.Route
}

func newestErrors(events []ErrorEvent, limit int) []ErrorEvent {
	slices.SortStableFunc(events, func(a, b ErrorEvent) int { return b.At.Compare(a.At) })
	return events[:min(len(events), limit)]
}

type responseStatus struct {
	http.ResponseWriter
	status int
}

func (w *responseStatus) Unwrap() http.ResponseWriter { return w.ResponseWriter }

func (w *responseStatus) WriteHeader(code int) {
	if w.status == 0 && (code >= 200 || code == 101) {
		w.status = code
	}
	w.ResponseWriter.WriteHeader(code)
}

func (w *responseStatus) Write(body []byte) (int, error) {
	if w.status == 0 {
		w.WriteHeader(http.StatusOK)
	}
	return w.ResponseWriter.Write(body)
}

func (w *responseStatus) ReadFrom(source io.Reader) (int64, error) {
	if w.status == 0 {
		w.WriteHeader(http.StatusOK)
	}
	return io.Copy(w.ResponseWriter, source)
}

func (t *Traffic) Wrap(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		route := routeFor(r.Method, r.URL.Path)
		if route.Path == "" {
			next.ServeHTTP(w, r)
			return
		}
		start := time.Now()
		response := &responseStatus{ResponseWriter: w}
		next.ServeHTTP(response, r)
		t.record(route, response.status, start, time.Now())
	})
}

func (t *Traffic) record(route Route, status int, start, finish time.Time) {
	at := finish.UTC().Truncate(time.Minute)
	elapsed := max(0, finish.Sub(start))
	t.mu.Lock()
	defer t.mu.Unlock()
	if at.Before(t.first) {
		return
	}
	minute := t.minutes[at]
	if minute == nil {
		minute = &trafficMinute{routes: make(map[Route]Counts)}
		t.minutes[at] = minute
		for stamp := range t.minutes {
			if stamp.Before(at.Add(-window)) {
				delete(t.minutes, stamp)
			}
		}
	}
	count := minute.routes[route]
	if count.latency.Samples == count.Requests {
		nanos := uint64(elapsed)
		if !count.latency.add(latencySample{Samples: 1, TotalNanos: nanos, MaxNanos: nanos}) {
			count.latency = latencySample{}
		}
	}
	count.Requests++
	switch {
	case status >= 500:
		count.Errors++
		event := ErrorEvent{Route: route, At: finish.UTC(), Status: status, DurationMillis: durationMillis(uint64(elapsed))}
		if event.valid(at) {
			minute.recentErrors = newestErrors(append(minute.recentErrors, event), errorsPerMinute)
		}
	case status >= 400:
		count.ClientErrors++
	}
	i := 0
	for i < len(latencyBounds) && elapsed > time.Duration(latencyBounds[i])*time.Millisecond {
		i++
	}
	count.Latency[i]++
	minute.routes[route] = count
}

func (t *Traffic) completed(now time.Time) []Minute {
	end := now.UTC().Truncate(time.Minute)
	result := make([]Minute, 0, 60)
	t.mu.Lock()
	defer t.mu.Unlock()
	// Keep a complete zero-traffic minute distinct from an unsampled minute.
	start := end.Add(-window)
	if t.first.After(start) {
		start = t.first
	}
	for at := start; at.Before(end); at = at.Add(time.Minute) {
		minute := Minute{At: at, Routes: []RouteCounts{}}
		if bucket := t.minutes[at]; bucket != nil {
			for route, counts := range bucket.routes {
				row := RouteCounts{Route: route, Counts: counts, LatencyBuckets: counts.Latency}
				if counts.latency.validFor(counts.Requests) {
					row.LatencySample = &counts.latency
				}
				minute.Routes = append(minute.Routes, row)
			}
			minute.RecentErrors = slices.Clone(bucket.recentErrors)
		}
		result = append(result, minute)
	}
	return result
}

func Key(secret string) string {
	if len(secret) < 32 {
		return ""
	}
	h := hmac.New(sha256.New, []byte(secret))
	_, _ = h.Write([]byte("orka-managed-health-v1"))
	return hex.EncodeToString(h.Sum(nil))
}

func authorized(r *http.Request, key string) bool {
	return key != "" && subtle.ConstantTimeCompare([]byte(r.Header.Get("Authorization")), []byte("Bearer "+key)) == 1
}

func (t *Traffic) Handler(key string) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet || r.URL.Path != "/traffic" || !authorized(r, key) {
			http.NotFound(w, r)
			return
		}
		writeJSON(w, t.completed(time.Now()))
	})
}

func writeJSON(w http.ResponseWriter, data any) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(data)
}

type RouteSummary struct {
	Route
	Counts
	LatencySummary
}

type TrafficSummary struct {
	Counts
	LatencySummary
	CoveredMinutes int            `json:"coveredMinutes"`
	LatestAt       *time.Time     `json:"latestAt"`
	Series         []Point        `json:"series"`
	Routes         []RouteSummary `json:"routes"`
	RecentErrors   []ErrorEvent   `json:"recentErrors"`
}

type Point struct {
	At       time.Time `json:"at"`
	Requests uint64    `json:"requests"`
	Errors   uint64    `json:"errors"`
}

func summarize(minutes []Minute) TrafficSummary {
	out := TrafficSummary{CoveredMinutes: len(minutes), Series: []Point{}, Routes: []RouteSummary{}, RecentErrors: []ErrorEvent{}}
	routes := make(map[Route]Counts)
	for _, minute := range minutes {
		point := Point{At: minute.At}
		stamp := minute.At
		out.LatestAt = &stamp
		for _, entry := range minute.Routes {
			counts := entry.Counts
			counts.Latency = entry.LatencyBuckets
			if entry.LatencySample != nil {
				counts.latency = *entry.LatencySample
			}
			out.Counts.add(counts)
			point.Requests += counts.Requests
			point.Errors += counts.Errors
			combined := routes[entry.Route]
			combined.add(counts)
			routes[entry.Route] = combined
		}
		for _, event := range minute.RecentErrors[:min(len(minute.RecentErrors), errorsPerMinute)] {
			if event.valid(minute.At) {
				out.RecentErrors = append(out.RecentErrors, event)
			}
		}
		out.Series = append(out.Series, point)
	}
	for route, counts := range routes {
		out.Routes = append(out.Routes, RouteSummary{Route: route, Counts: counts, LatencySummary: counts.summarizeLatency()})
	}
	slices.SortFunc(out.Routes, func(a, b RouteSummary) int {
		if a.Errors != b.Errors {
			if a.Errors > b.Errors {
				return -1
			}
			return 1
		}
		if a.Requests != b.Requests {
			if a.Requests > b.Requests {
				return -1
			}
			return 1
		}
		return strings.Compare(a.Method+" "+a.Path, b.Method+" "+b.Path)
	})
	out.LatencySummary = out.Counts.summarizeLatency()
	out.RecentErrors = newestErrors(out.RecentErrors, recentErrorLimit)
	return out
}
