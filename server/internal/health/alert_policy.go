package health

import (
	"bytes"
	"encoding/json"
	"fmt"
	"regexp"
	"strings"
	"unicode"
)

const PolicyBodyLimit = 16 << 10

const (
	maxAlertMessageBytes = 500
	maxAlertMentions     = 10
)

var slackDestinations = []struct {
	name, variable string
}{
	{"default", "ORKA_HEALTH_SLACK_WEBHOOK"},
	{"warning", "ORKA_HEALTH_SLACK_WARNING_WEBHOOK"},
	{"critical", "ORKA_HEALTH_SLACK_CRITICAL_WEBHOOK"},
}

func configuredSlackWebhooks(env map[string]string) (map[string]string, error) {
	webhooks := make(map[string]string)
	for _, destination := range slackDestinations {
		if raw := env[destination.variable]; raw != "" {
			if !ValidSlackWebhook(raw) {
				return nil, fmt.Errorf("%s must be a Slack incoming webhook URL", destination.variable)
			}
			webhooks[destination.name] = raw
		}
	}
	return webhooks, nil
}

func ValidateSlackWebhooks(env map[string]string) error {
	_, err := configuredSlackWebhooks(env)
	return err
}

type Notification struct {
	Severity       string   `json:"severity"`
	Destination    string   `json:"destination"`
	Message        string   `json:"message"`
	Mentions       []string `json:"mentions"`
	IncludeContext bool     `json:"includeContext"`
}

func defaultPolicy() Policy {
	return Policy{
		ServiceAlerts: true, DiskAlerts: true, DiskFreePercent: 15, ErrorAlerts: true, ErrorPercent: 5,
		CPUPercent: 85, LatencyMillis: 1000, Notifications: map[string]Notification{},
	}
}

func validPolicy(p Policy) bool {
	if p.Revision < 0 || p.DiskFreePercent < 1 || p.DiskFreePercent > 95 ||
		p.ErrorPercent < 1 || p.ErrorPercent > 100 || p.CPUPercent < 1 || p.CPUPercent > 100 ||
		p.LatencyMillis < 1 || p.LatencyMillis > latencyBounds[len(latencyBounds)-1] {
		return false
	}
	for rule, notification := range p.Notifications {
		if !validNotification(rule, notification) {
			return false
		}
	}
	return true
}

var mentionPattern = regexp.MustCompile(`^(?:[UW][A-Z0-9]{2,31}|#[CG][A-Z0-9]{2,31}|here|channel)$`)

func validNotification(rule string, notification Notification) bool {
	switch rule {
	case "service", "disk", "errors", "cpu", "latency":
	default:
		return false
	}
	return (notification.Severity == "warning" || notification.Severity == "critical") &&
		(notification.Destination == "default" || notification.Destination == "warning" || notification.Destination == "critical") &&
		len(notification.Message) <= maxAlertMessageBytes &&
		!strings.Contains(strings.ToLower(notification.Message), "hooks.slack.com/services/") &&
		!strings.ContainsFunc(notification.Message, func(r rune) bool { return unicode.IsControl(r) && r != '\n' && r != '\t' }) &&
		notification.Mentions != nil && len(notification.Mentions) <= maxAlertMentions && validMentions(notification.Mentions)
}

func validMentions(mentions []string) bool {
	for _, mention := range mentions {
		if !mentionPattern.MatchString(mention) {
			return false
		}
	}
	return true
}

func ruleForAlert(id string) string {
	prefix, _, _ := strings.Cut(id, ":")
	return prefix
}

func (p Policy) notificationFor(id string) Notification {
	rule := ruleForAlert(id)
	if notice, configured := p.Notifications[rule]; configured {
		return notice
	}
	severity := "warning"
	if rule == "service" || rule == "errors" {
		severity = "critical"
	}
	return Notification{Severity: severity, Destination: "default"}
}

func (p Policy) enabled(id string) bool {
	switch ruleForAlert(id) {
	case "service":
		return p.ServiceAlerts
	case "disk":
		return p.DiskAlerts
	case "errors":
		return p.ErrorAlerts
	case "cpu":
		return p.CPUAlerts
	case "latency":
		return p.LatencyAlerts
	default:
		return false
	}
}

type policyUpdate struct {
	Revision        *int            `json:"revision"`
	ServiceAlerts   *bool           `json:"serviceAlerts"`
	DiskAlerts      *bool           `json:"diskAlerts"`
	DiskFreePercent *int            `json:"diskFreePercent"`
	ErrorAlerts     *bool           `json:"errorAlerts"`
	ErrorPercent    *int            `json:"errorPercent"`
	CPUAlerts       *bool           `json:"cpuAlerts"`
	CPUPercent      *int            `json:"cpuPercent"`
	LatencyAlerts   *bool           `json:"latencyAlerts"`
	LatencyMillis   *int            `json:"latencyMs"`
	Notifications   json.RawMessage `json:"notifications"`
}

func (form policyUpdate) apply(previous Policy) (Policy, bool) {
	if form.Revision == nil || form.ServiceAlerts == nil || form.DiskAlerts == nil ||
		form.DiskFreePercent == nil || form.ErrorAlerts == nil || form.ErrorPercent == nil {
		return Policy{}, false
	}
	next := previous
	next.Revision = *form.Revision
	next.ServiceAlerts, next.DiskAlerts, next.DiskFreePercent = *form.ServiceAlerts, *form.DiskAlerts, *form.DiskFreePercent
	next.ErrorAlerts, next.ErrorPercent = *form.ErrorAlerts, *form.ErrorPercent
	if form.CPUAlerts != nil {
		next.CPUAlerts = *form.CPUAlerts
	}
	if form.CPUPercent != nil {
		next.CPUPercent = *form.CPUPercent
	}
	if form.LatencyAlerts != nil {
		next.LatencyAlerts = *form.LatencyAlerts
	}
	if form.LatencyMillis != nil {
		next.LatencyMillis = *form.LatencyMillis
	}
	if len(form.Notifications) > 0 {
		notifications, ok := decodeNotifications(form.Notifications)
		if !ok {
			return Policy{}, false
		}
		next.Notifications = notifications
	}
	return next, validPolicy(next)
}

func decodeNotifications(data []byte) (map[string]Notification, bool) {
	var input map[string]struct {
		Severity       *string  `json:"severity"`
		Destination    *string  `json:"destination"`
		Message        *string  `json:"message"`
		Mentions       []string `json:"mentions"`
		IncludeContext *bool    `json:"includeContext"`
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&input) != nil || input == nil || len(input) > 5 {
		return nil, false
	}
	result := make(map[string]Notification, len(input))
	for key, notice := range input {
		if notice.Severity == nil || notice.Destination == nil || notice.Message == nil || notice.IncludeContext == nil {
			return nil, false
		}
		result[key] = Notification{
			Severity: *notice.Severity, Destination: *notice.Destination, Message: *notice.Message,
			Mentions: notice.Mentions, IncludeContext: *notice.IncludeContext,
		}
	}
	return result, true
}
