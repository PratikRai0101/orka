package health

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"net/http"
	"slices"
	"strings"
	"time"
)

func recentTraffic(minutes []Minute, now time.Time) (Counts, bool) {
	var total Counts
	end := now.Truncate(time.Minute)
	start := end.Add(-5 * time.Minute)
	observed := 0
	for _, minute := range minutes {
		if minute.At.Before(start) || !minute.At.Before(end) {
			continue
		}
		observed++
		for _, route := range minute.Routes {
			counts := route.Counts
			counts.Latency = route.LatencyBuckets
			if route.LatencySample != nil {
				counts.latency = *route.LatencySample
			}
			total.add(counts)
		}
	}
	return total, observed == 5
}

func latencySignal(counts Counts, threshold int) (bad, good bool) {
	if counts.Requests < 20 {
		return false, false
	}
	if sample := counts.latency; sample.validFor(counts.Requests) {
		if sample.MaxNanos < uint64(threshold)*uint64(time.Millisecond) {
			return false, true
		}
		// A maximum equal to the exact mean means all requests took that time.
		if sample.TotalNanos/counts.Requests == sample.MaxNanos && sample.TotalNanos%counts.Requests == 0 {
			return true, false
		}
	}
	if !counts.hasLatencyBuckets() {
		return false, false
	}
	if upper := counts.p95(); upper != nil {
		i, _ := slices.BinarySearch(latencyBounds[:], *upper)
		// Requests in each noninitial bucket took strictly more than the prior
		// bound. An overlapping bucket does not prove a transition.
		return i > 0 && latencyBounds[i-1] >= threshold, *upper < threshold
	}
	return true, false // The verified p95 is in the overflow bucket.
}

type slackText struct {
	Type     string `json:"type"`
	Text     string `json:"text"`
	Verbatim bool   `json:"verbatim,omitempty"`
}

type slackBlock struct {
	Type string    `json:"type"`
	Text slackText `json:"text"`
}

type slackMessage struct {
	Text        string       `json:"text"`
	Blocks      []slackBlock `json:"blocks"`
	Parse       string       `json:"parse"`
	UnfurlLinks bool         `json:"unfurl_links"`
	UnfurlMedia bool         `json:"unfurl_media"`
}

type slackBatch struct {
	alerts  map[string]alertState
	message slackMessage
}

func (m *Monitor) deliver(ctx context.Context) {
	if len(m.slackURLs) == 0 {
		return
	}
	batches := m.pendingSlackBatches()
	if len(batches) == 0 {
		return
	}
	ctx, cancel := context.WithTimeout(ctx, 16*time.Second)
	defer cancel()
	sent := map[string]alertState{}
	for _, destination := range slackDestinations {
		batch := batches[destination.name]
		if batch != nil && postSlack(ctx, m.slackURLs[destination.name], batch.message) {
			maps.Copy(sent, batch.alerts)
			delete(batches, destination.name)
		}
	}

	m.mu.Lock()
	defer m.mu.Unlock()
	m.slackStatus = "delivered"
	if len(batches) != 0 {
		m.slackStatus = "delivery_failed"
	}
	changed := false
	for id, previous := range sent {
		current, exists := m.state.Alerts[id]
		if !exists || !current.Since.Equal(previous.Since) || current.Resolved != previous.Resolved || current.Delivered != previous.Delivered {
			continue
		}
		if previous.Resolved {
			delete(m.state.Alerts, id)
		} else {
			// The policy may have rerouted this pending incident while the
			// request was in flight. Recovery follows the acknowledged post.
			previous.Delivered = true
			m.state.Alerts[id] = previous
		}
		changed = true
	}
	if changed {
		m.flushState()
	}
}

func (m *Monitor) pendingSlackBatches() map[string]*slackBatch {
	m.mu.Lock()
	defer m.mu.Unlock()
	batches := make(map[string]*slackBatch)
	for _, id := range slices.Sorted(maps.Keys(m.state.Alerts)) {
		alert := m.state.Alerts[id]
		if alert.Delivered && !alert.Resolved {
			continue
		}
		batch := batches[alert.Destination]
		if batch == nil {
			batch = &slackBatch{
				alerts:  map[string]alertState{},
				message: slackMessage{Text: "Orka managed health", Parse: "none"},
			}
			batches[alert.Destination] = batch
		}
		batch.alerts[id] = alert
		transition := "Firing"
		if alert.Resolved {
			transition = "Recovered"
		}
		title := transition + " · " + alertLabel(id)
		batch.message.Text += "\n" + title
		notice := m.state.Policy.notificationFor(id)
		lines := []string{title + " · " + alert.Severity}
		if notice.Message != "" {
			lines = append(lines, notice.Message)
		}
		if notice.IncludeContext {
			lines = append(lines, m.alertContext(id)...)
		}
		batch.message.Blocks = append(batch.message.Blocks, slackBlock{
			Type: "section", Text: slackText{Type: "plain_text", Text: strings.Join(lines, "\n")},
		})
		if mentions := renderMentions(notice.Mentions); !alert.Resolved && mentions != "" {
			batch.message.Blocks = append(batch.message.Blocks, slackBlock{
				Type: "section", Text: slackText{Type: "mrkdwn", Text: mentions, Verbatim: true},
			})
		}
	}
	return batches
}

func renderMentions(mentions []string) string {
	var tokens []string
	for _, mention := range mentions {
		if !mentionPattern.MatchString(mention) {
			continue
		}
		prefix := "@"
		switch mention[0] {
		case '#':
			prefix = ""
		case 'h', 'c':
			prefix = "!"
		}
		token := "<" + prefix + mention + ">"
		if !slices.Contains(tokens, token) {
			tokens = append(tokens, token)
		}
	}
	return strings.Join(tokens, " ")
}

func (m *Monitor) alertContext(id string) []string {
	policy := m.state.Policy
	switch ruleForAlert(id) {
	case "service":
		for _, service := range m.current.Services {
			if "service:"+service.ID == id && service.Expected != nil && service.Healthy != nil {
				return []string{fmt.Sprintf("%d of %d expected endpoints healthy", *service.Healthy, *service.Expected)}
			}
		}
	case "disk":
		disk := m.current.Host.Root
		if id == "disk:data" {
			disk = m.current.Host.Data
		}
		if disk != nil && disk.TotalBytes > 0 {
			return []string{fmt.Sprintf("%.1f%% free · threshold %d%%", disk.freePercent(), policy.DiskFreePercent)}
		}
	case "cpu":
		if cpu := m.current.Host.CPUPercent; cpu != nil {
			return []string{fmt.Sprintf("%.1f%% CPU utilization · threshold %d%%", *cpu, policy.CPUPercent)}
		}
	case "errors", "latency":
		if m.current.SampledAt == nil || !m.current.TrafficOnline {
			return nil
		}
		counts, complete := recentTraffic(m.state.Minutes, *m.current.SampledAt)
		if !complete {
			return nil
		}
		if id == "latency" {
			if p95 := counts.p95(); p95 != nil {
				return []string{fmt.Sprintf("p95 ≤%d ms across %d requests · threshold %d ms", *p95, counts.Requests, policy.LatencyMillis)}
			}
			if counts.Latency[len(latencyBounds)] > counts.Requests/20 {
				return []string{fmt.Sprintf("p95 exceeds %d ms across %d requests", latencyBounds[len(latencyBounds)-1], counts.Requests)}
			}
			return nil
		}
		lines := []string{fmt.Sprintf("%d server errors in %d requests over 5 minutes · threshold %d%%", counts.Errors, counts.Requests, policy.ErrorPercent)}
		return append(lines, recentErrorContext(m.current.Traffic.RecentErrors, *m.current.SampledAt)...)
	}
	return nil
}

func recentErrorContext(events []ErrorEvent, sampledAt time.Time) []string {
	var lines []string
	end := sampledAt.Truncate(time.Minute)
	for _, event := range events {
		if event.Status < 500 || event.Status > 599 || event.At.Before(end.Add(-5*time.Minute)) || !event.At.Before(end) {
			continue
		}
		route := routeFor(event.Method, event.Path)
		if route.Path == "" {
			continue
		}
		lines = append(lines, fmt.Sprintf("%s %s · HTTP %d · %.0f ms", route.Method, route.Path, event.Status, event.DurationMillis))
		if len(lines) == 3 {
			break
		}
	}
	return lines
}

func postSlack(ctx context.Context, endpoint string, message slackMessage) bool {
	if endpoint == "" {
		return false
	}
	body, _ := json.Marshal(message)
	r, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(body))
	if err != nil {
		return false
	}
	r.Header.Set("Content-Type", "application/json")
	response, err := httpClient.Do(r)
	if err != nil {
		return false
	}
	defer response.Body.Close()
	reply, err := io.ReadAll(io.LimitReader(response.Body, 32))
	return response.StatusCode == http.StatusOK && err == nil && strings.TrimSpace(string(reply)) == "ok"
}
