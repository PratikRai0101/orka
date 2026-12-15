package server

import (
	"encoding/json"
	"net/http"
	"regexp"
	"strings"
)

// Keep the credential patterns and redaction placeholder in sync with
// apps/mac/src-tauri/src/session_redaction.rs. Reject instead of rewriting a
// snapshot the sender already reviewed.
var (
	handoffLink       = regexp.MustCompile(`/handoff/[[:xdigit:]]{64}(?:[^[:xdigit:]]|$)`)
	handoffSecretName = regexp.MustCompile(`(?i)(?:^|[^a-z0-9])(?:api[_ -]?key|token|secret|password|private[_ -]?key)(?:$|[^a-z0-9])`)
	handoffCredential = regexp.MustCompile(`\b(?:sk-[A-Za-z0-9_-]{20,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|AKIA[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{35}|xox[baprs]-[A-Za-z0-9-]{10,}|[sr]k_live_[A-Za-z0-9]{16,}|thencee_(?:cli|ticket|agent)_[A-Za-z0-9_-]{43})`)
	handoffBearer     = regexp.MustCompile(`(?i)\b(Bearer[ \t]+)[A-Za-z0-9._~+/-]+=*`)
	handoffPrivateKey = regexp.MustCompile(`(?s)-----BEGIN (?:[A-Z0-9]+ )?PRIVATE KEY-----.*?-----END (?:[A-Z0-9]+ )?PRIVATE KEY-----`)
	handoffAssignment = regexp.MustCompile(`(?m)^([ \t]*(?:export[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*[=:][ \t]*)[^\r\n]+`)
	// Go's \s is ASCII; Rust's regex also recognizes Unicode whitespace.
	handoffJSONString = regexp.MustCompile(`(?:("(?:\\[^\r\n]|[^"\\\r\n])*")[\s\v\x{85}\p{Z}]*:[\s\v\x{85}\p{Z}]*)?("(?:\\[^\r\n]|[^"\\\r\n])*")`)
)

const handoffRedacted = "[REDACTED]"

// credentialKinds names each pattern of handoffCredential, in the same order.
// A test keeps the two equal.
var credentialKinds = []struct{ kind, pattern string }{
	{"api_key", `sk-[A-Za-z0-9_-]{20,}`},
	{"github_token", `gh[pousr]_[A-Za-z0-9]{20,}`},
	{"github_token", `github_pat_[A-Za-z0-9_]{20,}`},
	{"aws_access_key", `AKIA[A-Z0-9]{16}`},
	{"google_api_key", `AIza[A-Za-z0-9_-]{35}`},
	{"slack_token", `xox[baprs]-[A-Za-z0-9-]{10,}`},
	{"stripe_key", `[sr]k_live_[A-Za-z0-9]{16,}`},
	{"thencee_credential", `thencee_(?:cli|ticket|agent)_[A-Za-z0-9_-]{43}`},
}

// credentialKindPatterns match one of credentialKinds from the first character.
var credentialKindPatterns = func() []*regexp.Regexp {
	patterns := make([]*regexp.Regexp, len(credentialKinds))
	for i, kind := range credentialKinds {
		patterns[i] = regexp.MustCompile(`^(?:` + kind.pattern + `)`)
	}
	return patterns
}()

// credentialPrefixes begin every match of handoffCredential, and the
// expression also needs a word boundary before them. Text without one of them
// at the start of a word can't hold such a credential, so the scan skips the
// expression, which reads about 40 MB a second. A test keeps them in step.
var credentialPrefixes = []string{"sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "AKIA", "AIza",
	"xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-", "sk_live_", "rk_live_", "thencee_cli_", "thencee_ticket_", "thencee_agent_"}

// mayHoldCredential reports whether one of credentialPrefixes starts a word in
// value, as \b sees words: ASCII letters, digits and underscores. Every prefix
// but AKIA and AIza holds a hyphen or an underscore, and text such as prose
// often has neither, which is quicker to find than each prefix.
func mayHoldCredential(value string) bool {
	if strings.IndexByte(value, '-') < 0 && strings.IndexByte(value, '_') < 0 &&
		!strings.Contains(value, "AKIA") && !strings.Contains(value, "AIza") {
		return false
	}
	for _, prefix := range credentialPrefixes {
		for from := 0; ; {
			at := strings.Index(value[from:], prefix)
			if at < 0 {
				break
			}
			at += from
			if at == 0 || !isWordByte(value[at-1]) {
				return true
			}
			from = at + 1
		}
	}
	return false
}

func isWordByte(b byte) bool {
	return b == '_' || '0' <= b && b <= '9' || 'a' <= b && b <= 'z' || 'A' <= b && b <= 'Z'
}

// secretLabels describe each kind of secret in a refusal, which never repeats
// the secret itself.
var secretLabels = map[string]string{
	"api_key": "an API key", "github_token": "a GitHub token", "aws_access_key": "an AWS access key",
	"google_api_key": "a Google API key", "slack_token": "a Slack token", "stripe_key": "a Stripe key",
	"thencee_credential": "a thencee credential", "private_key": "a private key", "handoff_link": "a handoff link",
	"bearer_token": "a bearer token", "secret_assignment": "a value assigned to a secret's name",
}

// credentialKind names the first high-confidence credential in value: a
// handoff link, a private key, or a provider's or thencee's key or token.
// Memories, plans and skills are refused only for these, not for the bearer
// and assignment rules that sessions also use.
func credentialKind(value string) string {
	if strings.Contains(value, "/handoff/") && handoffLink.MatchString(value) {
		return "handoff_link"
	}
	if strings.Contains(value, "PRIVATE KEY-----") && handoffPrivateKey.MatchString(value) {
		return "private_key"
	}
	if mayHoldCredential(value) {
		if at := handoffCredential.FindStringIndex(value); at != nil {
			for i, pattern := range credentialKindPatterns {
				if pattern.MatchString(value[at[0]:at[1]]) {
					return credentialKinds[i].kind
				}
			}
		}
	}
	return ""
}

func handoffHasSecret(value string) bool {
	return handoffSecretKind(value) != ""
}

// handoffSecretKind names the first secret in value that a handoff or a
// session may not carry: a high-confidence credential, a bearer token, or a
// value assigned to a secret's name. It is empty when there is none.
func handoffSecretKind(value string) string {
	if kind := credentialKind(value); kind != "" {
		return kind
	}
	if strings.ContainsAny(value, " \t") && handoffBearer.MatchString(value) {
		return "bearer_token"
	}
	// Markdown also treats a bare CR as a line break. Check assignments after
	// the same normalization so export cannot expose a newly visible value.
	if strings.ContainsAny(value, "=:") {
		for _, match := range handoffAssignment.FindAllStringSubmatch(handoffLineEndings.Replace(value), -1) {
			if handoffSecretName.MatchString(match[2]) && match[0][len(match[1]):] != handoffRedacted {
				return "secret_assignment"
			}
		}
	}
	for strings.ContainsRune(value, '"') {
		match := handoffJSONString.FindStringSubmatchIndex(value)
		if match == nil {
			break
		}
		var nested, key string
		if json.Unmarshal([]byte(value[match[4]:match[5]]), &nested) == nil {
			secretKey := match[2] >= 0 && json.Unmarshal([]byte(value[match[2]:match[3]]), &key) == nil && handoffSecretName.MatchString(key)
			if secretKey {
				if nested != handoffRedacted {
					return "secret_assignment"
				}
			} else if kind := handoffSecretKind(nested); kind != "" {
				return kind
			}
		}
		value = value[match[1]:]
	}
	return ""
}

// credentialDetected is the code of a refused upload that carries a secret.
const credentialDetected = "credential_detected"

// credentialRefusal refuses a memory, plan or skill that carries a
// high-confidence credential, naming its kind.
func credentialRefusal(kind string) *HTTPError {
	return &HTTPError{Status: http.StatusUnprocessableEntity, Code: credentialDetected, Detail: Object{"secretKind": kind},
		Message: "This item contains " + secretLabels[kind] + ". Remove it, then try again."}
}

// sessionCredentialRefusal refuses a session transcript that carries a
// secret. The status and message are the ones older apps already show.
func sessionCredentialRefusal(kind string) *HTTPError {
	return &HTTPError{Status: http.StatusBadRequest, Code: credentialDetected, Detail: Object{"secretKind": kind},
		Message: "Session contains unredacted credential material"}
}
