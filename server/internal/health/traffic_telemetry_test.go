package health

import (
	"encoding/json"
	"math"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestHandoffTrafficUsesFixedRouteLabels(t *testing.T) {
	for _, tc := range []struct{ method, url, want string }{
		{"POST", "/v2/handoffs", "/v2/handoffs"},
		{"GET", "/v2/handoffs", "/v2/handoffs"},
		{"DELETE", "/v2/handoffs/private-id", "/v2/handoffs/{id}"},
		{"GET", "/internal/dashboard/v2/handoffs/public?token=private-token", "/v2/handoffs/public"},
		{"GET", "/internal/dashboard/v2/handoffs/public/download?format=md&token=private-token", "/v2/handoffs/public/download"},
	} {
		r := httptest.NewRequest(tc.method, tc.url, nil)
		got := routeFor(r.Method, r.URL.Path)
		at := time.Date(2026, 10, 12, 13, 14, 0, 0, time.UTC)
		event := ErrorEvent{Route: got, At: at, Status: http.StatusInternalServerError}
		if got != (Route{Method: tc.method, Path: tc.want}) || !event.valid(at) {
			t.Fatalf("unexpected route for %s: %v", tc.method, got)
		}
	}
}

func TestTrafficLatencySummarySupportsMixedHistory(t *testing.T) {
	start := time.Date(2026, 10, 12, 13, 14, 0, 0, time.UTC)
	stats := NewTraffic(start.Add(-time.Minute))
	route := routeFor("GET", "/v2/projects")
	for _, group := range []struct {
		count   int
		elapsed time.Duration
	}{
		{50, 12_500 * time.Microsecond},
		{45, 72 * time.Millisecond},
		{4, 1010 * time.Millisecond},
		{1, 35 * time.Second},
	} {
		for range group.count {
			stats.record(route, http.StatusOK, start, start.Add(group.elapsed))
		}
	}
	raw, err := json.Marshal(stats.completed(start.Add(time.Minute)))
	if err != nil {
		t.Fatal(err)
	}
	var minutes []Minute
	if err := json.Unmarshal(raw, &minutes); err != nil {
		t.Fatal(err)
	}
	summary := summarize(minutes)
	if summary.Requests != 100 || len(summary.Routes) != 1 {
		t.Fatalf("unexpected traffic summary: %+v", summary)
	}
	for _, latency := range []LatencySummary{summary.LatencySummary, summary.Routes[0].LatencySummary} {
		if latency.P50Millis == nil || *latency.P50Millis != 25 || latency.P95Millis == nil || *latency.P95Millis != 100 ||
			latency.P99Millis == nil || *latency.P99Millis != 2500 {
			t.Fatalf("incorrect percentile estimates: %+v", latency)
		}
		const average = (50*12.5 + 45*72 + 4*1010 + 35_000) / 100
		if latency.AverageMillis == nil || math.Abs(*latency.AverageMillis-average) > 0.000_001 ||
			latency.MaxMillis == nil || *latency.MaxMillis != 35_000 {
			t.Fatalf("incorrect exact average or maximum: %+v", latency)
		}
	}

	legacy := RouteCounts{Route: route, Counts: Counts{Requests: 1}}
	legacy.LatencyBuckets[0] = 1
	older := Minute{At: start.Add(-time.Minute), Routes: []RouteCounts{legacy}}
	mixed := summarize(append([]Minute{older}, minutes...))
	if mixed.Requests != 101 || mixed.P50Millis == nil || *mixed.P50Millis != 25 ||
		mixed.AverageMillis != nil || mixed.MaxMillis != nil || mixed.Routes[0].AverageMillis != nil {
		t.Fatalf("mixed history should retain bucket estimates only: %+v", mixed)
	}

	overflow := RouteCounts{
		Route: route, Counts: Counts{Requests: 1},
		LatencySample: &latencySample{Samples: 1, TotalNanos: uint64(35 * time.Second), MaxNanos: uint64(35 * time.Second)},
	}
	overflow.LatencyBuckets[len(latencyBounds)] = 1
	tail := summarize([]Minute{{At: start, Routes: []RouteCounts{overflow}}})
	if tail.P50Millis != nil || tail.P95Millis != nil || tail.P99Millis != nil || tail.MaxMillis == nil || *tail.MaxMillis != 35_000 {
		t.Fatalf("the overflow bucket cannot invent a percentile: %+v", tail)
	}
	minutes[0].Routes[0].LatencySample.Samples--
	if invalid := summarize(minutes); invalid.AverageMillis != nil || invalid.MaxMillis != nil || invalid.P95Millis == nil {
		t.Fatalf("inconsistent exact sample count was accepted: %+v", invalid)
	}
}

func TestTrafficRecentErrorsBoundedAndCanonical(t *testing.T) {
	start := time.Date(2026, 10, 12, 13, 14, 0, 0, time.UTC)
	stats := NewTraffic(start.Add(-time.Minute))
	route := routeFor("GET", "/join/private-fixture-id")
	for i := range 4 {
		minute := start.Add(time.Duration(i) * time.Minute)
		for second := 14; second >= 1; second-- {
			finish := minute.Add(time.Duration(second) * time.Second)
			stats.record(route, http.StatusServiceUnavailable, finish.Add(-1250*time.Microsecond), finish)
		}
	}
	completed := stats.completed(start.Add(3 * time.Minute))
	if len(completed) != 3 || len(completed[0].RecentErrors) != errorsPerMinute {
		t.Fatalf("unexpected completed errors: %+v", completed)
	}
	if newest, oldest := completed[0].RecentErrors[0], completed[0].RecentErrors[errorsPerMinute-1]; !newest.At.Equal(start.Add(14*time.Second)) || !oldest.At.Equal(start.Add(5*time.Second)) {
		t.Fatalf("minute dropped the wrong events: newest=%+v oldest=%+v", newest, oldest)
	}
	all := summarize(stats.completed(start.Add(4 * time.Minute)))
	if len(all.RecentErrors) != recentErrorLimit || all.Errors != 56 ||
		!all.RecentErrors[0].At.Equal(start.Add(3*time.Minute+14*time.Second)) {
		t.Fatalf("unexpected error bounds or top event: %+v", all)
	}
	for _, event := range all.RecentErrors {
		if event.Method != "GET" || event.Path != "/join/{token}" || event.Status != 503 || event.DurationMillis != 1.25 {
			t.Fatalf("unexpected sanitized error: %+v", event)
		}
	}
	completed[0].RecentErrors[0].Path = "/join/private-fixture-id"
	completed[0].RecentErrors[1].At = start.Add(time.Minute)
	completed[0].RecentErrors[2].Status = http.StatusForbidden
	if filtered := summarize(completed); len(filtered.RecentErrors) != recentErrorLimit-3 {
		t.Fatalf("invalid cached events reached the summary: %+v", filtered.RecentErrors)
	}
}

func TestTrafficErrorWireDoesNotExposeRequestData(t *testing.T) {
	stats := NewTraffic(time.Now().Add(-time.Minute))
	handler := stats.Wrap(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		http.Error(w, "private-response-body", http.StatusBadGateway)
	}))
	for _, request := range []*http.Request{
		httptest.NewRequest("POST", "/v2/blobs/private-path?query=private-query", strings.NewReader("private-request-body")),
		httptest.NewRequest("POST", "/unknown/private-route", nil),
		httptest.NewRequest("PRIVATE-METHOD", "/v2/projects", nil),
	} {
		request.Header.Set("Authorization", "Bearer private-authorization")
		handler.ServeHTTP(httptest.NewRecorder(), request)
	}
	minutes := stats.completed(time.Now().Add(time.Minute))
	summary := summarize(minutes)
	if summary.Errors != 3 || len(summary.RecentErrors) != 1 || summary.RecentErrors[0].Path != "/v2/blobs/{…}" {
		t.Fatalf("unexpected public event labels: %+v", summary.RecentErrors)
	}
	for _, value := range []any{minutes, summary} {
		wire, err := json.Marshal(value)
		if err != nil || strings.Contains(strings.ToLower(string(wire)), "private-") {
			t.Fatalf("unsafe traffic data: %s (%v)", wire, err)
		}
	}
}
