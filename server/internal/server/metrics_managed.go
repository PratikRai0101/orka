//go:build orka_managed

package server

import (
	"context"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"sync"
	"time"
)

const metricsCacheTTL = 60 * time.Second

const metricsExcludedUsersCTE = `
	with excluded as (
		select user_id from orka.env_profiles
		where $1::boolean and email is not null and lower(split_part(email, '@', 2)) = any($2::text[])
	)`

var defaultMetricsExcludeDomains = []string{"quaylabs.dev"}

type metricsAdminResponse struct {
	Window          string              `json:"window"`
	WindowDays      int                 `json:"windowDays"`
	ExcludeInternal bool                `json:"excludeInternal"`
	AsOf            string              `json:"asOf"`
	GeneratedAt     string              `json:"generatedAt"`
	Teams           metricsTeamAdoption `json:"teams"`
}

type metricsQuery struct {
	window          string
	windowDays      int
	excludeInternal bool
}

type metricsScope struct {
	metricsQuery
	now     time.Time
	today   string
	domains []string
}

type metricsCacheKey struct {
	windowDays      int
	excludeInternal bool
}

type metricsCacheEntry struct {
	storedAt time.Time
	payload  metricsAdminResponse
}

type metricsCache struct {
	mu      sync.Mutex
	entries map[metricsCacheKey]metricsCacheEntry
	now     func() time.Time
}

func (c *metricsCache) currentTime() time.Time {
	if c.now != nil {
		return c.now().UTC()
	}
	return time.Now().UTC()
}

func (c *metricsCache) get(key metricsCacheKey, now time.Time) (metricsAdminResponse, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	entry, ok := c.entries[key]
	if !ok || now.Sub(entry.storedAt) >= metricsCacheTTL {
		return metricsAdminResponse{}, false
	}
	return entry.payload, true
}

func (c *metricsCache) set(key metricsCacheKey, now time.Time, payload metricsAdminResponse) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.entries == nil {
		c.entries = map[metricsCacheKey]metricsCacheEntry{}
	}
	c.entries[key] = metricsCacheEntry{storedAt: now, payload: payload}
}

func parseMetricsExcludeDomains(raw string) []string {
	var domains []string
	for _, part := range strings.Split(raw, ",") {
		domain := strings.TrimPrefix(strings.ToLower(strings.TrimSpace(part)), "@")
		if domain != "" && !slices.Contains(domains, domain) {
			domains = append(domains, domain)
		}
	}
	if len(domains) == 0 {
		return slices.Clone(defaultMetricsExcludeDomains)
	}
	return domains
}

func (a *API) metricsExcludeDomains() []string {
	if len(a.Settings.metricsExcludeDomains) > 0 {
		return a.Settings.metricsExcludeDomains
	}
	return defaultMetricsExcludeDomains
}

func (a *API) metricsAvailable() bool { return a.Settings.Mode == "cloud" }

func parseMetricsQuery(rawQuery string) (metricsQuery, error) {
	query, err := url.ParseQuery(rawQuery)
	if err != nil {
		return metricsQuery{}, bad("Invalid metrics query.")
	}
	for key, values := range query {
		if (key != "window" && key != "excludeInternal") || len(values) != 1 {
			return metricsQuery{}, bad("Invalid metrics query.")
		}
	}
	parsed := metricsQuery{window: query.Get("window"), excludeInternal: true}
	if parsed.window == "" {
		parsed.window = "30d"
	}
	switch parsed.window {
	case "7d":
		parsed.windowDays = 7
	case "14d":
		parsed.windowDays = 14
	case "30d":
		parsed.windowDays = 30
	default:
		return metricsQuery{}, bad("Window must be 7d, 14d, or 30d.")
	}
	if raw := query.Get("excludeInternal"); raw != "" {
		switch raw {
		case "1", "true":
			parsed.excludeInternal = true
		case "0", "false":
			parsed.excludeInternal = false
		default:
			return metricsQuery{}, bad("excludeInternal must be 1 or 0.")
		}
	}
	return parsed, nil
}

func (a *API) metricsAdmin(_ http.ResponseWriter, r *http.Request) (any, bool, error) {
	if !a.metricsAvailable() || !fromDashboard(r) || r.Method != http.MethodGet {
		return nil, false, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	_, email, err := a.verifiedAccount(r)
	if err != nil {
		return nil, false, err
	}
	permissions, err := a.readDashboardPermissions(r.Context(), email)
	if err != nil {
		return nil, false, err
	}
	if !permissions.Metrics.allows(dashboardView) {
		return nil, false, &HTTPError{Status: http.StatusForbidden, Message: "Metrics access is required."}
	}
	query, err := parseMetricsQuery(r.URL.RawQuery)
	if err != nil {
		return nil, false, err
	}
	now := a.metrics.currentTime()
	key := metricsCacheKey{windowDays: query.windowDays, excludeInternal: query.excludeInternal}
	if cached, ok := a.metrics.get(key, now); ok {
		return cached, false, nil
	}
	scope := metricsScope{
		metricsQuery: query,
		now:          now,
		today:        now.UTC().Format(time.DateOnly),
		domains:      a.metricsExcludeDomains(),
	}
	payload, err := a.loadMetricsAdmin(r.Context(), scope)
	if err != nil {
		return nil, false, err
	}
	a.metrics.set(key, now, payload)
	return payload, false, nil
}

func (a *API) loadMetricsAdmin(ctx context.Context, scope metricsScope) (metricsAdminResponse, error) {
	teams, err := a.loadTeamAdoption(ctx, scope)
	if err != nil {
		return metricsAdminResponse{}, err
	}
	return metricsAdminResponse{
		Window:          scope.window,
		WindowDays:      scope.windowDays,
		ExcludeInternal: scope.excludeInternal,
		AsOf:            scope.today,
		GeneratedAt:     scope.now.UTC().Format(time.RFC3339),
		Teams:           teams,
	}, nil
}
