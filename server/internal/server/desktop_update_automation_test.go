package server

import (
	"crypto"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"encoding/base64"
	"net/http"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/coreos/go-oidc/v3/oidc"
	"github.com/jackc/pgx/v5"
)

func TestDesktopUpdateWorkflowAuthorization(t *testing.T) {
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now()
	verifier := oidc.NewVerifier(desktopUpdateIssuer, &oidc.StaticKeySet{PublicKeys: []crypto.PublicKey{&key.PublicKey}},
		&oidc.Config{ClientID: desktopUpdateAudience, SupportedSigningAlgs: []string{oidc.RS256}, Now: func() time.Time { return now }})
	base := Object{
		"iss": desktopUpdateIssuer, "aud": desktopUpdateAudience, "exp": now.Add(time.Minute).Unix(),
		"repository": desktopUpdateRepository, "repository_id": "1440041279",
		"workflow_ref": desktopUpdateRepository + "/" + desktopUpdateWorkflow + "@refs/heads/main",
		"environment":  desktopUpdateEnvironment,
	}
	token := func(field string, value any) string {
		t.Helper()
		claims := Object{}
		for name, claim := range base {
			claims[name] = claim
		}
		if field != "" {
			claims[field] = value
		}
		encoding := base64.RawURLEncoding
		input := encoding.EncodeToString([]byte(`{"alg":"RS256","typ":"JWT"}`)) + "." + encoding.EncodeToString(jsonBytes(claims))
		digest := sha256.Sum256([]byte(input))
		signature, err := rsa.SignPKCS1v15(rand.Reader, key, crypto.SHA256, digest[:])
		if err != nil {
			t.Fatal(err)
		}
		return "Bearer " + input + "." + encoding.EncodeToString(signature)
	}
	valid := token("", nil)
	if !authorizedDesktopUpdateWorkflow(t.Context(), verifier, valid) {
		t.Fatal("protected workflow token was rejected")
	}
	for _, test := range []struct {
		field string
		value any
	}{
		{"repository", "example/orka"}, {"repository_id", "100"},
		{"workflow_ref", desktopUpdateRepository + "/" + desktopUpdateWorkflow + "@refs/heads/topic"},
		{"workflow_ref", desktopUpdateRepository + "/.github/workflows/other.yml@refs/heads/main"},
		{"environment", "test"}, {"iss", "https://example.test"}, {"aud", "other"},
		{"aud", []string{desktopUpdateAudience, "other"}}, {"exp", now.Add(-time.Minute).Unix()},
	} {
		if authorizedDesktopUpdateWorkflow(t.Context(), verifier, token(test.field, test.value)) {
			t.Errorf("accepted workflow token with %s = %v", test.field, test.value)
		}
	}
	if authorizedDesktopUpdateWorkflow(t.Context(), verifier, valid+"x") {
		t.Fatal("accepted a modified JWT signature")
	}
}

func TestDesktopUpdatePublicFeedRequiresTrustedLiveArchive(t *testing.T) {
	key, privateKey, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now()
	notes := "Release notes"
	release := &desktopRelease{
		Version: "1.2.3", Notes: &notes, URL: "https://github.com/quaylabshq/orka/releases/download/v1.2.3/Orka-update.zip",
		SHA256: strings.Repeat("a", 64), Size: 1000, Architectures: []string{"x86_64", "arm64"}, MinimumMacOS: "12.0.0", DataEpoch: 3,
	}
	policy := desktopPublicPolicy{Schema: 1, Sequence: 4, Expires: now.Add(time.Hour).Unix(), Release: release,
		Withdrawn: []string{}, MinimumVersion: "0.0.0"}
	encoded := func(value any) []byte {
		payload := jsonBytes(value)
		return jsonBytes(desktopUpdateManifest{
			Payload: base64.StdEncoding.EncodeToString(payload), Signature: base64.StdEncoding.EncodeToString(ed25519.Sign(privateKey, payload)),
		})
	}

	result, err := verifyDesktopPublicFeed(encoded(policy), key, now)
	if err != nil || result.Release == nil {
		t.Fatalf("trusted fresh release was rejected: %v", err)
	}
	if result.payloadSHA256 != bytesHash(jsonBytes(policy)) {
		t.Fatal("the verified snapshot did not retain the identity of the signed payload")
	}
	approved := Object{"version": release.Version, "sha256": release.SHA256}
	if !matchingDesktopFeed(approved, Object{"version": result.Release.Version, "sha256": result.Release.SHA256}) ||
		matchingDesktopFeed(approved, Object{"version": result.Release.Version, "sha256": strings.Repeat("b", 64)}) {
		t.Fatal("publication must match both version and archive digest")
	}
	policy.Withdrawn = []string{release.Version}
	if result, err := verifyDesktopPublicFeed(encoded(policy), key, now); err != nil || result.Release != nil {
		t.Fatalf("withdrawn release appeared live: %v", err)
	}
	policy.Expires = now.Unix()
	if _, err := verifyDesktopPublicFeed(encoded(policy), key, now); err == nil {
		t.Fatal("accepted an expired policy")
	}
	policy.Expires = now.Add(time.Hour).Unix()
	if _, err := verifyDesktopPublicFeed(encoded(policy), make(ed25519.PublicKey, ed25519.PublicKeySize), now); err == nil {
		t.Fatal("accepted a policy signed by an untrusted key")
	}
}

func TestDesktopUpdatePublicFeedObservation(t *testing.T) {
	databaseURL := os.Getenv("ORKA_TEST_DESKTOP_FEED_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("requires the disposable desktop update integration database")
	}
	ctx := t.Context()
	db, err := pgx.Connect(ctx, databaseURL)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close(ctx)
	tx, err := db.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(ctx)
	q := &Queries{ctx: ctx, db: tx}
	key, _, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().UTC().Truncate(time.Second)
	stale := now.Add(-3 * time.Minute)
	release := &desktopRelease{Version: "1.2.3", SHA256: strings.Repeat("a", 64)}
	policy := desktopPublicPolicy{Sequence: 4, Expires: now.Add(time.Hour).Unix(), Release: release, payloadSHA256: strings.Repeat("b", 64)}
	expectVersion := func(version string) {
		t.Helper()
		feed := currentDesktopPublicFeed(q, key)
		if q.Err() != nil || text(feed["version"]) != version || (version == "" && feed != nil) {
			t.Fatalf("read feed = %v, want available version %q: %v", feed, version, q.Err())
		}
	}

	observeDesktopPublicFeed(q, key, policy, stale)
	expectVersion("")

	older := policy
	older.Sequence--
	observeDesktopPublicFeed(q, key, older, now)
	expectVersion("")

	conflicting := policy
	conflicting.payloadSHA256 = strings.Repeat("c", 64)
	observeDesktopPublicFeed(q, key, conflicting, now)
	expectVersion("")

	observeDesktopPublicFeed(q, key, policy, now)
	expectVersion(release.Version)
	observeDesktopPublicFeed(q, key, policy, stale)
	expectVersion(release.Version)

	next := policy
	next.Sequence++
	next.payloadSHA256 = strings.Repeat("d", 64)
	next.Release = &desktopRelease{Version: "1.2.4", SHA256: strings.Repeat("e", 64)}
	observeDesktopPublicFeed(q, key, next, now)
	expectVersion(next.Release.Version)
	observeDesktopPublicFeed(q, key, policy, now.Add(time.Second))
	expectVersion(next.Release.Version)

	next.Sequence++
	next.Expires = now.Add(-time.Second).Unix()
	observeDesktopPublicFeed(q, key, next, now)
	expectVersion("")
}

func TestDesktopPublicationMatchesOnlyItsDispatch(t *testing.T) {
	job := Object{"version": "1.2.3", "attempt": "unique-attempt"}
	run := desktopWorkflowRun{
		ID: 1234, Title: "macOS update · promote 1.2.3 · unique-attempt", Event: "workflow_dispatch",
		Branch: "main", Path: desktopUpdateWorkflow,
	}
	run.Repository.ID, run.HeadRepository.ID = desktopUpdateRepositoryID, desktopUpdateRepositoryID
	if !run.matches(job) {
		t.Fatal("matching workflow run was rejected")
	}
	run.Title = "macOS update · promote 1.2.3"
	if run.matches(job) {
		t.Fatal("matched an unrelated manual promotion")
	}
	run.Title += " · unique-attempt"
	run.HeadRepository.ID = 42
	if run.matches(job) {
		t.Fatal("matched a workflow from another repository")
	}
}

func TestDesktopPublicationLookupFailure(t *testing.T) {
	now := time.Now()
	for _, test := range []struct {
		status int
		age    time.Duration
		failed bool
	}{
		{http.StatusUnauthorized, time.Second, true},
		{http.StatusForbidden, time.Second, true},
		{http.StatusNotFound, time.Second, false},
		{http.StatusNotFound, 4 * time.Minute, true},
		{http.StatusTooManyRequests, 4 * time.Minute, false},
		{http.StatusServiceUnavailable, 4 * time.Minute, false},
	} {
		if result := terminalDesktopUpdateLookup(test.status, now.Add(-test.age).Format(time.RFC3339Nano), now); result != test.failed {
			t.Errorf("status %d after %s: failed was %t, want %t", test.status, test.age, result, test.failed)
		}
	}
}
