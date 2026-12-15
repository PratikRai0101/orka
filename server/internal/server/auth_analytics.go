package server

import (
	"encoding/json"
	"net/http"
	"time"
)

const lifecyclePath = "/v2/analytics/lifecycle"

// Each anonymous attempt has a new ID, no person, and an independent admission budget.
// None of the credentials, addresses, emails, redirects or request parameters enter the payload.
func (a *productAnalytics) anonymousAuth(source analyticsSource, name, method string, now time.Time) {
	if !a.admitsPostHogSource(source) {
		return
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if !a.advanceDayLocked(now) || a.anonymousDayCount >= 200 {
		return
	}
	minute := now.UTC().Truncate(time.Minute)
	if minute.After(a.anonymousMinute) {
		a.anonymousMinute = minute
		a.anonymousMinuteCount = 0
	}
	if a.anonymousMinuteCount >= 10 || len(a.usageQueue) >= cap(a.usageQueue)/2 {
		return
	}
	capture := analyticsCapture{name: name, source: source, anonymous: true, distinctID: newID(), at: now.UTC()}
	if method != "" {
		capture.properties = Object{"method": method}
	}
	a.usageQueue <- capture
	a.anonymousMinuteCount++
	a.anonymousDayCount++
}

func (a *productAnalytics) authResponse(path, verb, grant string, status int, data []byte, dashboard bool) {
	now := time.Now()
	var method string
	switch {
	case path == "/authorize":
		if status >= 300 && status < 400 {
			a.anonymousAuth(sourceAPI, "auth_signin_started", "github", now)
		}
		return
	case path == "/otp":
		// Mask non-existent accounts exactly like the user-facing endpoint.
		a.anonymousAuth(sourceAPI, "auth_signin_started", "magic_link", now)
		return
	case path == "/token" && grant == "password":
		method = "password"
		a.anonymousAuth(sourceAPI, "auth_signin_started", method, now)
	case path == "/token" && grant == "pkce":
		method = "pkce"
	case path == "/verify" && verb == http.MethodPost:
		method = "magic_link"
	case path == "/logout" && status >= 200 && status < 300:
		source := sourceAPI
		if dashboard {
			source = sourceDashboard
		}
		a.anonymousAuth(source, "auth_signout_completed", "", now)
		return
	default:
		return
	}
	if status < 200 || status >= 300 {
		a.anonymousAuth(sourceAPI, "auth_signin_failed", method, now)
		return
	}
	var issued struct {
		User struct {
			ID string `json:"id"`
		} `json:"user"`
	}
	if json.Unmarshal(data, &issued) == nil && validUUID(issued.User.ID) {
		a.trackUsage(sourceAPI, issued.User.ID, "", now, usageSignal{event: "auth_signin_completed", properties: Object{"method": method}})
	}
}

func (a *API) captureLifecycle(w http.ResponseWriter, r *http.Request) error {
	if r.URL.RawQuery != "" {
		return bad("Invalid request")
	}
	source := sourceDesktop
	if fromDashboard(r) {
		source = sourceDashboard
	} else if v := r.Header.Values(desktopVersionHeader); len(v) != 1 || !desktopVersion.MatchString(v[0]) {
		return bad("Invalid request")
	}
	raw, err := readBytes(w, r, 128)
	if err != nil {
		return err
	}
	events := decodeUsageEvents(raw)
	if len(events) != 1 || !(events[0] == "auth_signin_cancelled" || source == sourceDesktop && events[0] == "auth_signout_completed") {
		return bad("Invalid request")
	}
	a.analytics.anonymousAuth(source, events[0], "", time.Now())
	w.WriteHeader(http.StatusNoContent)
	return nil
}
