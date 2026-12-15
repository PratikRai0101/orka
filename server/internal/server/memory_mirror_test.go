package server

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

func TestScopedMeasurementsAndQualifications(t *testing.T) {
	const stage = "The staging scanner runs every 3 hours.\r\n"
	const prod = "The production scanner runs every 6 hours.\n"
	base := "The staging scanner runs every 1 hour.\n"
	resolver := memoryResolverFunc(func(_ context.Context, _ Object) ([]Object, error) {
		t.Fatal("scoped measurement used inference")
		return nil, nil
	})
	out, _, err := ConsolidateLearnedMemory(t.Context(), base, stage, prod, Object{}, resolver)
	if err != nil || out != stage+prod {
		t.Fatalf("scope union = %q (%v)", out, err)
	}
	for _, tc := range [][3]string{
		{base, stage, "The staging scanner runs every 20 hours.\n"},
		{base, stage, "The production scanner runs every 6 hours, including staging.\n"},
		{"One global schedule applies everywhere.\n", stage, prod},
		{base + "Only one environment can run.\n", stage, prod},
		{stage, prod, stage},
		{stage, stage, prod},
	} {
		if independentMeasurements(tc[0], tc[1], tc[2], false) || scopedProposal(tc[0], tc[1], tc[2]) != "" {
			t.Fatal("unsupported measurement was eligible", tc)
		}
	}
	const brief = "Uploads require approval."
	const long = brief + " Local test uploads also require an audit record."
	if scopedProposal(long, long, brief) != "" || scopedProposal("Policy pending.", brief, long) != "accept_incoming" {
		t.Fatal("qualified detail or deliberate removal misclassified")
	}
}

func TestScopeVerifierRequiresBothPresentations(t *testing.T) {
	c, n := "The ledger service uses a 3-day cache.\n", "The notes service uses a 2-day cache.\n"
	b := "The ledger service uses a 1-day cache.\n"
	state := Object{"base": b, "current": c, "incoming": n, "conflicts": []any{Object{"base": b, "current": c, "incoming": n}}}
	for _, tc := range []struct {
		second string
		fail   bool
		want   string
	}{{"hold", false, "ask"}, {"allow", false, "keep_both"}, {"allow", true, ""}} {
		service := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
			body, _ := io.ReadAll(req.Body)
			raw, _ := decode(body)
			wire := object(object(raw)["state"])
			questions := field(raw, "questions")
			for i, order := range []string{"FIRST", "SECOND"} {
				prompt := text(field(field(questions, []string{"conflict_0", "conflict_1"}[i]), "instructions"))
				if prompt != strings.ToUpper(prompt) ||
					!strings.HasPrefix(prompt, "CHECK ONLY THE "+order+" PRESENTATION. ALLOW ONLY IF THE NAMES") {
					t.Error("unexpected scope verification instructions")
				}
			}
			if field(wire["first"], "left") != c || field(wire["second"], "left") != n || field(wire["first"], "right") != n || field(wire["second"], "right") != c {
				t.Error("verification lost presentation mapping")
			}
			first, second := field(wire["first"], "comparisonContext"), field(wire["second"], "comparisonContext")
			if field(wire["editContext"], "branchRelationship") != "both edits descend from the supplied base" ||
				field(field(first, "left"), "versionRole") != "shared_head" ||
				field(field(first, "right"), "versionRole") != "submitted_edit" ||
				field(field(second, "left"), "versionRole") != "submitted_edit" ||
				field(field(second, "right"), "versionRole") != "shared_head" {
				t.Error("scope fallback lost the relationship between the text and its original version")
			}
			if tc.fail {
				w.WriteHeader(503)
				return
			}
			answers := Object{}
			for i, k := range []string{"allow", tc.second} {
				ps := Object{"allow": 0, "hold": 0}
				ps[k] = 1
				answers[[]string{"conflict_0", "conflict_1"}[i]] = Object{"type": "choice", "choice": k, "probabilities": ps, "confidence": 1}
			}
			w.Write(jsonBytes(Object{"model": jevModel, "usage": Object{"input_tokens": 1, "output_tokens": 1}, "answers": answers}))
		}))
		r := ownerJev{&JevResolver{Enabled: true, APIKey: "fixture", URL: service.URL}}
		results, err := r.verifyScopedProposal(t.Context(), state, []Object{{"choice": "ask"}})
		service.Close()
		if (err != nil) != tc.fail || !tc.fail && results[0]["choice"] != tc.want {
			t.Fatalf("%v %v", results, err)
		}
	}
}

// Use the real MCP creation writer and sync transactions on a disposable database.
func TestMemoryMirrorPostgres(t *testing.T) {
	url := os.Getenv("ORKA_TEST_MEMORY_SHADOW_DATABASE_URL")
	if url == "" {
		t.Skip("disposable PostgreSQL required")
	}
	store, err := Open(t.Context(), url, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	owner := newID()
	var project string
	run := func(fn func(*Queries) any) any {
		t.Helper()
		v, err := store.transaction(t.Context(), fn)
		if err != nil {
			t.Fatal(err)
		}
		return v
	}
	run(func(q *Queries) any {
		project, _ = store.createProject(q, owner, "Verified source", false, nil, nil, false)
		return nil
	})
	reader := Reader{Store: store, User: owner}
	authoritative := newID()
	mirror := newID()
	create := func(id, value, scope, source string) (any, error) {
		return store.transaction(t.Context(), func(q *Queries) any {
			in := Object{"projectId": project, "requestId": id, "title": "Quantity", "scope": scope, "text": value}
			if source != "" {
				in["mirrorOf"] = source
			}
			return reader.writeText(q, "create_memory", in)
		})
	}
	rev := func(id string) int64 {
		return run(func(q *Queries) any { return number(store.resource(q, project, id)["revision"]) }).(int64)
	}
	write := func(id, body string, base int64, stripBinding bool) Object {
		return object(run(func(q *Queries) any {
			accepted := store.resource(q, project, id)
			r := resourceInputOnly(accepted)
			if stripBinding {
				delete(object(r["memory"]), "mirrorOf")
			}
			h := store.putBlob(q, project, []byte(body))
			q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, h, len(body))
			q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, h, owner)
			r["files"] = []any{Object{"path": "content.md", "hash": h, "size": len(body), "executable": false}}
			change := Object{"version": 2, "id": newID(), "projectId": project, "deviceId": reader.operationDevice(q), "baseRevision": base, "resource": r}
			return store.change(q, owner, change, ChangeOptions{})
		}))
	}
	if _, err = create(authoritative, "Fixed at six.\n", "billing", ""); err != nil {
		t.Fatal(err)
	}
	if _, err = create(newID(), "Fixed at six.\n", "other", authoritative); err == nil {
		t.Fatal("cross-scope mirror accepted")
	}
	if _, err = create(newID(), "Invented.\n", "billing", authoritative); err == nil {
		t.Fatal("invented source authority accepted")
	}
	if _, err = create(mirror, "Fixed at six.\n", "billing", authoritative); err != nil {
		t.Fatal(err)
	}
	first := rev(mirror)
	calls := 0
	store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
		calls++
		return []Object{{"choice": "accept_incoming"}}, nil
	})
	write(authoritative, "Fixed at eight.\n", rev(authoritative), false)
	matching := write(mirror, "Fixed at eight.\n", first, true)
	newRev := number(field(matching["event"], "revision"))
	proof := object(field(field(matching["event"], "resource"), "memorySource"))
	if proof["resourceId"] != authoritative || number(proof["revision"]) != rev(authoritative) {
		t.Fatal("published mirror lost its verified source revision", proof)
	}
	if newRev <= first || calls != 1 || text(field(field(field(matching["event"], "resource"), "memory"), "mirrorOf")) != authoritative {
		t.Fatalf("source update failed: %v", matching)
	}
	// Submitting an old source value with an old base has no authority to revert a mirror.
	write(mirror, "Fixed at six.\n", first, true)
	if rev(mirror) != newRev || calls != 1 {
		t.Fatal("stale data replayed as a correction")
	}
	write(mirror, "Fixed at ten.\r\n", newRev, true)
	if rev(mirror) != newRev || calls != 1 {
		t.Fatal("unverified update reached mirror")
	}
	write(authoritative, "Fixed at ten.\r\n", rev(authoritative), false)
	r := object(run(func(q *Queries) any { return store.resource(q, project, mirror) }))
	if memoryFileHash(r) != bytesHash([]byte("Fixed at ten.\r\n")) || number(r["revision"]) <= newRev || calls != 2 {
		t.Fatalf("later authenticated source revision did not release its exact held variant: %v", r)
	}
}
