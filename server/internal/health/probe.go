package health

import (
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"strings"
	"sync"
	"syscall"
	"time"
)

const (
	defaultProbeTimeout    = 5 * time.Second
	dashboardBridgeTimeout = 10 * time.Second
	dashboardBridgeProbe   = "dashboard"
	dashboardLivenessProbe = "dashboardLive"
)

type Service struct {
	ID       string `json:"id"`
	Status   string `json:"status"`
	Running  *int   `json:"running"`
	Healthy  *int   `json:"healthy"`
	Expected *int   `json:"expected"`
}

type serviceProbe struct {
	id       string
	endpoint string
	external bool
	timeout  time.Duration
}

func probes(public, dashboard string) []serviceProbe {
	return []serviceProbe{
		{id: "api", endpoint: "http://api:8080/health"},
		{id: "auth", endpoint: "http://auth:9999/health"},
		{id: "database", endpoint: "tcp://db:5432"},
		{id: "ingress", endpoint: "tcp://caddy:443"},
		{id: "monitor", endpoint: "http://health-monitor:8081/health"},
		{id: "publicAPI", endpoint: probeURL(public, "/health"), external: true},
		{id: dashboardLivenessProbe, endpoint: probeURL(dashboard, "/livez"), external: true},
		{id: dashboardBridgeProbe, endpoint: probeURL(dashboard, "/health"), external: true, timeout: dashboardBridgeTimeout},
	}
}

func probeURL(origin, path string) string {
	if origin == "" {
		return ""
	}
	return origin + path
}

var httpClient = &http.Client{
	Timeout:       defaultProbeTimeout,
	CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
}

// Probe timeouts come from each request context. Traffic and webhook requests
// retain the shorter client-wide timeout.
var probeClient = &http.Client{CheckRedirect: httpClient.CheckRedirect}

func (p serviceProbe) check(parent context.Context) Service {
	s := Service{ID: p.id, Status: "unknown"}
	if p.endpoint == "" {
		return s
	}
	u, err := url.Parse(p.endpoint)
	if err != nil {
		return s
	}
	timeout := p.timeout
	if timeout == 0 {
		timeout = defaultProbeTimeout
	}
	ctx, cancel := context.WithTimeout(parent, timeout)
	defer cancel()
	if p.external {
		started := time.Now()
		status, err := probeHTTP(ctx, u.String())
		if status == http.StatusOK {
			s.Status = "healthy"
			return s
		}
		s.Status = "down"
		if parent.Err() == nil {
			slog.Warn("health_probe_failed", "probe", p.id, "elapsed_ms", time.Since(started).Milliseconds(),
				"reason", probeFailureReason(err), "http_status", status)
		}
		return s
	}

	expected := 1
	s.Expected = &expected
	resolver := net.Resolver{}
	addresses, err := resolver.LookupNetIP(ctx, "ip", u.Hostname())
	if err != nil {
		var dns *net.DNSError
		if !errors.As(err, &dns) || !dns.IsNotFound {
			return s
		}
	}
	running, healthy := len(addresses), 0
	var wg sync.WaitGroup
	results := make(chan bool, running)
	for _, address := range addresses {
		wg.Go(func() { results <- probeReplica(ctx, *u, address) })
	}
	wg.Wait()
	close(results)
	for ok := range results {
		if ok {
			healthy++
		}
	}
	s.Running, s.Healthy = &running, &healthy
	switch {
	case healthy == 0:
		s.Status = "down"
	case healthy < running || healthy < expected:
		s.Status = "degraded"
	default:
		s.Status = "healthy"
	}
	return s
}

func probeReplica(ctx context.Context, u url.URL, address netip.Addr) bool {
	u.Host = net.JoinHostPort(address.String(), u.Port())
	if u.Scheme != "tcp" {
		status, _ := probeHTTP(ctx, u.String())
		return status == http.StatusOK
	}
	dialer := net.Dialer{}
	connection, err := dialer.DialContext(ctx, "tcp", u.Host)
	if err != nil {
		return false
	}
	_ = connection.Close()
	return true
}

func probeHTTP(ctx context.Context, endpoint string) (int, error) {
	r, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return 0, err
	}
	response, err := probeClient.Do(r)
	if err != nil {
		return 0, err
	}
	defer response.Body.Close()
	return response.StatusCode, nil
}

func probeFailureReason(err error) string {
	var networkError net.Error
	var dnsError *net.DNSError
	var certificateError *tls.CertificateVerificationError
	var recordError tls.RecordHeaderError
	var alertError tls.AlertError
	var operationError *net.OpError
	switch {
	case err == nil:
		return "http_status"
	case errors.As(err, &dnsError):
		return "dns"
	case errors.As(err, &networkError) && networkError.Timeout():
		return "timeout"
	case errors.As(err, &certificateError), errors.As(err, &recordError), errors.As(err, &alertError):
		return "tls"
	case errors.As(err, &operationError) && operationError.Op == "dial":
		return "connect"
	default:
		return "transport"
	}
}

func scrapeTraffic(ctx context.Context, key string) ([]Minute, bool) {
	if key == "" {
		return nil, false
	}
	r, _ := http.NewRequestWithContext(ctx, http.MethodGet, TrafficURL, nil)
	r.Header.Set("Authorization", "Bearer "+key)
	response, err := httpClient.Do(r)
	if err != nil {
		return nil, false
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return nil, false
	}
	var minutes []Minute
	err = json.NewDecoder(io.LimitReader(response.Body, 8<<20)).Decode(&minutes)
	return minutes, err == nil
}

type Capacity struct {
	TotalBytes     uint64 `json:"totalBytes"`
	AvailableBytes uint64 `json:"availableBytes"`
}

func (c Capacity) freePercent() float64 {
	return float64(c.AvailableBytes) * 100 / float64(c.TotalBytes)
}

type Host struct {
	Root       *Capacity      `json:"root"`
	Data       *Capacity      `json:"data"`
	Memory     *Capacity      `json:"memory"`
	Load1      *float64       `json:"load1"`
	CPUPercent *float64       `json:"cpuPercent,omitempty"`
	CPUCores   *int           `json:"cpuCores,omitempty"`
	Processes  *HostProcesses `json:"processes,omitempty"`
}

func (sampler *hostSampler) sample() Host {
	out := Host{Root: disk("/run/orka-root-disk"), Data: disk("/run/orka-data-disk")}
	if bytes, err := os.ReadFile("/proc/meminfo"); err == nil {
		var total, available uint64
		var present bool
		for _, line := range strings.Split(string(bytes), "\n") {
			if strings.HasPrefix(line, "MemTotal:") {
				_, _ = fmt.Sscanf(line, "MemTotal: %d", &total)
			}
			if strings.HasPrefix(line, "MemAvailable:") {
				n, _ := fmt.Sscanf(line, "MemAvailable: %d", &available)
				present = n == 1
			}
		}
		if total > 0 && present {
			out.Memory = &Capacity{TotalBytes: total * 1024, AvailableBytes: available * 1024}
		}
	}
	if bytes, err := os.ReadFile("/proc/loadavg"); err == nil {
		out.Load1, out.Processes = parseLoadAverage(string(bytes))
	}
	sampler.applyCPU(&out, readProcStat())
	return out
}

func disk(path string) *Capacity {
	var stat syscall.Statfs_t
	if syscall.Statfs(path, &stat) != nil || stat.Blocks == 0 || stat.Bsize <= 0 {
		return nil
	}
	return &Capacity{TotalBytes: stat.Blocks * uint64(stat.Bsize), AvailableBytes: stat.Bavail * uint64(stat.Bsize)}
}
