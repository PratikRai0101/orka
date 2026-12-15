package server

import (
	"bytes"
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

func TestOwnerDecisionPreservesMixedEdits(t *testing.T) {
	resolver := memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
		if got := len(array(state["conflicts"])); got != 2 {
			t.Fatalf("got %d disputed spans", got)
		}
		return []Object{{"choice": "ask"}, {"choice": "keep_both"}}, nil
	})
	_, _, err := ConsolidateLearnedMemory(t.Context(), "Quota\nApproved\nEnd\n", "Quota\nSigned 10\nApproved\nKeep blue\nEnd\n", "Quota\nSigned 20\nApproved\nKeep green\nEnd\nNew note\n", Object{}, resolver)
	d, ok := err.(*MemoryOwnerDecision)
	if !ok || d.CurrentText != "Quota\nSigned 10\nApproved\nKeep blue\nKeep green\nEnd\nNew note\n" || d.ProposedText != "Quota\nSigned 20\nApproved\nKeep blue\nKeep green\nEnd\nNew note\n" {
		t.Fatalf("unexpected alternatives %#v", err)
	}
}

func TestOversizedLearnedMemoryPreservesOwnerAlternatives(t *testing.T) {
	base := strings.Repeat("old", 5000) + "\nunchanged\n"
	newLine := strings.Repeat("new", 5000) + "\n"
	resolver := &JevResolver{Enabled: true, APIKey: "fixture", Client: &http.Client{Transport: jevTransportFunc(func(*http.Request) (*http.Response, error) {
		t.Fatal("oversized disputed spans were sent to the provider")
		return nil, nil
	})}}
	_, _, err := ConsolidateLearnedMemory(t.Context(), base, base, newLine+"unchanged\nlocal addition\n", Object{}, resolver.OwnerDecisions())
	decision, ok := err.(*MemoryOwnerDecision)
	if !ok || decision.CurrentText != base+"local addition\n" || decision.ProposedText != newLine+"unchanged\nlocal addition\n" {
		t.Fatalf("wanted complete owner alternatives including the uncontested addition, got %T", err)
	}
}

func TestLearnedMemoryDecisionLimits(t *testing.T) {
	hunk := Object{"base": "", "current": "", "incoming": ""}
	for _, tc := range []struct {
		name         string
		count, bytes int
		oversized    bool
	}{
		{"128 spans", 128, 0, false}, {"129 spans", 129, 0, true},
		{"24000 bytes", 1, 24000, false}, {"24001 bytes", 1, 24001, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hunks := make([]any, tc.count)
			for i := range hunks {
				hunks[i] = clone(hunk)
			}
			if tc.bytes > 0 {
				object(hunks[0])["current"] = strings.Repeat("x", tc.bytes-len(jsonBytes(hunks)))
			}
			calls := 0
			client := &JevResolver{Enabled: true, APIKey: "fixture", Client: &http.Client{Transport: jevTransportFunc(func(*http.Request) (*http.Response, error) {
				calls++
				return nil, errors.New("fixture provider offline")
			})}}
			answers, err := client.OwnerDecisions().Resolve(t.Context(), Object{"conflicts": hunks})
			if !tc.oversized {
				if err == nil || err.Error() != "Memory consolidation pending: jev_network" || calls != 2 || len(answers) != 0 {
					t.Fatalf("eligible input: answers=%d calls=%d error=%v", len(answers), calls, err)
				}
				return
			}
			if err != nil || calls != 0 || len(answers) != tc.count {
				t.Fatal("oversized input must go directly to the owner")
			}
			for _, answer := range answers {
				if answer["choice"] != "ask" {
					t.Fatal("disputed span was resolved without an owner")
				}
			}
		})
	}
}

func TestLegacyReconciledMemoryHasNoInventedEvidence(t *testing.T) {
	legacy := Object{"decisionKind": memoryConflict, "status": "reconciled", "resolvedByRevision": 3}
	summary := heldSummary(legacy)
	if _, ok := summary["evidenceScore"]; ok || summary["evidenceReason"] != nil || summary["status"] != "rejected" || summary["retained"] != true ||
		legacy["status"] != "reconciled" {
		t.Fatal("pre-score terminal disposition should remain closed with unknown evidence")
	}
}

// The fixture calls the actual v2 routes, including missing acknowledgments, on a
// disposable database. Both project modes share the same API implementation.
func TestMemoryOwnerDecisionPostgres(t *testing.T) {
	url := os.Getenv("ORKA_TEST_MEMORY_SHADOW_DATABASE_URL")
	if url == "" {
		t.Skip("requires disposable API integration database")
	}
	store, err := Open(t.Context(), url, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name               string
		governed, selected bool
	}{
		{"ungoverned push", false, false}, {"governed selected", true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			owner, writer, other, device, resource := newID(), newID(), newID(), newID(), newID()
			var project string
			run := func(fn func(*Queries) any) any {
				t.Helper()
				result, err := store.transaction(t.Context(), fn)
				if err != nil {
					t.Fatal(err)
				}
				return result
			}
			run(func(q *Queries) any {
				project, _ = store.createProject(q, owner, "Decision fixture", tc.governed, nil, nil, false)
				q.Exec("insert into orka.members values($1,$2,'member'),($1,$3,'member')", project, writer, other)
				store.device(q, writer, device, "Fixture", nil)
				return nil
			})
			api := NewAPI(store, AuthSettings{Mode: "self-hosted", Password: true}, "")
			api.Authenticate = func(_ context.Context, token string) (string, error) { return token, nil }
			call := func(user, path string, body Object, want int) any {
				t.Helper()
				rec := httptest.NewRecorder()
				req := httptest.NewRequest(http.MethodPost, path, bytes.NewReader(jsonBytes(body)))
				req.Header.Set("Authorization", "Bearer "+user)
				req.Header.Set("X-Orka-Governance", "1")
				api.ServeHTTP(rec, req)
				if rec.Code != want {
					t.Fatalf("%s %s: status %d, wanted %d: %s", path, text(body["action"]), rec.Code, want, rec.Body)
				}
				value, err := decode(rec.Body.Bytes())
				if err != nil {
					t.Fatal(err)
				}
				return value
			}
			change := func(revision int64, body string) Object {
				t.Helper()
				file := run(func(q *Queries) any {
					h := store.putBlob(q, project, []byte(body))
					q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, h, len(body))
					q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, h, writer)
					return Object{"path": "content.md", "hash": h, "size": len(body), "executable": false}
				})
				return Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": revision, "resource": Object{"resourceId": resource, "kind": "memory", "source": "codex", "logicalPath": "codex/memory.md", "title": "Build notes", "deleted": false, "files": []any{file}}}
			}
			action := func(user, name string, input Object, code int) any {
				t.Helper()
				return call(user, "/v2/governance/action", Object{"action": name, "input": merge(input, Object{"projectId": project})}, code)
			}
			checkEvidence := func(value any, score int64, reason string) {
				t.Helper()
				if field(value, "evidenceScore") == nil || number(field(value, "evidenceScore")) != score || field(value, "evidenceReason") != reason {
					t.Fatalf("wanted evidence %d (%s), got score %v (%v)", score, reason, field(value, "evidenceScore"), field(value, "evidenceReason"))
				}
			}
			const push = "/v2/sync/push"
			refID := newID()
			ref := change(0, "Upstream notes\n")
			ref["resource"] = merge(object(ref["resource"]), Object{"resourceId": refID, "logicalPath": "codex/upstream.md"})
			refEvent := field(call(writer, push, ref, 200), "event")
			first := call(writer, push, change(0, "Quota 10\nChecks\n"), 200)
			base := number(field(field(first, "event"), "revision"))
			incoming := change(base, "Quota 20\nChecks\nRun audit\n")
			object(incoming["resource"])["contextSources"] = []any{refID}
			calls := 0
			unavailable := true
			store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
				calls++
				if unavailable {
					return nil, memoryUnavailable("jev_network")
				}
				answers := []Object{}
				for range array(state["conflicts"]) {
					answers = append(answers, Object{"choice": "ask"})
				}
				return answers, nil
			})
			target := push + "?memoryDecision=2"
			if tc.selected {
				target = "/v2/sharing/selected?memoryDecision=2"
			}
			call(writer, target, incoming, 503)
			if len(array(action(owner, "requests", Object{}, 200))) != 0 {
				t.Fatal("outage created a review")
			}
			unavailable = false
			ack := call(writer, target, incoming, 200)
			receipt := ack
			if tc.selected {
				if field(ack, "status") != "held" {
					t.Fatalf("held selected share reported %v", field(ack, "status"))
				}
				receipt = field(ack, "receipt")
			}
			checkEvidence(field(receipt, "memoryDecision"), 0, "no_verified_evidence")
			if !heldMemoryReceipt(receipt) || number(field(field(receipt, "event"), "revision")) != base {
				t.Fatal("wrong hold receipt")
			}
			if Canonical(call(writer, target, incoming, 200)) != Canonical(ack) || calls != 2 {
				t.Fatalf("unstable hold or repeated inference: %d", calls)
			}
			if field(field(call(writer, push, incoming, 200), "memoryDecision"), "status") != "rejected" {
				t.Fatal("old client cannot retire hold")
			}
			if tc.governed {
				// A proposal-only citation becoming private must not strand an
				// uploader that missed its original acknowledgment.
				run(func(q *Queries) any {
					q.Exec("insert into orka.resource_access values($1,$2,$3,$4)", project, refID, writer, Object{"mode": "hidden"})
					return nil
				})
				action(writer, "request", Object{"id": incoming["id"]}, 403)
				if Canonical(call(writer, push+"?memoryDecision=2", incoming, 200)) != Canonical(receipt) ||
					Canonical(call(writer, target, incoming, 200)) != Canonical(ack) || calls != 2 {
					t.Fatal("citation restriction changed the original acknowledgment")
				}
				run(func(q *Queries) any {
					q.Exec("delete from orka.resource_access where project_id=$1 and resource_id=$2 and user_id=$3", project, refID, writer)
					return nil
				})
			}
			call(writer, target, merge(incoming, Object{"baseRevision": 0}), 409)
			if len(array(action(owner, "requests", Object{}, 200))) != 0 || len(array(action(other, "requests", Object{}, 200))) != 0 {
				t.Fatal("hold surfaced in the review inbox")
			}
			rows := array(action(writer, "requests", Object{}, 200))
			if len(rows) != 1 || field(rows[0], "status") != "rejected" || field(rows[0], "retained") != true || field(rows[0], "unread") != false || field(rows[0], "canReview") != false {
				t.Fatalf("author's legacy queue cannot settle quietly: %v", rows)
			}
			id := Object{"id": incoming["id"]}
			action(other, "request", id, 403)
			detail := action(writer, "request", id, 200)
			d := object(field(field(detail, "content"), "memoryDecision"))
			if d["currentText"] != "Quota 10\nChecks\nRun audit\n" || d["proposedText"] != "Quota 20\nChecks\nRun audit\n" {
				t.Fatal("lost independent edits")
			}
			status := field(detail, "request")
			checkEvidence(status, 0, "no_verified_evidence")
			action(owner, "decide", merge(id, Object{"previewHash": field(status, "previewHash"), "expectedPolicyRevision": field(status, "policyRevision"), "decision": "approve", "memoryChoice": "accept_incoming"}), 409)
			if Canonical(run(func(q *Queries) any { return store.heldMemoryIDs(q, owner, project) })) != Canonical([]string{resource}) {
				t.Fatal("active context included a disputed memory")
			}
			reader := Reader{Store: store, User: owner}
			contextItems := func() []any {
				reply, err := reader.run(t.Context(), "get_project_context", Object{"projectId": project})
				if err != nil {
					t.Fatal(err)
				}
				return array(field(reply, "items"))
			}
			for _, item := range contextItems() {
				if field(item, "id") == resource {
					t.Fatal("disputed resource leaked into connector context")
				}
			}
			if tc.selected {
				// A suggestion cannot suppress an authorized published fact.
				run(func(q *Queries) any {
					q.Exec(`update orka.review_requests set content=jsonb_set(content,'{suggestion}','true') where project_id=$1 and id=$2`, project, incoming["id"])
					return nil
				})
				if len(run(func(q *Queries) any { return store.heldMemoryIDs(q, owner, project) }).([]string)) != 0 {
					t.Fatal("suggestion masked shared context")
				}
				run(func(q *Queries) any {
					q.Exec(`update orka.review_requests set content=jsonb_set(content,'{suggestion}','false') where project_id=$1 and id=$2`, project, incoming["id"])
					return nil
				})
			}
			if tc.selected {
				old := call(writer, "/v2/sharing/selected?memoryDecision=1", incoming, 200)
				if field(old, "status") != "rejected" {
					t.Fatal("old selected uploader did not settle")
				}
			}
			// Retained file bytes must not be readable just by knowing their hash.
			rawHash := text(field(array(field(incoming["resource"], "files"))[0], "hash"))
			if run(func(q *Queries) any { return store.blobReadable(q, other, project, rawHash) }) != false {
				t.Fatal("other member read retained-only bytes")
			}
			if run(func(q *Queries) any { return store.blobReadable(q, writer, project, rawHash) }) != true {
				t.Fatal("author lost retained bytes")
			}
			// Independently accepted exact content is fresh evidence. Its own write
			// is the only revision, and the original sender keeps its immutable ACK.
			store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
				result := []Object{}
				for range array(state["conflicts"]) {
					result = append(result, Object{"choice": "accept_incoming"})
				}
				return result, nil
			})
			// A later ordinary citation can corroborate the proposed bytes without
			// publishing the disputed target or mutating its original receipt.
			movedRef := change(number(field(refEvent, "revision")), "Quota 20\nChecks\nRun audit\n")
			movedRef["resource"] = merge(object(movedRef["resource"]), Object{"resourceId": refID, "logicalPath": "codex/upstream.md"})
			citedRevision := number(field(field(call(writer, push, movedRef, 200), "event"), "revision"))
			liveRequest := func(id any) Object {
				t.Helper()
				return object(run(func(q *Queries) any {
					return q.One("select payload from orka.review_requests where project_id=$1 and id=$2", project, id)["payload"]
				}))
			}
			checkEvidence(liveRequest(incoming["id"]), 1, "corroborating_citation")
			if !includes(stringsOf(run(func(q *Queries) any { return store.heldMemoryIDs(q, owner, project) })), resource) {
				t.Fatal("ordinary citation released retained text")
			}
			confirmed := call(writer, push, change(base, "Quota 20\nChecks\nRun audit\n"), 200)
			if number(field(field(confirmed, "event"), "revision")) != citedRevision+1 || len(run(func(q *Queries) any { return store.heldMemoryIDs(q, owner, project) }).([]string)) != 0 {
				t.Fatal("accepted candidate did not clear context hold")
			}
			checkEvidence(liveRequest(incoming["id"]), 2, "accepted_target_revision")
			found := false
			for _, item := range contextItems() {
				if field(item, "id") == resource {
					found = true
				}
			}
			if !found {
				t.Fatal("resolved context remained hidden")
			}
			if Canonical(call(writer, target, incoming, 200)) != Canonical(ack) {
				t.Fatal("late retry changed held receipt")
			}
			// A mirror can retry without a connected uploader. First bind it while the
			// upstream revision is known. A newer matching source later publishes
			// the exact held proposal and leaves the historical receipt intact.
			withResource := func(id string, rev int64, body, mirror string) Object {
				m := change(rev, body)
				meta := Object{"topic": "Catalog", "scope": "billing", "provider": "codex", "supersedes": []any{}}
				if mirror != "" {
					meta["mirrorOf"] = mirror
				}
				m["resource"] = merge(object(m["resource"]), Object{"resourceId": id, "source": "shared", "logicalPath": "knowledge/" + id + ".md", "memory": meta})
				return m
			}
			src, mir, derived := newID(), newID(), newID()
			sourceAck := call(writer, push, withResource(src, 0, "signed limit 14\n", ""), 200)
			sourceRev := number(field(field(sourceAck, "event"), "revision"))
			mirrorAck := call(writer, push, withResource(mir, 0, "signed limit 14\n", src), 200)
			checkEvidence(field(mirrorAck, "event"), 2, "verified_source_revision")
			mirrorRev := number(field(field(mirrorAck, "event"), "revision"))
			child := withResource(derived, 0, "Derived limit.\n", "")
			object(child["resource"])["contextSources"] = []any{mir}
			call(writer, push, child, 200)
			wantMirror := withResource(mir, mirrorRev, "signed limit 22\n", src)
			held := call(writer, push+"?memoryDecision=2", wantMirror, 200)
			checkEvidence(field(held, "memoryDecision"), 1, "source_matches_without_proof")
			if !heldMemoryReceipt(held) || field(field(held, "memoryDecision"), "withholdContext") != true {
				t.Fatal("mirror candidate overrode its source")
			}
			suppressed := stringsOf(run(func(q *Queries) any { return store.heldMemoryIDs(q, owner, project) }))
			if !includes(suppressed, mir) || !includes(suppressed, derived) {
				t.Fatalf("did not withhold derived disputed values: %v", suppressed)
			}
			renamed := withResource(src, sourceRev, "signed limit 14\n", "")
			object(renamed["resource"])["title"] = "Renamed catalog"
			call(writer, push, renamed, 200)
			checkEvidence(liveRequest(wantMirror["id"]), 1, "source_matches_without_proof")
			// A stale upload can produce a byte-for-byte identical snapshot
			// without explicitly confirming the current revision.
			stale := withResource(src, sourceRev, "signed limit 14\n", "")
			object(stale["resource"])["title"] = "Renamed catalog"
			staleRevision := number(field(field(call(writer, push, stale, 200), "event"), "revision"))
			if liveRequest(wantMirror["id"])["status"] != "held" {
				t.Fatal("metadata or a stale no-op settled the mirror")
			}
			latest := "signed limit 22\n"
			if tc.selected {
				latest = "signed limit 14\n"
			}
			confirmedSource := withResource(src, staleRevision, latest, "")
			object(confirmedSource["resource"])["title"] = "Renamed catalog"
			call(writer, push, confirmedSource, 200)
			proved := run(func(q *Queries) any { return store.memoryDecisionText(q, project, store.resource(q, project, mir)) })
			checkEvidence(liveRequest(wantMirror["id"]), 2, "verified_source_revision")
			if proved != latest || len(run(func(q *Queries) any { return store.heldMemoryIDs(q, owner, project) }).([]string)) != 0 {
				t.Fatalf("verified source did not settle its mirror: %q", proved)
			}
			if Canonical(call(writer, push+"?memoryDecision=2", wantMirror, 200)) != Canonical(held) {
				t.Fatal("source recheck mutated original receipt")
			}
			// A pre-upgrade row stored the source revision at request arrival.
			// A normal sync discovers the independently reaffirmed pinned target.
			if tc.selected {
				acceptedSource := run(func(q *Queries) any { return store.resource(q, project, src)["revision"] })
				run(func(q *Queries) any {
					q.Exec(`update orka.review_requests set
                        payload=(payload - 'evidenceScore' - 'evidenceReason' - 'resolvedByRevision' - 'resolvedByResource' - 'resolvedAlternative') || '{"status":"held"}',
                        content=jsonb_set(content,'{sourceRevision}',to_jsonb($3::bigint))
                        where project_id=$1 and id=$2`, project, wantMirror["id"], number(acceptedSource))
					return nil
				})
				pulled := run(func(q *Queries) any { return store.pull(q, writer, project, 0, -1, nil, false, true) })
				if includes(stringsOf(field(pulled, "heldMemoryIds")), mir) {
					t.Fatal("first normal pull missed old source attestation")
				}
				migrated := liveRequest(wantMirror["id"])
				checkEvidence(migrated, 2, "verified_source_revision")
				immediate := withResource(mir, mirrorRev, "competing later upload\n", src)
				ack := call(writer, push+"?memoryDecision=2", immediate, 200)
				checkEvidence(field(ack, "memoryDecision"), 2, "verified_source_revision")
				if !heldMemoryReceipt(ack) || field(field(ack, "memoryDecision"), "withholdContext") != false ||
					number(field(field(ack, "event"), "revision")) != mirrorRev ||
					memoryFileHash(object(field(field(ack, "event"), "resource"))) != memoryFileHash(object(field(field(mirrorAck, "event"), "resource"))) {
					t.Fatal("settled first acknowledgement changed target or withheld confirmed context")
				}
				if migrated["resolvedAlternative"] != "current" || number(migrated["resolvedByRevision"]) != number(acceptedSource) {
					t.Fatal("sync did not report the committed source revision")
				}
			}
			if !tc.selected {
				// The mirror's target still contains the old proposal, but its bound
				// authority has moved again. An old held row must stay quiet.
				currentSource := number(run(func(q *Queries) any { return store.resource(q, project, src)["revision"] }))
				call(writer, push, withResource(src, currentSource, "revised upstream only\n", ""), 200)
				run(func(q *Queries) any {
					q.Exec(`update orka.review_requests set payload=(payload - 'evidenceScore' - 'evidenceReason' - 'resolvedByRevision' - 'resolvedByResource' - 'resolvedAlternative') || '{"status":"held"}' where project_id=$1 and id=$2`, project, wantMirror["id"])
					return nil
				})
				pulled := run(func(q *Queries) any { return store.pull(q, writer, project, 0, -1, nil, false, true) })
				checkEvidence(liveRequest(wantMirror["id"]), 0, "no_verified_evidence")
				if !includes(stringsOf(field(pulled, "heldMemoryIds")), mir) || liveRequest(wantMirror["id"])["status"] != "held" {
					t.Fatal("old target overrode a mirror source that since moved")
				}
				// The provider context bound also makes a passive durable hold.
				store.Resolver = &JevResolver{}
				var large = change(number(field(field(confirmed, "event"), "revision")), strings.Repeat("oversized ", 3000)+"\n")
				heldLarge := call(writer, push+"?memoryDecision=2", large, 200)
				if !heldMemoryReceipt(heldLarge) || Canonical(call(writer, push+"?memoryDecision=2", large, 200)) != Canonical(heldLarge) || len(array(action(owner, "requests", Object{}, 200))) != 0 {
					t.Fatal("oversized input prompted or changed on retry")
				}
			}
			// Simulate an installed service upgrading while an uploader still waits
			// for a v1 owner decision. The row is never an actionable owner review.
			run(func(q *Queries) any {
				q.Exec("delete from orka.receipts where project_id=$1 and id=$2", project, incoming["id"])
				q.Exec(`update orka.review_requests set payload=jsonb_set(payload,'{status}','"pending"') where project_id=$1 and id=$2`, project, incoming["id"])
				return nil
			})
			if len(array(action(owner, "requests", Object{}, 200))) != 0 {
				t.Fatal("legacy pending memory prompted owner")
			}
			if !heldMemoryReceipt(call(writer, push+"?memoryDecision=2", incoming, 200)) {
				t.Fatal("legacy pending upload failed to retire")
			}
		})
	}
}
