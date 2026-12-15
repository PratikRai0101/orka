package server

import (
	"context"
	"encoding/base64"
	"math/rand/v2"
	"net/http"
	"os"
	"regexp/syntax"
	"slices"
	"strings"
	"testing"
	"unicode/utf16"
)

// The secrets below are built at run time so that secret scanners never see
// one in the source.
func secretSamples() map[string]string {
	return map[string]string{
		"api_key":            "sk-" + strings.Repeat("a", 24),
		"github_token":       "ghp_" + strings.Repeat("b", 36),
		"aws_access_key":     "AKIA" + strings.Repeat("C", 16),
		"google_api_key":     "AIza" + strings.Repeat("d", 35),
		"slack_token":        "xoxb-" + strings.Repeat("1", 12),
		"stripe_key":         "rk_" + "live_" + strings.Repeat("e", 24),
		"thencee_credential": cliCredentialPrefix + strings.Repeat("f", 43),
		"private_key":        "-----BEGIN " + "PRIVATE KEY-----\n" + strings.Repeat("g", 40) + "\n-----END " + "PRIVATE KEY-----",
		"handoff_link":       "https://orka.example.test/handoff/" + strings.Repeat("0", 64),
	}
}

func TestCredentialKinds(t *testing.T) {
	// The kind table names each pattern of the scan sessions and handoffs use.
	patterns := []string{}
	for _, kind := range credentialKinds {
		patterns = append(patterns, kind.pattern)
	}
	if got := `\b(?:` + strings.Join(patterns, "|") + `)`; got != handoffCredential.String() {
		t.Fatalf("the kinds no longer match the credential pattern:\n%s\n%s", got, handoffCredential.String())
	}
	for kind, secret := range secretSamples() {
		value := "Deploy with " + secret + " today"
		if got := credentialKind(value); got != kind {
			t.Fatalf("%s found as %q", kind, got)
		}
		if got := handoffSecretKind(value); got != kind || !handoffHasSecret(value) {
			t.Fatalf("%s found in a session as %q", kind, got)
		}
		// A JSON string inside a session is read as text too.
		if got := handoffSecretKind(`{"note":` + string(jsonBytes(value)) + `}`); got != kind {
			t.Fatalf("%s in JSON found as %q", kind, got)
		}
		refusal := credentialRefusal(kind)
		if refusal.Status != http.StatusUnprocessableEntity || refusal.Code != credentialDetected || refusal.Detail["secretKind"] != kind ||
			!strings.Contains(refusal.Message, secretLabels[kind]) || strings.Contains(refusal.Message, secret) {
			t.Fatalf("%s refusal %+v", kind, refusal)
		}
	}
	// Memories, plans and skills are refused only for high-confidence
	// credentials. Sessions also refuse a bearer token or a secret's value.
	for kind, value := range map[string]string{
		"bearer_token":      "Authorization: Bear" + "er " + strings.Repeat("h", 12),
		"secret_assignment": "password: hunter2",
	} {
		if got := credentialKind(value); got != "" {
			t.Fatalf("%q is not high-confidence, found %q", value, got)
		}
		if got := handoffSecretKind(value); got != kind {
			t.Fatalf("%q found in a session as %q, want %s", value, got, kind)
		}
	}
	if handoffSecretKind(`{"api_key": "[REDACTED]"}`) != "" || credentialKind("Use the token from the vault") != "" {
		t.Fatal("a redacted or named secret was refused")
	}
	// Every kind has a label and is in the protocol.
	raw, err := os.ReadFile("contracts.json")
	if err != nil {
		t.Fatal(err)
	}
	contracts, err := decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	listed := stringsOf(field(field(contracts, "secretKind"), "enum"))
	labelled := []string{}
	for kind := range secretLabels {
		labelled = append(labelled, kind)
	}
	slices.Sort(listed)
	slices.Sort(labelled)
	if !slices.Equal(listed, labelled) {
		t.Fatalf("the protocol lists %v, the labels %v", listed, labelled)
	}
	// So is every kind a receipt can name.
	if kinds := stringsOf(field(field(field(field(contracts, "intakeReceipt"), "properties"), "kind"), "enum")); !slices.Equal(kinds, intakeKinds) {
		t.Fatalf("the protocol lists %v, the server %v", kinds, intakeKinds)
	}
}

// The protocol fixture the desktop and thencee also test against.
func TestIntakeProtocolFixture(t *testing.T) {
	raw, err := os.ReadFile("../../packages/protocol/fixtures/intake.json")
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	fixture := object(decoded)
	valid := map[string][]any{"intakeReceiptsResponse": {fixture["receipts"]}, "syncHeartbeatResponse": {fixture["heartbeatResponse"]},
		"intakeSummary": array(fixture["summaries"]), "credentialRefusal": array(fixture["refusals"])}
	for name, values := range valid {
		for _, value := range values {
			if _, err := ValidateContract(name, value); err != nil {
				t.Fatalf("%s: %v", name, err)
			}
		}
	}
	for name, invalid := range map[string]string{"intakeReceipt": "invalidReceipts", "credentialRefusal": "invalidRefusals"} {
		for _, value := range array(fixture[invalid]) {
			if _, err := ValidateContract(name, value); err == nil {
				t.Fatalf("%s accepted %v", name, value)
			}
		}
	}
	// Each refusal the fixture shows is one the server makes.
	for _, refusal := range array(fixture["refusals"]) {
		want := credentialRefusal(text(field(refusal, "secretKind")))
		if field(refusal, "error") == "Session contains unredacted credential material" {
			want = sessionCredentialRefusal(text(field(refusal, "secretKind")))
		}
		body := clone(want.Detail)
		body["error"], body["code"] = want.Message, want.Code
		if Canonical(body) != Canonical(refusal) {
			t.Fatalf("fixture %v, server %v", refusal, body)
		}
	}
}

// The scan looks for credentialPrefixes at the start of a word before it runs
// the expression. They must be every way a pattern's match can start, and
// skipping the expression must never change what the scan finds.
func TestCredentialPrefixes(t *testing.T) {
	starts := []string{}
	for _, kind := range credentialKinds {
		pattern, err := syntax.Parse(kind.pattern, syntax.Perl)
		if err != nil {
			t.Fatal(err)
		}
		starts = append(starts, literalStarts(pattern)...)
	}
	listed := slices.Clone(credentialPrefixes)
	slices.Sort(starts)
	slices.Sort(listed)
	if !slices.Equal(starts, listed) {
		t.Fatalf("the patterns start with %v, the scan looks for %v", starts, listed)
	}
	for _, prefix := range credentialPrefixes {
		if !strings.ContainsAny(prefix, "-_") && prefix != "AKIA" && prefix != "AIza" {
			t.Fatalf("%s holds no hyphen or underscore, so mayHoldCredential must look for it on its own", prefix)
		}
	}
	expressionOnly := func(value string) string {
		if at := handoffCredential.FindStringIndex(value); at != nil {
			for i, pattern := range credentialKindPatterns {
				if pattern.MatchString(value[at[0]:at[1]]) {
					return credentialKinds[i].kind
				}
			}
		}
		return ""
	}
	pieces := append(slices.Clone(credentialPrefixes), "task-", "desk_", "x", " ", "_", "-", "\u00e9", "\n", "=")
	for kind, sample := range secretSamples() {
		if kind != "private_key" && kind != "handoff_link" {
			pieces = append(pieces, sample)
		}
	}
	// Half the texts have no hyphen or underscore of their own.
	tails := []string{"abcXYZ019_-", "abcXYZ019"}
	random := rand.New(rand.NewPCG(1, 2))
	found, plain := 0, 0
	for i := range 20000 {
		var value strings.Builder
		tail := tails[i%2]
		for range random.IntN(4) + 1 {
			value.WriteString(pieces[random.IntN(len(pieces))])
			for range random.IntN(50) {
				value.WriteByte(tail[random.IntN(len(tail))])
			}
		}
		got, want := credentialKind(value.String()), expressionOnly(value.String())
		if got != want {
			t.Fatalf("%q: %q, want %q", value.String(), got, want)
		}
		if got != "" {
			found++
		}
		if !strings.ContainsAny(value.String(), "-_") {
			plain++
		}
	}
	if found < 1000 || plain < 500 {
		t.Fatalf("of the generated texts, %d held a credential and %d no hyphen or underscore", found, plain)
	}
}

// literalStarts lists the strings a pattern's matches can start with: its
// literals, character classes and alternatives before the first repetition.
func literalStarts(pattern *syntax.Regexp) []string {
	nodes := []*syntax.Regexp{pattern}
	if pattern.Op == syntax.OpConcat {
		nodes = pattern.Sub
	}
	starts := []string{""}
	for _, node := range nodes {
		options := []string{}
		switch node.Op {
		case syntax.OpLiteral:
			options = append(options, string(node.Rune))
		case syntax.OpCharClass:
			for i := 0; i < len(node.Rune); i += 2 {
				for r := node.Rune[i]; r <= node.Rune[i+1]; r++ {
					options = append(options, string(r))
				}
			}
		case syntax.OpAlternate:
			for _, sub := range node.Sub {
				options = append(options, literalStarts(sub)...)
			}
		default:
			return starts
		}
		next := []string{}
		for _, start := range starts {
			for _, option := range options {
				next = append(next, start+option)
			}
		}
		starts = next
	}
	return starts
}

func (f *cliFixture) row(query string, args ...any) Object {
	f.t.Helper()
	result, err := f.store.read(f.t.Context(), func(q *Queries) any { return q.One(query, args...) })
	if err != nil {
		f.t.Fatal(err)
	}
	return object(result)
}

// intake reads an upload's receipt as stored.
func (f *cliFixture) intake(author, id string) Object {
	f.t.Helper()
	return f.row(`select id,audience,project_id,resource_id,kind,status,reason,secret_kind,result_revision,review_request,via_kind,via_id,via_parent,
		via_client,notify_device,acknowledged_at from orka.intake where author=$1 and request_id=$2`, author, id)
}

func (f *cliFixture) memory(token, project, device, id, body string, base int64) Object {
	f.t.Helper()
	change := cliChange(project, device, cliResource("memory", id, f.upload(token, project, "content.md", body, 200)))
	change["baseRevision"] = base
	return change
}

func (f *cliFixture) receipts(token, query string, status int) []any {
	f.t.Helper()
	answer := f.call(http.MethodGet, syncReceiptsPath+"?"+query, token, nil, status)
	if status != 200 {
		return nil
	}
	if _, err := ValidateContract("intakeReceiptsResponse", answer); err != nil {
		f.t.Fatalf("receipts break the contract: %v %v", answer, err)
	}
	return array(answer["receipts"])
}

func expectSummary(t *testing.T, what string, summary any, outcome string, reason any) {
	t.Helper()
	if !validUUID(text(field(summary, "id"))) || field(summary, "outcome") != outcome || field(summary, "reason") != reason {
		t.Fatalf("%s: %v, want a receipt ID with %s %v", what, summary, outcome, reason)
	}
}

func eventRevision(receipt any) int64 {
	return number(field(field(receipt, "event"), "revision"))
}

func TestHostedMCPIntakePushReceipts(t *testing.T) {
	testIntakePushReceipts(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedIntakePushReceipts(t *testing.T) {
	testIntakePushReceipts(t, newCLIFixture(t, "self-hosted"))
}

// A push with ?intake=1 answers with its receipt. One based on the current
// revision that would store exactly what the item holds is dropped, and any
// other is kept or merged. Older apps get the answers they got before.
func testIntakePushReceipts(t *testing.T, f *cliFixture) {
	device := f.desktop(f.alice, "Studio")
	const push, older = "/v2/sync/push?intake=1", "/v2/sync/push"
	id := newID()
	first := f.memory(f.alice, f.project, device, id, "Release on Fridays\nRun the checks\n", 0)
	kept := f.call(http.MethodPost, push, f.alice, first, 200)
	r1 := eventRevision(kept)
	expectSummary(t, "a new memory", kept, intakeKept, nil)
	if row := f.intake(f.alice, text(first["id"])); r1 == 0 || number(row["result_revision"]) != r1 || row["notify_device"] != device {
		t.Fatalf("kept receipt %v", row)
	}
	// A retry with the same request ID repeats the receipt.
	if again := f.call(http.MethodPost, push, f.alice, first, 200); eventRevision(again) != r1 || again["outcome"] != intakeKept || again["id"] != kept["id"] {
		t.Fatalf("retry %v", again)
	}

	// The same content at the current revision is dropped: no revision, no
	// event, and nothing to replay, so a retry is decided again.
	same := f.memory(f.alice, f.project, device, id, "Release on Fridays\nRun the checks\n", r1)
	dropped := f.call(http.MethodPost, push, f.alice, same, 200)
	expectKeys(t, "a dropped push", dropped, "conflict", "id", "outcome", "reason")
	expectSummary(t, "an unchanged push", dropped, intakeDropped, reasonUnchanged)
	if f.count("select revision from orka.projects where id=$1", f.project) != int(r1) ||
		f.count("select count(*) from orka.receipts where id=$1", same["id"]) != 0 {
		t.Fatal("a dropped push wrote a revision")
	}
	expectSummary(t, "a dropped retry", f.call(http.MethodPost, push, f.alice, same, 200), intakeDropped, reasonUnchanged)

	// An older app's identical push still writes a revision, which moves its
	// cursor, and its answer has no new fields. It is recorded as kept.
	legacy := f.memory(f.alice, f.project, device, id, "Release on Fridays\nRun the checks\n", r1)
	answer := f.call(http.MethodPost, older, f.alice, legacy, 200)
	expectKeys(t, "an older app's receipt", answer, "conflict", "event")
	r2 := eventRevision(answer)
	if r2 != r1+1 || f.intake(f.alice, text(legacy["id"]))["status"] != intakeKept || f.intake(f.alice, text(legacy["id"]))["notify_device"] != nil {
		t.Fatalf("older push %v %v", answer, f.intake(f.alice, text(legacy["id"])))
	}

	// Dropping never drops a real change: new text, a new title, or memory
	// provenance that an identical write clears.
	edit := f.memory(f.alice, f.project, device, id, "Release on Fridays\nTag the build\nRun the checks\n", r2)
	edited := f.call(http.MethodPost, push, f.alice, edit, 200)
	expectSummary(t, "an edit", edited, intakeKept, nil)
	r3 := eventRevision(edited)
	renamed := f.memory(f.alice, f.project, device, id, "Release on Fridays\nTag the build\nRun the checks\n", r3)
	object(renamed["resource"])["title"] = "Release checklist"
	retitled := f.call(http.MethodPost, push, f.alice, renamed, 200)
	expectSummary(t, "a new title", retitled, intakeKept, nil)
	r4 := eventRevision(retitled)
	f.exec(`update orka.resources set payload=payload||'{"memoryTimeDerived":true}' where project_id=$1 and id=$2`, f.project, id)
	reaffirm := f.memory(f.alice, f.project, device, id, "Release on Fridays\nTag the build\nRun the checks\n", r4)
	object(reaffirm["resource"])["title"] = "Release checklist"
	reaffirmed := f.call(http.MethodPost, push, f.alice, reaffirm, 200)
	expectSummary(t, "a reaffirmed memory", reaffirmed, intakeKept, nil)
	if field(field(reaffirmed["event"], "resource"), memoryTimeDerived) != nil {
		t.Fatalf("an identical write kept time-derived provenance: %v", reaffirmed)
	}
	r5 := eventRevision(reaffirmed)

	// An edit of an older revision merges with the newer one.
	stale := f.memory(f.alice, f.project, device, id, "Release on Fridays\nRun the checks\nWrite notes\n", r2)
	object(stale["resource"])["title"] = "Release checklist"
	merged := f.call(http.MethodPost, push, f.alice, stale, 200)
	expectSummary(t, "a stale edit", merged, intakeMerged, nil)
	if eventRevision(merged) <= r5 || number(f.intake(f.alice, text(stale["id"]))["result_revision"]) != eventRevision(merged) {
		t.Fatalf("merged %v", merged)
	}

	// Receipts read back by ID, or since a time, oldest first.
	byID := f.receipts(f.alice, "ids="+text(kept["id"])+","+text(dropped["id"]), 200)
	outcomes := map[any]any{}
	for _, receipt := range byID {
		outcomes[field(receipt, "id")] = field(receipt, "outcome")
		if field(receipt, "audience") != audienceTeam || field(receipt, "kind") != "memory" || field(receipt, "resourceId") != id ||
			field(field(receipt, "via"), "kind") != "device" || field(field(receipt, "via"), "client") != "Studio" {
			t.Fatalf("receipt %v", receipt)
		}
	}
	if len(byID) != 2 || outcomes[kept["id"]] != intakeKept || outcomes[dropped["id"]] != intakeDropped {
		t.Fatalf("receipts by ID %v", byID)
	}
	all := f.receipts(f.alice, "since=2000-01-01T00:00:00Z", 200)
	if len(all) != 7 {
		t.Fatalf("receipts since %v", all)
	}
	for i := 1; i < len(all); i++ {
		if text(field(all[i-1], "decidedAt")) > text(field(all[i], "decidedAt")) {
			t.Fatalf("receipts out of order %v", all)
		}
	}
	if later := f.receipts(f.alice, "since="+text(field(all[len(all)-1], "decidedAt")), 200); len(later) > 1 {
		t.Fatalf("receipts after the last %v", later)
	}
	for _, query := range []string{"", "ids=" + id + "&since=2000-01-01T00:00:00Z", "ids=nope", "since=yesterday",
		"ids=" + strings.TrimSuffix(strings.Repeat(id+",", 101), ",")} {
		f.receipts(f.alice, query, 400)
	}
	// Receipts are their author's alone.
	if other := f.receipts(f.bob, "ids="+text(kept["id"]), 200); len(other) != 0 {
		t.Fatalf("Bob read Alice's receipts: %v", other)
	}
}

func TestIntakeRequestIDsAreProjectScoped(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	studio := f.desktop(f.alice, "Studio")
	laptop := f.desktop(f.alice, "Laptop")
	const share = "/v2/sharing/selected?intake=1"
	first := f.memory(f.alice, f.project, studio, newID(), "First project\n", 0)
	second := f.memory(f.alice, f.otherProject, laptop, newID(), "Second project\n", 0)
	second["id"] = first["id"]

	a := object(f.call(http.MethodPost, share, f.alice, first, 200)["receipt"])
	b := object(f.call(http.MethodPost, share, f.alice, second, 200)["receipt"])
	expectSummary(t, "first project", a, intakeKept, nil)
	expectSummary(t, "second project", b, intakeKept, nil)
	if a["id"] == b["id"] {
		t.Fatalf("the two uploads shared one receipt: %v", a["id"])
	}
	if retry := f.call(http.MethodPost, share, f.alice, second, 200); field(retry["receipt"], "id") != b["id"] {
		t.Fatalf("retry returned a different receipt: %v", retry)
	}
	for _, upload := range []struct {
		change, receipt Object
	}{
		{first, a}, {second, b},
	} {
		rows := f.receipts(f.alice, "ids="+text(upload.receipt["id"]), 200)
		if len(rows) != 1 || field(rows[0], "projectId") != upload.change["projectId"] || field(rows[0], "requestId") != upload.change["id"] {
			t.Fatalf("receipt is associated with the wrong project or request: %v", rows)
		}
		answer := f.call(http.MethodPost, syncHeartbeatPath+"?intake=1", f.alice, Object{"deviceId": upload.change["deviceId"], "projects": []any{}}, 200)
		if delivered := array(answer["receipts"]); len(delivered) != 1 || field(delivered[0], "id") != upload.receipt["id"] {
			t.Fatalf("device received the wrong receipt: %v", delivered)
		}
	}

	// A decision must settle only the held upload in its own project.
	f.exec("update orka.intake set status='held' where author=$1 and request_id=$2", f.alice, first["id"])
	if _, err := f.store.transaction(t.Context(), func(q *Queries) any {
		settleIntake(q, f.alice, f.otherProject, text(second["id"]), intakeOutcome{status: intakeDropped, reason: reasonRejectedInReview})
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	if got := f.row("select status from orka.intake where id=$1", a["id"])["status"]; got != intakeHeld {
		t.Fatalf("settling the second project changed the first project's receipt to %v", got)
	}
	if got := f.row("select status from orka.intake where id=$1", b["id"])["status"]; got != intakeDropped {
		t.Fatalf("settling the second project left its receipt %v", got)
	}
}

func TestHostedMCPIntakeHeartbeat(t *testing.T) {
	testIntakeHeartbeat(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedIntakeHeartbeat(t *testing.T) {
	testIntakeHeartbeat(t, newCLIFixture(t, "self-hosted"))
}

// An app that pushes with ?intake=1 collects its receipts with its heartbeat,
// repeating each decision until acknowledged. Other apps and older heartbeats get none.
func testIntakeHeartbeat(t *testing.T, f *cliFixture) {
	studio, laptop := f.desktop(f.alice, "Studio"), f.desktop(f.alice, "Laptop")
	beat := func(device string, intake bool, acknowledgements ...string) Object {
		t.Helper()
		path := syncHeartbeatPath
		if intake {
			path += "?intake=1"
		}
		input := Object{"deviceId": device, "projects": []any{}}
		if len(acknowledgements) > 0 {
			input["receiptAcks"] = acknowledgements
		}
		answer := f.call(http.MethodPost, path, f.alice, input, 200)
		if _, err := ValidateContract("syncHeartbeatResponse", answer); err != nil {
			t.Fatalf("heartbeat breaks the contract: %v %v", answer, err)
		}
		return answer
	}
	asked := f.memory(f.alice, f.project, studio, newID(), "Asked for receipts\n", 0)
	f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, asked, 200)
	f.call(http.MethodPost, "/v2/sync/push", f.alice, f.memory(f.alice, f.project, studio, newID(), "An older push\n", 0), 200)
	if got := array(beat(laptop, true)["receipts"]); len(got) != 0 {
		t.Fatalf("another device collected %v", got)
	}
	expectKeys(t, "an older heartbeat", beat(studio, false), "changed", "joined", "requests", "nextHeartbeatSeconds")
	got := array(beat(studio, true)["receipts"])
	if len(got) != 1 || field(got[0], "requestId") != asked["id"] || field(got[0], "outcome") != intakeKept {
		t.Fatalf("receipts %v", got)
	}
	ack := text(field(got[0], "ackToken"))
	beat(laptop, true, ack)
	if again := array(beat(studio, true)["receipts"]); Canonical(again) != Canonical(got) {
		t.Fatalf("an unacknowledged receipt was not redelivered: %v", again)
	}
	for range 2 {
		if again := array(beat(studio, true, ack)["receipts"]); len(again) != 0 {
			t.Fatalf("an acknowledged receipt was redelivered: %v", again)
		}
	}
}

// Uploads carrying a high-confidence credential are refused on every path,
// naming the kind and never repeating or storing the secret.
func TestIntakeCredentialRefusals(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	secrets := secretSamples()
	token := secrets["github_token"]
	refused := func(answer Object, kind string) {
		t.Helper()
		expectKeys(t, "a refusal", answer, "code", "error", "secretKind")
		if answer["code"] != credentialDetected || answer["secretKind"] != kind || secrets[kind] != "" && strings.Contains(string(jsonBytes(answer)), secrets[kind]) {
			t.Fatalf("refusal %v", answer)
		}
		if _, err := ValidateContract("credentialRefusal", answer); err != nil {
			t.Fatalf("refusal breaks the contract: %v", err)
		}
	}

	// The upload records the blob's scan. The push is refused.
	change := f.memory(f.alice, f.project, device, newID(), "Deploy with "+token+"\n", 0)
	file := object(array(field(change["resource"], "files"))[0])
	if kind := f.row("select secret_kind from orka.blobs where project_id=$1 and hash=$2", f.project, file["hash"])["secret_kind"]; kind != "github_token" {
		t.Fatalf("blob scan %v", kind)
	}
	answer := f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, change, 422)
	refused(answer, "github_token")
	if answer["error"] != "This item contains a GitHub token. Remove it, then try again." {
		t.Fatalf("message %v", answer["error"])
	}
	row := f.intake(f.alice, text(change["id"]))
	if row["status"] != intakeRejected || row["reason"] != credentialDetected || row["secret_kind"] != "github_token" ||
		f.count("select count(*) from orka.intake where strpos(to_jsonb(intake)::text,$1)>0", token) != 0 {
		t.Fatalf("rejected receipt %v", row)
	}
	// Removing it and retrying the same request keeps the upload in place of
	// the refusal.
	object(change["resource"])["files"] = []any{f.upload(f.alice, f.project, "content.md", "Deploy with the token from the vault\n", 200)}
	expectSummary(t, "the retry", f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, change, 200), intakeKept, nil)

	// Only high-confidence credentials refuse a memory.
	f.call(http.MethodPost, "/v2/sync/push", f.alice, f.memory(f.alice, f.project, device, newID(), "password: hunter2\n", 0), 200)

	// Plans and skills are refused too.
	plan := cliChange(f.project, device, Object{"resourceId": newID(), "kind": "plan", "source": "claude", "logicalPath": "claude/deploy.md",
		"title": "Deploy", "deleted": false, "files": []any{f.upload(f.alice, f.project, "content.md", "# Deploy\n"+secrets["private_key"]+"\n", 200)}})
	refused(f.call(http.MethodPost, "/v2/sync/push", f.alice, plan, 422), "private_key")
	skill := cliChange(f.project, device, cliResource("skill", newID(), f.upload(f.alice, f.project, "SKILL.md", "# Skill\n", 200)))
	object(skill["resource"])["files"] = append(array(field(skill["resource"], "files")),
		f.upload(f.alice, f.project, "scripts/run.sh", "export AWS="+secrets["aws_access_key"]+"\n", 200))
	refused(f.call(http.MethodPost, "/v2/sharing/selected", f.alice, skill, 422), "aws_access_key")

	// A blob stored before uploads were scanned is scanned when a push uses
	// it. A clean result is kept, so later pushes don't read the blob again.
	for body, kind := range map[string]string{"Ask in " + secrets["slack_token"] + "\n": "slack_token", "Ask in the channel\n": ""} {
		legacy := f.memory(f.alice, f.project, device, newID(), body, 0)
		hash := field(array(field(legacy["resource"], "files"))[0], "hash")
		f.exec("update orka.blobs set secret_kind=null where project_id=$1 and hash=$2", f.project, hash)
		if kind != "" {
			refused(f.call(http.MethodPost, "/v2/sync/push", f.alice, legacy, 422), kind)
			continue
		}
		f.call(http.MethodPost, "/v2/sync/push", f.alice, legacy, 200)
		if scanned := f.row("select secret_kind from orka.blobs where project_id=$1 and hash=$2", f.project, hash)["secret_kind"]; scanned != "" {
			t.Fatalf("legacy blob scan %v", scanned)
		}
	}

	// A refusal is recorded only for a member of the project.
	outsider := f.desktop(f.bob, "Bob's Mac")
	bobs := f.memory(f.alice, f.project, outsider, newID(), "Bob's note\n", 0)
	f.call(http.MethodPost, "/v2/sync/push", f.bob, bobs, 403)
	if f.count("select count(*) from orka.intake where author=$1", f.bob) != 0 {
		t.Fatal("a refusal for a non-member was recorded")
	}
	// An archived project refuses a submit before reading its change, so a
	// refusal is recorded only when the change names a kind receipts hold.
	archived := map[string]Object{"env": f.memory(f.alice, f.project, device, newID(), "Archived\n", 0),
		"memory": f.memory(f.alice, f.project, device, newID(), "Archived\n", 0)}
	object(archived["env"]["resource"])["kind"] = "env"
	f.exec("update orka.projects set archived_at=now() where id=$1", f.project)
	for kind, recorded := range map[string]int{"env": 0, "memory": 1} {
		archived := archived[kind]
		answer := f.call(http.MethodPost, "/v2/governance/action", f.alice, Object{"action": "submit", "input": Object{"projectId": f.project, "change": archived}}, 403)
		if answer["code"] != string(deniedProjectArchived) || f.count("select count(*) from orka.intake where author=$1 and request_id=$2", f.alice, archived["id"]) != recorded {
			t.Fatalf("archived %s: %v", kind, answer)
		}
	}
	f.exec("update orka.projects set archived_at=null where id=$1", f.project)

	// Only me saves: a memory or skill is refused with 422, a session with
	// the 400 and message older apps already show.
	note := Object{"id": newID(), "kind": "memory", "title": "Note", "content": Object{"text": "Use " + secrets["stripe_key"]}}
	refused(f.call(http.MethodPost, privateCloudItemsPath, f.alice, note, 422), "stripe_key")
	encoded := base64.StdEncoding.EncodeToString([]byte("key=" + secrets["google_api_key"]))
	pkg := Object{"id": newID(), "kind": "skill", "title": "Skill", "content": Object{"files": []any{
		Object{"path": "SKILL.md", "content": "# Skill\n"}, Object{"path": "key.bin", "content": encoded, "encoding": "base64"}}}}
	refused(f.call(http.MethodPost, privateCloudItemsPath, f.alice, pkg, 422), "google_api_key")
	session := Object{"id": newID(), "kind": "session", "title": "Deploy", "content": Object{"format": cloudTranscriptFormat, "provider": "codex",
		"turns": []Object{{"role": "user", "text": "Authorization: Bearer abc.def-123"}}}}
	answer = f.call(http.MethodPost, privateCloudItemsPath, f.alice, session, 400)
	refused(answer, "bearer_token")
	if answer["error"] != "Session contains unredacted credential material" {
		t.Fatalf("session refusal %v", answer)
	}
	personal := f.row("select count(*) as n,count(*) filter (where audience='personal' and status='rejected' and secret_kind is not null) as rejected from orka.intake where author=$1 and resource_id=any($2::text[]::uuid[])",
		f.alice, []string{text(note["id"]), text(pkg["id"]), text(session["id"])})
	if number(personal["n"]) != 3 || number(personal["rejected"]) != 3 {
		t.Fatalf("Only me refusals %v", personal)
	}

	// Hosted MCP checks before storing, so the secret never reaches storage.
	access, connection := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, false, true)
	request, body := newID(), "Deploy with "+token
	_, message, failed := f.tool(access, "create_memory", Object{"projectId": f.project, "requestId": request, "title": "Deploy", "text": body})
	if !failed || message != "This item contains a GitHub token. Remove it, then try again." ||
		f.count("select count(*) from orka.blobs where project_id=$1 and hash=$2", f.project, bytesHash([]byte(body))) != 0 {
		t.Fatalf("create_memory with a token: %v %s", failed, message)
	}
	if row := f.intake(f.alice, request); row["status"] != intakeRejected || row["via_kind"] != "mcp" || row["via_id"] != connection || row["secret_kind"] != "github_token" {
		t.Fatalf("Hosted MCP refusal %v", row)
	}
}

// A suggestion is held for review, and the Owner's decision settles its
// receipt: kept when approved, dropped when rejected or stale.
func TestIntakeReviewOutcomes(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	policy := defaultProjectRules()
	policy["skill"] = Object{"mode": "suggest", "create": "suggest", "canShare": false}
	f.exec("update orka.projects set governed=true,policy=$2,policy_revision=policy_revision+1 where id=$1", f.otherProject, policy)
	device := f.desktop(f.alice, "Studio")
	skill := func() Object {
		return cliChange(f.otherProject, device, cliResource("skill", newID(), f.upload(f.alice, f.otherProject, "SKILL.md", "# Suggested "+newID()+"\n", 200)))
	}
	suggest := func() (Object, Object) {
		t.Helper()
		change := skill()
		answer := f.call(http.MethodPost, "/v2/sharing/selected?intake=1", f.alice, change, 200)
		if answer["status"] != "approval_required" {
			t.Fatalf("suggestion %v", answer)
		}
		expectSummary(t, "a suggestion", answer["receipt"], intakeHeld, reasonReview)
		if row := f.intake(f.alice, text(change["id"])); row["review_request"] != change["id"] {
			t.Fatalf("held receipt %v", row)
		}
		return change, object(answer["request"])
	}
	decide := func(request Object, decision string) {
		t.Helper()
		revision := f.count("select policy_revision from orka.projects where id=$1", f.otherProject)
		f.call(http.MethodPost, "/v2/governance/action", f.bob, Object{"action": "decide", "input": Object{"projectId": f.otherProject,
			"id": request["id"], "decision": decision, "previewHash": request["previewHash"], "expectedPolicyRevision": revision}}, 200)
	}
	// The app that shared with ?intake=1 collects the suggestion's receipt with
	// its heartbeat, and the review's decision once it is made.
	beat := func() []any {
		t.Helper()
		return array(f.call(http.MethodPost, syncHeartbeatPath+"?intake=1", f.alice, Object{"deviceId": device, "projects": []any{}}, 200)["receipts"])
	}
	approved, request := suggest()
	if got := beat(); len(got) != 1 || field(got[0], "requestId") != approved["id"] || field(got[0], "outcome") != intakeHeld {
		t.Fatalf("a held suggestion's heartbeat %v", got)
	}
	decide(request, "approve")
	if row := f.intake(f.alice, text(approved["id"])); row["status"] != intakeKept || number(row["result_revision"]) == 0 || row["reason"] != nil {
		t.Fatalf("approved %v", row)
	}
	if got := beat(); len(got) != 1 || field(got[0], "requestId") != approved["id"] || field(got[0], "outcome") != intakeKept {
		t.Fatalf("an approved suggestion's heartbeat %v", got)
	}
	rejected, request := suggest()
	decide(request, "reject")
	if row := f.intake(f.alice, text(rejected["id"])); row["status"] != intakeDropped || row["reason"] != reasonRejectedInReview {
		t.Fatalf("rejected %v", row)
	}
	stale, request := suggest()
	f.exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", f.otherProject)
	decide(request, "approve")
	if row := f.intake(f.alice, text(stale["id"])); row["status"] != intakeDropped || row["reason"] != reasonStaleInReview {
		t.Fatalf("stale %v", row)
	}

	// The app's governance submit records the same receipt, and an older
	// app's share answers as before.
	direct := skill()
	f.call(http.MethodPost, "/v2/governance/action", f.alice, Object{"action": "submit", "input": Object{"projectId": f.otherProject, "change": direct}}, 200)
	if row := f.intake(f.alice, text(direct["id"])); row["status"] != intakeHeld || row["reason"] != reasonReview || row["notify_device"] != nil {
		t.Fatalf("submitted %v", row)
	}
	expectKeys(t, "an older app's suggestion", f.call(http.MethodPost, "/v2/sharing/selected", f.alice, skill(), 200), "request", "status")
}

// A memory held for evidence is settled when evidence arrives, and the app
// that pushed it gets its receipt again.
func TestIntakeMemoryHold(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	choice := "ask"
	f.store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
		answers := []Object{}
		for range array(state["conflicts"]) {
			answers = append(answers, memoryAnswer(choice))
		}
		return answers, nil
	})
	beat := func(acknowledgements ...string) []any {
		t.Helper()
		input := Object{"deviceId": device, "projects": []any{}}
		if len(acknowledgements) > 0 {
			input["receiptAcks"] = acknowledgements
		}
		return array(f.call(http.MethodPost, syncHeartbeatPath+"?intake=1", f.alice, input, 200)["receipts"])
	}
	id := newID()
	base := eventRevision(f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, f.memory(f.alice, f.project, device, id, "Quota 10\nChecks\n", 0), 200))
	const proposal = "Quota 20\nChecks\n"
	held := f.memory(f.alice, f.project, device, id, proposal, base)
	answer := f.call(http.MethodPost, "/v2/sync/push?intake=1&memoryDecision=2", f.alice, held, 200)
	expectSummary(t, "a held memory", answer, intakeHeld, reasonMemoryHold)
	if row := f.intake(f.alice, text(held["id"])); row["review_request"] != held["id"] {
		t.Fatalf("held receipt %v", row)
	}
	got := beat()
	if len(got) != 2 || field(got[1], "requestId") != held["id"] || field(got[1], "outcome") != intakeHeld || field(got[1], "reviewRequestId") != held["id"] {
		t.Fatalf("receipts %v", got)
	}

	// The proposed text is published, which proves the held upload: it was
	// kept, and its receipt comes again.
	choice = "accept_incoming"
	published := eventRevision(f.call(http.MethodPost, "/v2/sync/push", f.alice, f.memory(f.alice, f.project, device, id, proposal, base), 200))
	if row := f.intake(f.alice, text(held["id"])); row["status"] != intakeKept || number(row["result_revision"]) != published {
		t.Fatalf("settled receipt %v", row)
	}
	oldToken := text(field(got[1], "ackToken"))
	settled := beat(text(field(got[0], "ackToken")), oldToken)
	if len(settled) != 1 || field(settled[0], "id") != field(got[1], "id") || field(settled[0], "outcome") != intakeKept || field(settled[0], "ackToken") == oldToken {
		t.Fatalf("settled receipts %v", settled)
	}
}

// A stale session edit is held as a conflict until its owner resolves it. An
// Only me save that another machine overtook is held the same way.
func TestIntakeConflicts(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.teamCompactSessions = true
	device := f.desktop(f.alice, "Studio")
	id := newID()
	share := func(request, answer string) Object {
		t.Helper()
		staged := f.call(http.MethodPost, teamSessionBlobsPath, f.alice, Object{"projectId": f.project, "resourceId": id, "requestId": request,
			"deviceId": device, "title": "Release", "content": Object{"format": cloudTranscriptFormat, "provider": "codex",
				"turns": []Object{{"role": "user", "text": "Start"}, {"role": "assistant", "text": answer}}}}, 200)
		return f.call(http.MethodPost, "/v2/sharing/selected?intake=1", f.alice, Object{"version": 2, "id": request, "projectId": f.project,
			"deviceId": device, "baseRevision": 0, "resource": Object{"resourceId": id, "kind": "session", "source": "codex", "logicalPath": "codex/" + id,
				"title": "Release", "sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}, 200)
	}
	first, second := newID(), newID()
	published := share(first, "One")
	expectSummary(t, "a session", published["receipt"], intakeKept, nil)
	conflict := share(second, "Two")
	if conflict["status"] != "conflict" {
		t.Fatalf("stale session %v", conflict)
	}
	expectSummary(t, "a stale session", conflict["receipt"], intakeHeld, reasonConflict)
	resolved := f.call(http.MethodPost, "/v2/sessions/resolve", f.alice, Object{"version": 2, "id": newID(), "projectId": f.project, "deviceId": device,
		"resourceId": id, "expectedRevision": eventRevision(conflict["receipt"]), "conflictId": second, "action": "override", "selected": "candidate"}, 200)
	if row := f.intake(f.alice, second); row["status"] != intakeKept || number(row["result_revision"]) != eventRevision(resolved) {
		t.Fatalf("resolved %v", row)
	}

	// Only me: the save is kept, its repeat is dropped as unchanged, and a
	// save based on a replaced revision is held as a conflict.
	item := newID()
	save := func(expected int64, body string, status int) Object {
		t.Helper()
		return f.call(http.MethodPost, privateCloudItemsPath+"?intake=1", f.alice, Object{"id": item, "kind": "memory", "title": "Note",
			"expectedRevision": expected, "content": Object{"text": body}}, status)
	}
	saved := save(0, "One", 200)
	if field(saved["receipt"], "outcome") != intakeKept || number(saved["revision"]) != 1 {
		t.Fatalf("Only me save %v", saved)
	}
	if again := save(1, "One", 200); field(again["receipt"], "outcome") != intakeDropped || field(again["receipt"], "reason") != reasonUnchanged {
		t.Fatalf("Only me repeat %v", again)
	}
	changed := save(0, "Two", 409)
	if changed["code"] != privateItemChanged || changed["error"] != "Private cloud item changed" {
		t.Fatalf("Only me conflict %v", changed)
	}
	rows := f.row(`select count(*) filter (where status='kept') as kept,count(*) filter (where status='dropped' and reason='unchanged') as dropped,
		count(*) filter (where status='held' and reason='conflict') as held,count(*) filter (where audience='personal' and project_id is null) as personal
		from orka.intake where author=$1 and resource_id=$2`, f.alice, item)
	if number(rows["kept"]) != 1 || number(rows["dropped"]) != 1 || number(rows["held"]) != 1 || number(rows["personal"]) != 3 {
		t.Fatalf("Only me receipts %v", rows)
	}
	// An older app's save answers as before.
	older := f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": newID(), "kind": "memory", "title": "Older", "content": Object{"text": "x"}}, 200)
	if _, carries := older["receipt"]; carries {
		t.Fatalf("an older app's save carries a receipt: %v", older)
	}
}

// Each receipt names what sent the upload: the app's device, the Hosted MCP
// connection, the thencee sign-in, or the Orka plugin's device.
func TestIntakeAttribution(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	studio := f.desktop(f.alice, "Studio")
	pushed := f.memory(f.alice, f.project, studio, newID(), "From the app\n", 0)
	f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, pushed, 200)
	if row := f.intake(f.alice, text(pushed["id"])); row["via_kind"] != "device" || row["via_id"] != studio || row["via_client"] != "Studio" || row["notify_device"] != studio {
		t.Fatalf("app %v", row)
	}

	// A device may be named with up to 100 characters, which can be longer
	// than a receipt's label in UTF-16. The label is cut to fit.
	long := newID()
	f.call(http.MethodPost, "/v2/devices", f.alice, Object{"id": long, "name": "Mac", "privateName": strings.Repeat("\U0001F600", 100)}, 200)
	named := f.memory(f.alice, f.project, long, newID(), "From a long name\n", 0)
	f.call(http.MethodPost, "/v2/sync/push", f.alice, named, 200)
	if got := f.receipts(f.alice, "ids="+text(f.intake(f.alice, text(named["id"]))["id"]), 200); len(got) != 1 ||
		len(utf16.Encode([]rune(text(field(field(got[0], "via"), "client"))))) > syncClientLimit {
		t.Fatalf("long device name %v", got)
	}

	access, connection := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, false, true)
	request := newID()
	arguments := Object{"projectId": f.project, "requestId": request, "title": "Routine finding", "text": "Captured by an agent."}
	created, message, failed := f.tool(access, "create_memory", arguments)
	if failed || created["status"] != "published" {
		t.Fatalf("create_memory %s %v", message, created)
	}
	expectSummary(t, "an agent's memory", created["receipt"], intakeKept, nil)
	if eventRevision(created["receipt"]) == 0 {
		t.Fatalf("the receipt lost its event: %v", created)
	}
	if retried, _, _ := f.tool(access, "create_memory", arguments); Canonical(retried) != Canonical(created) {
		t.Fatalf("retry %v, want %v", retried, created)
	}
	if row := f.intake(f.alice, request); row["via_kind"] != "mcp" || row["via_id"] != connection || row["via_client"] != "CLI agent" || row["notify_device"] != nil {
		t.Fatalf("Hosted MCP %v", row)
	}

	cliAccess, cliConnection := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project}, false, true)
	cli := f.signIn(cliAccess)
	credential := f.row("select id from orka.cli_credentials where connection_id=$1", cliConnection)["id"]
	box := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": box, "name": "build box", "platform": "linux"}, 200)
	fromCLI := cliChange(f.project, box, cliResource("memory", newID(), f.upload(cli, f.project, "content.md", "From thencee\n", 200)))
	f.call(http.MethodPost, "/v2/sync/push?intake=1", cli, fromCLI, 200)
	if row := f.intake(f.alice, text(fromCLI["id"])); row["via_kind"] != "cli" || row["via_id"] != credential || row["via_parent"] != cliConnection ||
		row["via_client"] != "CLI agent" || row["notify_device"] != nil {
		t.Fatalf("thencee %v", row)
	}

	plugin := newID()
	if _, err := (Reader{f.store, f.alice, f.origin}).run(t.Context(), "create_memory", Object{"projectId": f.project, "requestId": plugin,
		"title": "Plugin note", "text": "From the plugin."}); err != nil {
		t.Fatal(err)
	}
	if row := f.intake(f.alice, plugin); row["via_kind"] != "device" || row["via_id"] != operationDeviceID(f.alice) || row["via_client"] != "Orka plugin" {
		t.Fatalf("plugin %v", row)
	}
	// A refused plugin write names the plugin too.
	refused := newID()
	if _, err := (Reader{f.store, f.alice, f.origin}).run(t.Context(), "create_memory", Object{"projectId": f.project, "requestId": refused,
		"title": "Plugin note", "text": "Use " + secretSamples()["github_token"]}); err == nil {
		t.Fatal("the plugin stored a credential")
	}
	if row := f.intake(f.alice, refused); row["status"] != intakeRejected || row["via_kind"] != "device" || row["via_id"] != operationDeviceID(f.alice) ||
		row["via_client"] != "Orka plugin" {
		t.Fatalf("plugin refusal %v", row)
	}
}

// get_sync_status lists the account's receipts in the connection's projects
// and kinds, and Only me receipts only with Only me access. A thencee sign-in
// reads the same scope. Nobody else sees them.
func TestIntakeContributions(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	studio := f.desktop(f.alice, "Studio")
	mine := f.memory(f.alice, f.project, studio, newID(), "Mine\n", 0)
	f.call(http.MethodPost, "/v2/sync/push", f.alice, mine, 200)
	shared := f.memory(f.alice, f.otherProject, studio, newID(), "In Bob's project\n", 0)
	f.call(http.MethodPost, "/v2/sync/push", f.alice, shared, 200)
	note := newID()
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": note, "kind": "memory", "title": "Only me", "content": Object{"text": "Private"}}, 200)
	bobs := f.memory(f.bob, f.otherProject, f.desktop(f.bob, "Bob's Mac"), newID(), "Bob's\n", 0)
	f.call(http.MethodPost, "/v2/sync/push", f.bob, bobs, 200)

	listed := func(access string, args Object) []any {
		t.Helper()
		items := []any{}
		for _, item := range array(field(f.syncStatus(access, args)["contributions"], "items")) {
			items = append(items, field(item, "resourceId"))
		}
		slices.SortFunc(items, func(a, b any) int { return strings.Compare(text(a), text(b)) })
		return items
	}
	resource := func(change Object) any { return field(change["resource"], "resourceId") }
	want := func(ids ...any) []any {
		slices.SortFunc(ids, func(a, b any) int { return strings.Compare(text(a), text(b)) })
		return ids
	}
	team, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	if got := listed(team, nil); Canonical(got) != Canonical(want(resource(mine))) {
		t.Fatalf("one project %v", got)
	}
	both, _ := f.connect(f.alice, []string{"context"}, []string{f.project, f.otherProject}, true, false)
	if got := listed(both, nil); Canonical(got) != Canonical(want(resource(mine), resource(shared), note)) {
		t.Fatalf("both projects and Only me %v", got)
	}
	if got := listed(both, Object{"projectId": f.otherProject}); Canonical(got) != Canonical(want(resource(shared))) {
		t.Fatalf("one project of two %v", got)
	}
	sessions, _ := f.connect(f.alice, []string{"sessions"}, []string{f.project, f.otherProject}, true, false)
	if got := listed(sessions, nil); len(got) != 0 {
		t.Fatalf("a sessions connection lists memories %v", got)
	}
	// The Owner of Bob's project never sees Alice's receipts, Team or Only me.
	owner, _ := f.connect(f.bob, []string{"context"}, []string{f.otherProject}, true, false)
	if got := listed(owner, nil); Canonical(got) != Canonical(want(resource(bobs))) {
		t.Fatalf("Bob's contributions %v", got)
	}

	// A thencee sign-in reads only its grant's projects and kinds.
	cliAccess, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	cli := f.signIn(cliAccess)
	got := f.receipts(cli, "since=2000-01-01T00:00:00Z", 200)
	if len(got) != 1 || field(got[0], "resourceId") != resource(mine) {
		t.Fatalf("thencee receipts %v", got)
	}
	if byID := f.receipts(cli, "ids="+text(f.intake(f.alice, text(shared["id"]))["id"]), 200); len(byID) != 0 {
		t.Fatalf("thencee read a receipt outside its grant: %v", byID)
	}
}

func TestIntakeCapabilityAndRetention(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		f := newCLIFixture(t, mode)
		if instance := f.call(http.MethodGet, "/v2/instance", "", nil, 200); number(instance[intakeCapability]) != 1 {
			t.Fatalf("%s instance %v", mode, instance)
		}
		if capabilities := f.call(http.MethodGet, "/v2/projects/capabilities", f.alice, nil, 200); number(capabilities[intakeCapability]) != 1 {
			t.Fatalf("%s capabilities %v", mode, capabilities)
		}
	}

	// Receipts stay 90 days after their last decision.
	f := newCLIFixture(t, "cloud")
	ids := map[string]string{"old": newID(), "recent": newID(), "redecided": newID()}
	for name, age := range map[string]string{"old": "91 days", "recent": "89 days", "redecided": "1 day"} {
		f.exec(`insert into orka.intake(author,id,request_id,audience,resource_id,kind,request_hash,via_kind,status,created_at,decided_at)
			values($1,$2,$2,'personal',$2,'memory','hash','device','kept',now()-interval '100 days',now()-$3::interval)`, f.alice, ids[name], age)
	}
	if err := f.store.cleanupIntake(t.Context()); err != nil {
		t.Fatal(err)
	}
	left := f.count("select count(*) from orka.intake where author=$1", f.alice)
	if left != 2 || f.count("select count(*) from orka.intake where id=$1", ids["old"]) != 0 {
		t.Fatalf("%d receipts left", left)
	}
}
