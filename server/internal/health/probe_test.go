package health

import (
	"bytes"
	"context"
	"crypto/tls"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestDashboardReadinessCanWaitPastLivenessDeadline(t *testing.T) {
	dashboard := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/livez":
			w.WriteHeader(http.StatusOK)
		case "/health":
			select {
			case <-time.After(defaultProbeTimeout + 100*time.Millisecond):
				w.WriteHeader(http.StatusOK)
			case <-r.Context().Done():
			}
		default:
			http.NotFound(w, r)
		}
	}))
	defer dashboard.Close()
	m, err := NewMonitor(nil, filepath.Join(t.TempDir(), "state.json"))
	if err != nil {
		t.Fatal(err)
	}
	services := probes("", dashboard.URL)
	m.probes = services[len(services)-2:]
	m.sample(context.Background())
	if len(m.current.Services) != 2 || m.current.Services[0].ID != dashboardLivenessProbe ||
		m.current.Services[0].Status != "healthy" || m.current.Services[1].ID != dashboardBridgeProbe ||
		m.current.Services[1].Status != "healthy" {
		t.Fatalf("expected separate healthy Dashboard probes: %+v", m.current.Services)
	}
}

func TestExternalProbeLogsFailureWithoutRequestData(t *testing.T) {
	var output bytes.Buffer
	previous := slog.Default()
	slog.SetDefault(slog.New(slog.NewJSONHandler(&output, nil)))
	t.Cleanup(func() { slog.SetDefault(previous) })
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/slow" {
			<-r.Context().Done()
			return
		}
		http.Error(w, "private response", http.StatusServiceUnavailable)
	}))
	defer server.Close()
	for _, tc := range []struct{ path, reason, status string }{
		{"/health", "http_status", "503"},
		{"/slow", "timeout", "0"},
	} {
		output.Reset()
		probe := serviceProbe{id: dashboardBridgeProbe, endpoint: server.URL + tc.path + "?token=private-query", external: true, timeout: 200 * time.Millisecond}
		if result := probe.check(context.Background()); result.Status != "down" {
			t.Fatalf("probe for %s is %s", tc.path, result.Status)
		}
		logLine := output.String()
		for _, expected := range []string{`"msg":"health_probe_failed"`, `"probe":"dashboard"`, `"elapsed_ms":`, `"reason":"` + tc.reason + `"`, `"http_status":` + tc.status} {
			if !strings.Contains(logLine, expected) {
				t.Errorf("missing %q in %s", expected, logLine)
			}
		}
		if strings.Contains(logLine, "private") || strings.Contains(logLine, server.URL) {
			t.Errorf("probe disclosed request or response data: %s", logLine)
		}
	}
}

func TestProbeFailureReasonClassifiesWrappedTransportErrors(t *testing.T) {
	for _, tc := range []struct {
		err    error
		reason string
	}{
		{&net.DNSError{IsNotFound: true}, "dns"},
		{&tls.CertificateVerificationError{Err: context.Canceled}, "tls"},
		{&net.OpError{Op: "dial", Err: context.Canceled}, "connect"},
	} {
		if got := probeFailureReason(&url.Error{Op: "Get", Err: tc.err}); got != tc.reason {
			t.Errorf("classified %T as %q, want %q", tc.err, got, tc.reason)
		}
	}
}

func TestDashboardProbeAlertsDistinguishBridgeFailureFromOutage(t *testing.T) {
	for _, tc := range []struct {
		name, alertProbe string
		offline          bool
	}{
		{"bridge returns 503", dashboardBridgeProbe, false},
		{"dashboard unreachable", dashboardLivenessProbe, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var recovered atomic.Bool
			dashboard := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path == "/health" && !recovered.Load() {
					w.WriteHeader(http.StatusServiceUnavailable)
					return
				}
				w.WriteHeader(http.StatusOK)
			}))
			defer dashboard.Close()
			if tc.offline {
				dashboard.Close()
			}
			m, err := NewMonitor(nil, filepath.Join(t.TempDir(), "state.json"))
			if err != nil {
				t.Fatal(err)
			}
			services := probes("", dashboard.URL)
			m.probes = services[len(services)-2:]
			for i := range 3 {
				m.sample(context.Background())
				if i < 2 && len(m.state.Alerts) != 0 {
					t.Fatalf("alert fired before three failures: %+v", m.state.Alerts)
				}
			}
			alertID := "service:" + tc.alertProbe
			if _, ok := m.state.Alerts[alertID]; !ok || len(m.state.Alerts) != 1 {
				t.Fatalf("want only %s, got %+v", alertID, m.state.Alerts)
			}
			if !tc.offline {
				recovered.Store(true)
				m.sample(context.Background())
				if len(m.state.Alerts) != 0 {
					t.Fatalf("alert did not clear after bridge returned 200: %+v", m.state.Alerts)
				}
			}
		})
	}
}
