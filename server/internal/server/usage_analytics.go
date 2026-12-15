package server

import (
	"bytes"
	"encoding/json"
	"io"
	"net/http"
	"strings"
	"time"
)

const (
	connectorUsagePath = "/v2/analytics/connector"
	desktopUsagePath   = "/v2/analytics/desktop"
	dashboardUsagePath = "/v2/analytics/dashboard"
	usageBatchLimit    = 16
	usageAccountLimit  = 180
	usageScreenLimit   = 45
	usageDailyLimit    = 5000
	usageQueueSize     = 224
)

type usageSignal struct {
	event      string
	screen     string
	properties Object
}

type usageAccount struct {
	count, screens int
	lastAt         time.Time
	recent         map[string]time.Time
}

const (
	artifactDownloaded = "artifact_downloaded"
	publicLinkCreated  = "public_link_created"
	publicLinkRevoked  = "public_link_revoked"
)

var desktopUsageSignals = map[string]usageSignal{
	"screen:projects":          {event: "$screen", screen: "Projects"},
	"screen:sessions":          {event: "$screen", screen: "Sessions"},
	"screen:memories":          {event: "$screen", screen: "Memories"},
	"screen:skills":            {event: "$screen", screen: "Skills"},
	"screen:plans":             {event: "$screen", screen: "Plans"},
	"screen:reviews":           {event: "$screen", screen: "Reviews"},
	"screen:members":           {event: "$screen", screen: "Members"},
	"screen:settings":          {event: "$screen", screen: "Settings"},
	"screen:logs":              {event: "$screen", screen: "Logs"},
	"feature:session_resumed":  {event: "session_resumed"},
	"feature:skill_imported":   {event: "skill_imported"},
	"feature:memory_shared":    {event: "memory_shared"},
	"feature:settings_saved":   {event: "settings_saved"},
	"feature:skill_shared":     {event: "skill_shared"},
	"feature:plan_shared":      {event: "plan_shared"},
	"feature:session_shared":   {event: "session_shared"},
	"feature:session_forked":   {event: "session_forked"},
	"feature:source_connected": {event: "source_connected"},
	"feature:review_decided":   {event: "review_decided"},
}

var dashboardUsageSignals = map[string]usageSignal{
	"screen:projects": {event: "$screen", screen: "Projects"},
	"screen:library":  {event: "$screen", screen: "Library"},
	"screen:account":  {event: "$screen", screen: "Account"},
}

func (a *API) usageAnalyticsEnabled() bool {
	return a.Settings.Mode == "cloud" && a.analytics != nil
}

func (a *API) captureDesktopUsage(w http.ResponseWriter, r *http.Request) error {
	versions := r.Header.Values(desktopVersionHeader)
	if len(versions) != 1 || !desktopVersion.MatchString(versions[0]) {
		return bad("Invalid request")
	}
	if r.URL.Path == connectorUsagePath {
		return a.captureUsage(w, r, sourceConnector, versions[0], nil)
	}
	return a.captureUsage(w, r, sourceDesktop, versions[0], desktopUsageSignals)
}

func (a *API) captureUsage(w http.ResponseWriter, r *http.Request, source analyticsSource, version string, allowed map[string]usageSignal) error {
	if r.URL.RawQuery != "" {
		return bad("Invalid request")
	}
	raw, err := readBytes(w, r, 4096)
	if err != nil {
		return err
	}
	items := decodeUsageEvents(raw)
	if len(items) == 0 || len(items) > usageBatchLimit {
		return bad("Invalid request")
	}

	signals := make([]usageSignal, 0, len(items))
	for _, item := range items {
		// Older desktop connectors send these two names. Accept the batch
		// without adding a new event to the PostHog catalogue.
		if source == sourceConnector && (item == "connector_tool_completed:open_session" || item == "connector_tool_failed:open_session") {
			continue
		}
		signal, valid := allowed[item]
		if !valid {
			signal, valid = productSignal(source, item)
		}
		if !valid {
			return bad("Invalid request")
		}
		signals = append(signals, signal)
	}
	// Authenticate against GoTrue without refreshing account profile data.
	account, verifiedEmail, err := a.verifiedAccount(r)
	if err != nil {
		return err
	}
	a.analytics.trackUsageWithVerifiedEmail(source, account, version, verifiedEmail, time.Now(), signals...)
	w.WriteHeader(http.StatusNoContent)
	return nil
}

// Read exactly one named member so duplicate "events" fields are invalid too.
func decodeUsageEvents(raw []byte) []string {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	if start, err := decoder.Token(); err != nil || start != json.Delim('{') {
		return nil
	}
	if key, err := decoder.Token(); err != nil || key != "events" {
		return nil
	}
	var events []string
	if decoder.Decode(&events) != nil {
		return nil
	}
	if end, err := decoder.Token(); err != nil || end != json.Delim('}') {
		return nil
	}
	if decoder.Decode(new(any)) != io.EOF {
		return nil
	}
	return events
}

func (a *productAnalytics) trackUsage(source analyticsSource, account, version string, now time.Time, signals ...usageSignal) {
	a.trackUsageWithVerifiedEmail(source, account, version, "", now, signals...)
}

func (a *productAnalytics) trackUsageWithVerifiedEmail(source analyticsSource, account, version, verifiedEmail string, now time.Time, signals ...usageSignal) {
	if !a.admitsPostHogSource(source) {
		return
	}
	account = strings.ToLower(account)
	a.mu.Lock()
	defer a.mu.Unlock()

	if !a.advanceDayLocked(now) {
		return
	}
	usage := a.usageAccounts[account]
	room := min(
		usageAccountLimit-usage.count,
		usageDailyLimit-a.usageCount,
		cap(a.usageQueue)-len(a.usageQueue),
		len(signals),
	)
	if room <= 0 {
		return
	}

	distinctID := a.distinctID(account)
	// Screen paths use millisecond timestamps to order events. A batch carries
	// only the signal sequence, so stamp distinct milliseconds in that order.
	at := now.UTC().Truncate(time.Millisecond)
	if !at.After(usage.lastAt) {
		at = usage.lastAt.Add(time.Millisecond)
	}
	var captured int
	for _, signal := range signals {
		if captured == room {
			break
		}
		// Multiple connector processes can share a cloud account. Coalesce read
		// loops before charging the user's budget, also covering short-lived CLI clients.
		if signal.event == "context_retrieved" || source == sourceConnector && strings.HasPrefix(signal.event, "connector_tool_") {
			key := string(source) + ":" + signal.event + ":" + text(signal.properties["tool"])
			if previous, ok := usage.recent[key]; ok && now.Sub(previous) < 5*time.Minute {
				continue
			}
			if usage.recent == nil {
				usage.recent = make(map[string]time.Time)
			}
			usage.recent[key] = now
		}
		if signal.screen != "" || strings.HasSuffix(signal.event, "_viewed") {
			if usage.screens >= usageScreenLimit {
				continue
			}
			usage.screens++
		}
		a.usageQueue <- analyticsCapture{
			name: signal.event, distinctID: distinctID, version: version, screen: signal.screen, source: source,
			at: at, verifiedEmail: verifiedEmail, properties: signal.properties,
		}
		verifiedEmail = ""
		usage.lastAt = at
		at = at.Add(time.Millisecond)
		captured++
	}
	if captured > 0 {
		usage.count += captured
		a.usageAccounts[account] = usage
		a.usageCount += captured
	}
}
