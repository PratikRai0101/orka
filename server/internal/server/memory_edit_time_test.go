package server

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"strconv"
	"testing"
	"time"
)

func TestMemoryEditTimePostgres(t *testing.T) {
	databaseURL := os.Getenv("ORKA_TEST_MEMORY_SHADOW_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("requires disposable API integration database")
	}
	store, err := Open(t.Context(), databaseURL, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, AuthSettings{Mode: "self-hosted", Password: true}, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) { return token, nil }

	now := time.Now().UnixMilli()
	older, newer := now-60_000, now-30_000
	const (
		original = "Quota 10\nHeader\nKeep check\nFinal note\n"
		current  = "Quota 20\nHeader\nKeep check\nFinal note\nCurrent log\n"
		incoming = "Quota 30\nHeader\nLocal audit\nKeep check\nFinal note\n"
		keep     = "Quota 20\nHeader\nLocal audit\nKeep check\nFinal note\nCurrent log\n"
		take     = "Quota 30\nHeader\nLocal audit\nKeep check\nFinal note\nCurrent log\n"
	)
	for _, tc := range []struct {
		name, version, finalChoice, want             string
		currentTime, incomingTime                    int64
		optIn, selected, exactKeep, contextReference bool
		unknownBase, differentScope                  bool
	}{
		{name: "newer local edit wins", version: "2", currentTime: older, incomingTime: newer, optIn: true, want: take},
		{name: "delayed older upload preserves independent edits and citations", version: "2", currentTime: newer, incomingTime: older, optIn: true, selected: true, contextReference: true, want: keep},
		{name: "keep exact current bytes without rejected citation", version: "2", currentTime: newer, incomingTime: older, optIn: true, exactKeep: true, contextReference: true, want: current},
		{name: "disabled", version: "2", currentTime: older, incomingTime: newer},
		{name: "missing incoming clock", version: "2", currentTime: older, optIn: true},
		{name: "missing shared clock", version: "2", incomingTime: newer, optIn: true},
		{name: "equal clocks", version: "2", currentTime: older, incomingTime: older, optIn: true},
		{name: "future local clock", version: "2", currentTime: older, incomingTime: now + 3600_000, optIn: true},
		{name: "legacy request", version: "1", currentTime: older, incomingTime: newer, optIn: true},
		{name: "unknown shared base", version: "2", currentTime: older, incomingTime: newer, optIn: true, unknownBase: true},
		{name: "edited scope", version: "2", currentTime: older, incomingTime: newer, optIn: true, differentScope: true},
		{name: "settled JEV decision is unchanged", version: "2", currentTime: older, incomingTime: newer, optIn: true, finalChoice: "keep_current", want: keep},
	} {
		t.Run(tc.name, func(t *testing.T) {
			user, device, resource := newID(), newID(), newID()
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
				project, _ = store.createProject(q, user, "Clock fixture", tc.selected, nil, nil, false)
				store.device(q, user, device, "Fixture", nil)
				return nil
			})
			change := func(baseRevision int64, body string) Object {
				t.Helper()
				file := run(func(q *Queries) any {
					h := store.putBlob(q, project, []byte(body))
					q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, h, len(body))
					q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, h, user)
					return Object{"path": "content.md", "hash": h, "size": len(body), "executable": false}
				})
				input := Object{"resourceId": resource, "kind": "memory", "source": "codex", "logicalPath": "codex/memory.md", "title": "Clock fixture", "deleted": false, "files": []any{file}}
				if tc.differentScope {
					input["source"], input["logicalPath"] = "shared", "knowledge/"+resource+".md"
					input["memory"] = Object{"topic": "Quota", "scope": "first", "provider": "manual"}
				}
				return Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": baseRevision, "resource": input}
			}
			send := func(body Object, version string, editedAt int64, optIn bool) Object {
				t.Helper()
				path := "/v2/sync/push"
				if tc.selected {
					path = "/v2/sharing/selected"
				}
				query := url.Values{"memoryDecision": {version}}
				if editedAt != 0 {
					query.Set(memoryEditedAtField, strconv.FormatInt(editedAt, 10))
				}
				if optIn {
					query.Set("memoryConflict", "newest")
				}
				req := httptest.NewRequest(http.MethodPost, path+"?"+query.Encode(), bytes.NewReader(jsonBytes(body)))
				req.Header.Set("Authorization", "Bearer "+user)
				req.Header.Set("X-Orka-Governance", "1")
				rec := httptest.NewRecorder()
				api.ServeHTTP(rec, req)
				if rec.Code != http.StatusOK {
					t.Fatalf("%s: got %d, want 200: %s", path, rec.Code, rec.Body)
				}
				response, err := decode(rec.Body.Bytes())
				if err != nil {
					t.Fatal(err)
				}
				if tc.selected {
					return object(field(response, "receipt"))
				}
				return object(response)
			}
			resolverChoice := "accept_incoming"
			calls := 0
			store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
				calls++
				var answers []Object
				for range array(state["conflicts"]) {
					answers = append(answers, Object{"choice": resolverChoice})
				}
				return answers, nil
			})
			var sourceID string
			if tc.contextReference {
				sourceID = newID()
				source := change(0, "Quota reference\n")
				input := object(source["resource"])
				input["resourceId"], input["logicalPath"] = sourceID, "codex/reference.md"
				send(source, "2", older, false)
			}
			base := send(change(0, original), "2", older-60_000, false)
			baseRevision := number(field(base["event"], "revision"))
			shared := send(change(baseRevision, current), "2", tc.currentTime, false)
			sharedRevision := number(field(shared["event"], "revision"))
			if actual := number(field(field(shared["event"], "resource"), memoryEditedAtField)); actual != tc.currentTime {
				t.Fatalf("stored shared time = %d, want %d", actual, tc.currentTime)
			}
			// Re-uploading identical bytes cannot make them a newer edit.
			shared = send(change(sharedRevision, current), "2", now-1_000, true)
			sharedRevision = number(field(shared["event"], "revision"))
			if actual := number(field(field(shared["event"], "resource"), memoryEditedAtField)); actual != tc.currentTime {
				t.Fatalf("same-byte upload changed time from %d to %d", tc.currentTime, actual)
			}
			resolverChoice = "ask"
			if tc.finalChoice != "" {
				resolverChoice = tc.finalChoice
			}
			if tc.unknownBase {
				baseRevision = 0
			}
			incomingText := incoming
			if tc.exactKeep {
				incomingText = "Quota 30\nHeader\nKeep check\nFinal note\n"
			}
			update := change(baseRevision, incomingText)
			updateResource := object(update["resource"])
			updateResource["title"] = "Local renaming"
			if tc.differentScope {
				object(updateResource["memory"])["scope"] = "second"
			}
			if sourceID != "" {
				updateResource["contextSources"] = []string{sourceID}
			}
			receipt := send(update, tc.version, tc.incomingTime, tc.optIn)
			if tc.want == "" {
				wantStatus := "held"
				if tc.version != "2" {
					wantStatus = "rejected"
				}
				if field(receipt["memoryDecision"], "status") != wantStatus || number(field(receipt["event"], "revision")) != sharedRevision {
					t.Fatalf("unresolved edit should keep shared revision %d: %v", sharedRevision, receipt)
				}
			} else {
				accepted := object(field(receipt["event"], "resource"))
				if receipt["memoryDecision"] != nil || field(receipt["event"], "evidenceScore") != nil || number(accepted["revision"]) <= sharedRevision {
					t.Fatalf("expected ordinary publication, not proof or a hold: %v", receipt)
				}
				if got := run(func(q *Queries) any { return store.memoryDecisionText(q, project, accepted) }); got != tc.want {
					t.Fatalf("got %q, want %q", got, tc.want)
				}
				if tc.finalChoice == "" {
					wantTitle := "Local renaming"
					if tc.currentTime > tc.incomingTime {
						wantTitle = "Clock fixture"
					}
					if got := accepted["title"]; got != wantTitle {
						t.Fatalf("accepted title = %q, want %q", got, wantTitle)
					}
				}
				if sourceID != "" && includes(stringsOf(accepted["contextSources"]), sourceID) == tc.exactKeep {
					t.Fatalf("accepted citation should follow its text: %v", accepted["contextSources"])
				}
				wantTime := max(tc.currentTime, tc.incomingTime)
				if tc.finalChoice != "" {
					wantTime = 0 // Otherwise-composed text has no single corresponding local edit time.
				}
				if got := number(accepted[memoryEditedAtField]); got != wantTime {
					t.Fatalf("accepted edit time = %d, want %d", got, wantTime)
				}
			}
			previousCalls := calls
			if again := send(update, tc.version, now-500, !tc.optIn); Canonical(again) != Canonical(receipt) || calls != previousCalls {
				t.Fatalf("retry re-ran the decision or changed the receipt: %v", again)
			}
		})
	}
}

func TestMemoryTimeProvenancePostgres(t *testing.T) {
	databaseURL := os.Getenv("ORKA_TEST_MEMORY_SHADOW_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("requires disposable API integration database")
	}
	store, err := Open(t.Context(), databaseURL, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	api := NewAPI(store, AuthSettings{Mode: "self-hosted", Password: true}, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) { return token, nil }
	store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
		var answers []Object
		for range array(state["conflicts"]) {
			answers = append(answers, Object{"choice": "ask"})
		}
		return answers, nil
	})
	const before, after = "Quota 10\n", "Quota 20\n"
	for _, name := range []string{"same target", "designated source"} {
		t.Run(name, func(t *testing.T) {
			user, device, source := newID(), newID(), newID()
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
				project, _ = store.createProject(q, user, "Memory provenance", false, nil, nil, false)
				store.device(q, user, device, "Fixture", nil)
				return nil
			})
			input := func(id, body, mirrorOf string) Object {
				t.Helper()
				file := run(func(q *Queries) any {
					h := store.putBlob(q, project, []byte(body))
					q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, h, len(body))
					q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, h, user)
					return Object{"path": "content.md", "hash": h, "size": len(body), "executable": false}
				})
				meta := Object{"topic": "Quota", "scope": "billing", "provider": "manual", "supersedes": []any{}}
				if mirrorOf != "" {
					meta["mirrorOf"] = mirrorOf
				}
				return Object{"resourceId": id, "kind": "memory", "source": "shared", "logicalPath": "knowledge/" + id + ".md", "title": "Quota", "deleted": false, "files": []any{file}, "memory": meta}
			}
			send := func(id string, base int64, resource Object, editedAt int64, optIn bool) Object {
				t.Helper()
				query := url.Values{"memoryDecision": {"2"}}
				if editedAt > 0 {
					query.Set(memoryEditedAtField, strconv.FormatInt(editedAt, 10))
				}
				if optIn {
					query.Set("memoryConflict", "newest")
				}
				body := Object{"version": 2, "projectId": project, "id": id, "deviceId": device, "baseRevision": base, "resource": resource}
				req := httptest.NewRequest(http.MethodPost, "/v2/sync/push?"+query.Encode(), bytes.NewReader(jsonBytes(body)))
				req.Header.Set("Authorization", "Bearer "+user)
				rec := httptest.NewRecorder()
				api.ServeHTTP(rec, req)
				if rec.Code != http.StatusOK {
					t.Fatalf("got %d, want 200: %s", rec.Code, rec.Body)
				}
				response, err := decode(rec.Body.Bytes())
				if err != nil {
					t.Fatal(err)
				}
				return object(response)
			}
			resource := func(receipt Object) Object { return object(field(receipt["event"], "resource")) }
			now := time.Now().UnixMilli()
			sourceBase := number(resource(send(newID(), 0, input(source, before, ""), now-60_000, false))["revision"])
			target, targetBase, mirrorOf := source, sourceBase, ""
			if name == "designated source" {
				target, mirrorOf = newID(), source
				targetBase = number(resource(send(newID(), 0, input(target, before, mirrorOf), 0, false))["revision"])
			}
			holdID := newID()
			if held := send(holdID, targetBase, input(target, after, mirrorOf), 0, false); !heldMemoryReceipt(held) {
				t.Fatalf("expected an original hold: %v", held)
			}
			assertHold := func(status string, score int64, reason string) {
				t.Helper()
				request := object(run(func(q *Queries) any {
					return q.One("select payload from orka.review_requests where project_id=$1 and id=$2", project, holdID)["payload"]
				}))
				if request["status"] != status || number(request["evidenceScore"]) != score || request["evidenceReason"] != reason {
					t.Fatalf("expected %s with score %d (%s), got %v", status, score, reason, request)
				}
			}
			winner := send(newID(), sourceBase, input(source, after, ""), now-30_000, true)
			current := resource(winner)
			if !flag(current[memoryTimeDerived]) || winner["memoryDecision"] != nil || memoryFileHash(current) != bytesHash([]byte(after)) {
				t.Fatalf("expected time-picked bytes: %v", winner)
			}
			wantScore, wantReason := int64(0), "no_verified_evidence"
			if mirrorOf != "" {
				wantScore, wantReason = 1, "source_matches_without_proof"
				mirrored := send(newID(), 0, input(newID(), after, source), 0, false)
				if !flag(resource(mirrored)[memoryTimeDerived]) || field(resource(mirrored)["memorySource"], "resourceId") != source || field(mirrored["event"], "evidenceScore") != nil {
					t.Fatalf("an exact mirror must retain its binding without promoting time-derived proof: %v", mirrored)
				}
			}
			assertHold("held", wantScore, wantReason)
			for _, scope := range []string{"support", "billing"} {
				rename := resourceInputOnly(current)
				rename["title"] = "Updated title"
				rename["memory"] = merge(object(rename["memory"]), Object{"scope": scope})
				current = resource(send(newID(), number(current["revision"]), rename, 0, false))
				if !flag(current[memoryTimeDerived]) {
					t.Fatalf("unchanged bytes lost time-choice provenance on metadata edit: %v", current)
				}
			}
			assertHold("held", wantScore, wantReason)
			reaffirmed := resource(send(newID(), number(current["revision"]), resourceInputOnly(current), 0, false))
			if flag(reaffirmed[memoryTimeDerived]) {
				t.Fatalf("explicit republication did not reaffirm these bytes: %v", reaffirmed)
			}
			if mirrorOf == "" {
				assertHold("reconciled", 2, "accepted_target_revision")
			} else {
				assertHold("reconciled", 2, "verified_source_revision")
				if latest := run(func(q *Queries) any { return memoryFileHash(store.resource(q, project, target)) }); latest != bytesHash([]byte(after)) {
					t.Fatalf("mirror did not publish independently proved bytes: %v", latest)
				}
			}
		})
	}
}
