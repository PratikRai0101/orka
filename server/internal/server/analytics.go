package server

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net/http"
	"regexp"
	"strings"
	"sync"
	"time"
)

const (
	desktopVersionHeader = "X-Orka-Desktop-Version"
	analyticsQueueSize   = 256
	analyticsDailyLimit  = 5000
)

type productEvent string

const (
	desktopSyncSeen productEvent = "sync_registration_seen"
	projectCreated  productEvent = "project_created"
	projectJoined   productEvent = "project_joined"
)

var (
	analyticsToken = regexp.MustCompile(`^phc_[A-Za-z0-9_-]+$`)
	desktopVersion = regexp.MustCompile(`^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$`)
)

type analyticsConfig struct {
	token, endpoint string
	idSecret        []byte
	desktopDisabled bool
}

func postHogSettings(env map[string]string) (analyticsConfig, error) {
	token := env["ORKA_POSTHOG_PROJECT_TOKEN"]
	if token == "" {
		return analyticsConfig{}, nil
	}
	if !analyticsToken.MatchString(token) {
		return analyticsConfig{}, errors.New("ORKA_POSTHOG_PROJECT_TOKEN must be a PostHog project token")
	}
	region := env["ORKA_POSTHOG_REGION"]
	if region != "us" && region != "eu" {
		return analyticsConfig{}, errors.New("ORKA_POSTHOG_REGION must be us or eu")
	}
	idSecret, err := hex.DecodeString(env["ORKA_POSTHOG_ID_SECRET"])
	if err != nil || len(idSecret) != 32 {
		return analyticsConfig{}, errors.New("ORKA_POSTHOG_ID_SECRET must be 32 random hex-encoded bytes")
	}
	desktopEnabled := env["ORKA_POSTHOG_DESKTOP_ENABLED"]
	if desktopEnabled != "" && desktopEnabled != "true" && desktopEnabled != "false" {
		return analyticsConfig{}, errors.New("ORKA_POSTHOG_DESKTOP_ENABLED must be true or false")
	}
	return analyticsConfig{
		token: token, endpoint: "https://" + region + ".i.posthog.com/i/v0/e/", idSecret: idSecret,
		desktopDisabled: desktopEnabled == "false",
	}, nil
}

type analyticsCapture struct {
	name, distinctID, version, screen string
	properties                        Object
	anonymous                         bool
	verifiedEmail                     string
	source                            analyticsSource
	at                                time.Time
}

type analyticsSource string

const (
	sourceDesktop   analyticsSource = "desktop"
	sourceDashboard analyticsSource = "dashboard"
	sourceAPI       analyticsSource = "api"
	sourceConnector analyticsSource = "connector"
)

type analyticsKey struct {
	account string
	event   productEvent
}

type productAnalytics struct {
	config     analyticsConfig
	queue      chan analyticsCapture
	usageQueue chan analyticsCapture
	client     *http.Client

	mu                                      sync.Mutex
	day                                     time.Time
	seen                                    map[analyticsKey]struct{}
	usageAccounts                           map[string]usageAccount
	milestoneCount                          int
	usageCount                              int
	anonymousMinute                         time.Time
	anonymousDayCount, anonymousMinuteCount int
}

func newProductAnalytics(config analyticsConfig) *productAnalytics {
	if config.token == "" {
		return nil
	}
	return &productAnalytics{
		config:     config,
		queue:      make(chan analyticsCapture, analyticsQueueSize),
		usageQueue: make(chan analyticsCapture, usageQueueSize),
		client: &http.Client{
			Timeout: 2 * time.Second,
			CheckRedirect: func(*http.Request, []*http.Request) error {
				return http.ErrUseLastResponse
			},
		},
		seen:          make(map[analyticsKey]struct{}),
		usageAccounts: make(map[string]usageAccount),
	}
}

func (a *productAnalytics) admitsPostHogSource(source analyticsSource) bool {
	return a != nil && (!a.config.desktopDisabled || (source != sourceDesktop && source != sourceConnector))
}

func (a *productAnalytics) track(event productEvent, account, version string, now time.Time) {
	source := sourceAPI
	switch event {
	case desktopSyncSeen:
		if !desktopVersion.MatchString(version) {
			return
		}
		source = sourceDesktop
	case projectCreated, projectJoined:
		version = ""
	default:
		return
	}
	if !a.admitsPostHogSource(source) {
		return
	}

	key := analyticsKey{account: strings.ToLower(account), event: event}
	a.mu.Lock()
	defer a.mu.Unlock()

	if !a.advanceDayLocked(now) {
		return
	}
	if _, seen := a.seen[key]; seen || a.milestoneCount >= analyticsDailyLimit {
		return
	}

	eventData := analyticsCapture{
		name: string(event), distinctID: a.distinctID(key.account), version: version, source: source, at: now.UTC(),
	}
	select {
	case a.queue <- eventData:
		a.milestoneCount++
		if event == desktopSyncSeen {
			a.seen[key] = struct{}{}
		}
	default:
		// Product requests never wait for analytics delivery.
	}
}

func (a *productAnalytics) advanceDayLocked(now time.Time) bool {
	day := now.UTC().Truncate(24 * time.Hour)
	if day.After(a.day) {
		clear(a.seen)
		a.milestoneCount = 0
		// Ordered usage timestamps near midnight can extend into the next day.
		for account, usage := range a.usageAccounts {
			if usage.lastAt.Before(day) {
				delete(a.usageAccounts, account)
			} else {
				a.usageAccounts[account] = usageAccount{lastAt: usage.lastAt}
			}
		}
		a.anonymousDayCount = 0
		a.usageCount = 0
		a.day = day
	}
	return !day.Before(a.day)
}

func (a *productAnalytics) distinctID(account string) string {
	mac := hmac.New(sha256.New, a.config.idSecret)
	_, _ = mac.Write([]byte("orka-posthog-account:" + account))
	return "orka:" + hex.EncodeToString(mac.Sum(nil))
}

func (a *productAnalytics) run(ctx context.Context) {
	var usageWorker sync.WaitGroup
	usageWorker.Go(func() {
		a.runQueue(ctx, a.usageQueue, "usage_analytics_delivery_failed")
	})
	a.runQueue(ctx, a.queue, "product_analytics_delivery_failed")
	usageWorker.Wait()
}

func (a *productAnalytics) runQueue(ctx context.Context, queue <-chan analyticsCapture, warning string) {
	var lastWarning, emailDay time.Time
	acknowledgedEmails := make(map[string][sha256.Size]byte)
	for ctx.Err() == nil {
		select {
		case <-ctx.Done():
			return
		case capture := <-queue:
			var emailHash [sha256.Size]byte
			var knownEmail bool
			if capture.verifiedEmail != "" {
				if day := time.Now().UTC().Truncate(24 * time.Hour); day.After(emailDay) {
					clear(acknowledgedEmails)
					emailDay = day
				}
				emailHash = sha256.Sum256([]byte(capture.verifiedEmail))
				var previous [sha256.Size]byte
				previous, knownEmail = acknowledgedEmails[capture.distinctID]
				if knownEmail && previous == emailHash {
					capture.verifiedEmail = ""
				}
			}
			if a.send(ctx, capture) {
				// Remember only acknowledged updates, so a later batch can recover a failed delivery.
				if capture.verifiedEmail != "" && (knownEmail || len(acknowledgedEmails) < usageDailyLimit) {
					acknowledgedEmails[capture.distinctID] = emailHash
				}
			} else if ctx.Err() == nil && time.Since(lastWarning) >= 5*time.Minute {
				log.Print(warning)
				lastWarning = time.Now()
			}
		}
	}
}

func (a *productAnalytics) send(ctx context.Context, capture analyticsCapture) bool {
	properties := Object{
		"distinct_id": capture.distinctID, "$process_person_profile": !capture.anonymous, "$geoip_disable": true,
		"source": string(capture.source),
	}
	for key, value := range capture.properties {
		properties[key] = value
	}
	if capture.version != "" {
		properties["app_version"] = capture.version
	}
	if capture.screen != "" {
		properties["$screen_name"] = capture.screen
	}
	if !capture.anonymous && capture.verifiedEmail != "" {
		properties["$set"] = Object{"email": capture.verifiedEmail}
	}
	payload := Object{
		"api_key": a.config.token, "event": capture.name, "properties": properties, "timestamp": capture.at,
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, a.config.endpoint, bytes.NewReader(jsonBytes(payload)))
	if err != nil {
		return false
	}
	request.Header.Set("Content-Type", "application/json")
	response, err := a.client.Do(request)
	if err != nil {
		return false
	}
	defer response.Body.Close()
	if response.StatusCode == http.StatusNoContent {
		return true
	}
	if response.StatusCode != http.StatusOK {
		return false
	}
	// PostHog can report a quota drop in an HTTP 200 response.
	var acknowledgment struct {
		Status       json.RawMessage `json:"status"`
		QuotaLimited []string        `json:"quota_limited"`
	}
	return json.NewDecoder(io.LimitReader(response.Body, 4096)).Decode(&acknowledgment) == nil &&
		len(acknowledgment.QuotaLimited) == 0 &&
		(string(acknowledgment.Status) == "1" || string(acknowledgment.Status) == `"Ok"`)
}
