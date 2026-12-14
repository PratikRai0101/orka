package server

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"
)

func TestMemoryShadowSettings(t *testing.T) {
	for _, tc := range []struct {
		flag, enabled, key string
		want, invalid      bool
	}{
		{"", "true", "test", false, false}, {"true", "true", "test", true, false}, {"true", "false", "test", false, false},
		{"true", "true", "", false, false}, {"false", "true", "test", false, false}, {"yes", "true", "test", false, true},
	} {
		r, err := memorySettings(map[string]string{"MEMORY_JEV_SHADOW_ENABLED": tc.flag, "MEMORY_JEV_ENABLED": tc.enabled, "JEV_API_KEY": tc.key})
		if (err != nil) != tc.invalid || err == nil && r.shadowEnabled != tc.want {
			t.Fatalf("unexpected shadow setting for %q", tc.flag)
		}
	}
}

func TestMemoryShadowChoiceContract(t *testing.T) {
	hunk := Object{"base": "A", "current": "B", "incoming": "C", "startLine": 12, "endLine": 13}
	state := Object{"base": "private full document", "context": Object{"title": "private title"}, "conflicts": []any{hunk}}
	calls := 0
	for _, tc := range []struct {
		status        int
		probabilities Object
		want          string
		failure       bool
	}{
		{200, Object{"keep_current": .01, "accept_incoming": .08, "keep_both": .01, "ask": .9}, "ask", false},
		{200, Object{"keep_current": .30, "accept_incoming": .59, "keep_both": .01, "ask": .1}, "ask", false},
		{200, Object{"keep_current": .01, "accept_incoming": .9, "keep_both": .01, "ask": .08}, "accept_incoming", false},
		{200, Object{"keep_current": .0, "accept_incoming": .9, "keep_both": .1}, "", true},
		{503, nil, "", true},
	} {
		deployed := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			calls++
			body, _ := io.ReadAll(r.Body)
			v, err := decode(body)
			if err != nil {
				t.Error(err)
				return
			}
			req := object(v)
			expected := Object{"base": "A", "current": "B", "incoming": "C"}
			q := object(field(req["questions"], "conflict_0"))
			if Canonical(req["state"]) != Canonical(expected) || req["model"] != jevModel ||
				len(object(q["criteria"])) != 4 || field(q["criteria"], "ask") == nil || strings.Contains(string(body), "private") {
				t.Error("shadow request contained the wrong context or options")
			}
			w.WriteHeader(tc.status)
			if tc.probabilities != nil {
				raw := "accept_incoming"
				if realNumber(tc.probabilities["ask"]) > .8 {
					raw = "ask"
				}
				fmt.Fprint(w, string(jsonBytes(Object{"model": jevModel, "usage": Object{"input_tokens": 10, "output_tokens": 8}, "answers": Object{"conflict_0": Object{"type": "choice", "choice": raw, "probabilities": tc.probabilities, "confidence": .8}}})))
			}
		}))
		before := calls
		r := &JevResolver{Enabled: true, APIKey: "test", URL: deployed.URL}
		out, err := r.Shadow().Resolve(t.Context(), state)
		deployed.Close()
		if (err != nil) != tc.failure || calls-before != 1 || err == nil && (len(out) != 1 || out[0]["choice"] != tc.want || out[0]["rawChoice"] == nil) {
			t.Fatalf("wrong shadow result: %v, %v, calls=%d", out, err, calls-before)
		}
	}
	if _, err := (&JevResolver{Enabled: true, APIKey: "test"}).Shadow().Resolve(t.Context(), Object{"conflicts": make([]any, maxShadowHunks+1)}); err == nil {
		t.Fatal("oversized episode accepted")
	}
}

func TestOwnerPublicationRequiresStrongerVoteThanShadow(t *testing.T) {
	hunk := Object{"base": "original", "current": "accepted", "incoming": "proposed"}
	state := Object{"conflicts": []any{hunk}}
	for _, tc := range []struct {
		probability float64
		want        string
	}{{0.8, "ask"}, {0.85, "keep_current"}} {
		server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
			p := Object{"keep_current": tc.probability, "accept_incoming": 0.0, "keep_both": 0.0, "ask": 1 - tc.probability}
			answer := Object{"type": "choice", "choice": "keep_current", "probabilities": p, "confidence": tc.probability}
			fmt.Fprint(w, string(jsonBytes(Object{"model": jevModel, "usage": Object{"input_tokens": 1, "output_tokens": 1}, "answers": Object{"conflict_0": answer}})))
		}))
		r := &JevResolver{Enabled: true, APIKey: "fixture", URL: server.URL}
		want, err := r.OwnerDecisions().Resolve(t.Context(), state)
		observed, shadowErr := r.Shadow().Resolve(t.Context(), state)
		server.Close()
		if err != nil || shadowErr != nil || len(want) != 1 || len(observed) != 1 || want[0]["choice"] != tc.want || observed[0]["choice"] != "keep_current" {
			t.Fatalf("probability %v: got owner %v (%v), shadow %v (%v)", tc.probability, want, err, observed, shadowErr)
		}
	}
}

func TestOwnerVerifiesOnlyMarginalChoicesInSwappedOrder(t *testing.T) {
	cases := []struct {
		first, verify, want   string
		firstVote, secondVote float64
	}{
		{"keep_current", "accept_incoming", "keep_current", .65, .75},
		{"accept_incoming", "keep_current", "accept_incoming", .84, .65},
		{"keep_both", "keep_both", "keep_both", .8, .8},
		{"keep_current", "keep_current", "ask", .8, .8},
		{"accept_incoming", "accept_incoming", "ask", .8, .8},
		{"keep_current", "accept_incoming", "ask", .8, .6},
		{"keep_current", "", "ask", .64, 0},
		{"accept_incoming", "", "accept_incoming", .85, 0},
		{"ask", "", "ask", .9, 0},
	}
	vote := func(choice string, probability float64) Object {
		p := Object{"keep_current": 0., "accept_incoming": 0., "keep_both": 0., "ask": 0.}
		other := "ask"
		if choice == "ask" {
			other = "keep_current"
		}
		p[choice], p[other] = probability, 1-probability
		return Object{"type": "choice", "choice": choice, "confidence": probability, "probabilities": p}
	}
	hunks, swapped := []any{}, []any{}
	first, second := Object{}, Object{}
	for i, tc := range cases {
		base, current, incoming := fmt.Sprintf("base %d", i), fmt.Sprintf("current %d", i), fmt.Sprintf("incoming %d", i)
		hunks = append(hunks, Object{"base": base, "current": current, "incoming": incoming})
		first[fmt.Sprintf("conflict_%d", i)] = vote(tc.first, tc.firstVote)
		if tc.verify != "" {
			second[fmt.Sprintf("conflict_%d", len(swapped))] = vote(tc.verify, tc.secondVote)
			swapped = append(swapped, Object{"base": base, "current": incoming, "incoming": current})
		}
	}
	for _, outage := range []bool{false, true} {
		calls := 0
		var deadline time.Time
		r := &JevResolver{Enabled: true, APIKey: "test", Client: &http.Client{Transport: jevTransportFunc(func(req *http.Request) (*http.Response, error) {
			calls++
			when, ok := req.Context().Deadline()
			if !ok || (calls == 2 && when != deadline) {
				t.Fatal("provider calls must share a deadline")
			}
			deadline = when
			expected, answers := hunks, first
			if calls == 2 {
				if outage {
					return nil, errors.New("verification unavailable")
				}
				expected, answers = swapped, second
			}
			data, _ := io.ReadAll(req.Body)
			body, _ := decode(data)
			state := object(field(body, "state"))
			presented := array(state["conflicts"])
			if calls > 2 || len(presented) != len(expected) {
				t.Fatal("wrong number of hunks or calls")
			}
			branch, editBase := "both edits descend from the supplied base", "the supplied common base"
			if outage {
				branch, editBase = "the common base revision is unknown", "unknown"
			}
			if field(state["editContext"], "branchRelationship") != branch || strings.Contains(string(data), "internal title") {
				t.Fatal("unexpected base context or leaked metadata")
			}
			currentRole, incomingRole := "shared_head", "submitted_edit"
			if calls == 2 {
				currentRole, incomingRole = incomingRole, currentRole
			}
			for i, hunk := range presented {
				h := clone(object(hunk))
				roles := object(h["comparisonContext"])
				if field(roles["current"], "versionRole") != currentRole || field(roles["incoming"], "versionRole") != incomingRole ||
					field(roles["current"], "editBase") != editBase || field(roles["incoming"], "editBase") != editBase {
					t.Fatalf("roles or base detached from their text on call %d", calls)
				}
				delete(h, "comparisonContext")
				if Canonical(h) != Canonical(expected[i]) {
					t.Fatal("wrong hunk text or presentation order")
				}
			}
			prompt := text(field(field(field(body, "questions"), "conflict_0"), "instructions"))
			if prompt != strings.ToUpper(prompt) || !strings.Contains(prompt, "KEEP ONE COPY OF EQUIVALENT FACTS") ||
				!strings.HasPrefix(prompt, "DECIDE ONLY THE SPAN AT INDEX 0. COMPARE EACH EDIT WITH THE BASE.") {
				t.Fatal("unexpected learned-memory instructions")
			}
			response := Object{"model": jevModel, "usage": Object{"input_tokens": 1, "output_tokens": 1}, "answers": answers}
			return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(string(jsonBytes(response))))}, nil
		})}}
		answers, err := r.OwnerDecisions().Resolve(t.Context(), Object{"conflicts": hunks, "context": Object{"sharedBaseKnown": !outage, "title": "internal title"}})
		if calls != 2 || (err != nil) != outage || (outage && (answers != nil || !strings.Contains(err.Error(), "jev_network"))) {
			t.Fatalf("unexpected verification result: calls=%d answers=%v err=%v", calls, answers, err)
		}
		if !outage {
			for i, tc := range cases {
				if answers[i]["choice"] != tc.want || answers[i]["rawChoice"] != tc.first {
					t.Errorf("hunk %d: got %v, wanted %s", i, answers[i], tc.want)
				}
			}
		}
	}
}

func TestMemoryShadowMultipleHunksShareOneAttempt(t *testing.T) {
	hunk := Object{"base": "a", "current": "b", "incoming": "c"}
	requests := 0
	r := &JevResolver{Enabled: true, APIKey: "test", Client: &http.Client{Transport: jevTransportFunc(func(req *http.Request) (*http.Response, error) {
		requests++
		data, _ := io.ReadAll(req.Body)
		raw, _ := decode(data)
		v := object(raw)
		if Canonical(v["state"]) != Canonical(Object{"conflicts": []any{hunk, hunk}}) || len(object(v["questions"])) != 2 ||
			!strings.Contains(text(field(field(v["questions"], "conflict_1"), "instructions")), "conflicts[1]") {
			t.Error("multi-hunk request lost its span mapping")
		}
		answer := func(choice string) Object {
			probabilities := Object{"keep_current": 0.0, "accept_incoming": 0.0, "keep_both": 0.0, "ask": 0.0}
			probabilities[choice] = 1.0
			return Object{"type": "choice", "choice": choice, "probabilities": probabilities, "confidence": 1.0}
		}
		response := Object{"model": jevModel, "usage": Object{"input_tokens": 1, "output_tokens": 1}, "answers": Object{"conflict_1": answer("ask"), "conflict_0": answer("keep_current")}}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(string(jsonBytes(response))))}, nil
	})}}
	results, err := r.Shadow().Resolve(t.Context(), Object{"conflicts": []any{hunk, hunk}})
	if err != nil || requests != 1 || len(results) != 2 || results[0]["choice"] != "keep_current" || results[1]["choice"] != "ask" {
		t.Fatal("unordered or incomplete four-choice batch")
	}
}

func TestMemoryShadowDoesNotWaitForProvider(t *testing.T) {
	started := make(chan struct{})
	done := make(chan struct{})
	p := newMemoryShadow(memoryResolverFunc(func(ctx context.Context, _ Object) ([]Object, error) {
		close(started)
		<-ctx.Done()
		return nil, ctx.Err()
	}))
	ctx, cancel := context.WithCancel(t.Context())
	go func() { p.run(ctx); close(done) }()
	defer func() { cancel(); <-done }()
	job := memoryShadowEpisode{key: "synthetic", hunks: []any{Object{"base": "a", "current": "b", "incoming": "c"}}, authoritative: []string{"keep_current"}}
	p.submit(job)
	select {
	case <-started:
	case <-time.After(2 * time.Second):
		t.Fatal("worker did not claim episode")
	}
	for i := 0; i < cap(p.jobs)+1; i++ {
		p.submit(job)
	}
	if p.queueFull.Load() != 1 || len(p.jobs) != cap(p.jobs) {
		t.Fatal("saturated queue did not drop the excess sample")
	}
}

func TestMemoryShadowPostgres(t *testing.T) {
	db := os.Getenv("ORKA_TEST_MEMORY_SHADOW_DATABASE_URL")
	if db == "" {
		t.Skip("requires the disposable API integration database")
	}
	store, err := Open(t.Context(), db, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err = store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	actor, device, id := newID(), newID(), newID()
	var project string
	var initial, edited Object
	stockCalls := 0
	var stockFailure error
	store.Resolver = memoryResolverFunc(func(context.Context, Object) ([]Object, error) {
		stockCalls++
		if stockFailure != nil {
			return nil, stockFailure
		}
		return []Object{memoryAnswer("accept_incoming")}, nil
	})
	// Keeping the worker stopped makes the queue directly observable and proves that
	// committed writes and reads do not depend on any background provider progress.
	store.memoryShadow = newMemoryShadow(nil)
	run := func(f func(*Queries) any) (any, error) { return store.transaction(t.Context(), f) }
	_, err = run(func(q *Queries) any {
		project, _ = store.createProject(q, actor, "Synthetic memory shadow", true, nil, nil, false)
		store.device(q, actor, device, "Fixture", nil)
		input := func(body string) Object {
			hash := store.putBlob(q, project, []byte(body))
			q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3)", project, hash, len(body))
			q.Exec("insert into orka.blob_uploads values($1,$2,$3)", project, hash, actor)
			return Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": 0,
				"resource": Object{"resourceId": id, "kind": "memory", "source": "codex", "logicalPath": "codex/fixture.md", "title": "Private fixture title", "deleted": false,
					"files": []any{Object{"path": "content.md", "hash": hash, "size": len(body), "executable": false}}}}
		}
		initial = input("Before\n")
		edited = input("After\n")
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	save := func(input Object, options ChangeOptions) (any, error) {
		return run(func(q *Queries) any { return store.change(q, actor, input, options) })
	}
	first, err := save(initial, ChangeOptions{})
	if err != nil {
		t.Fatal(err)
	}
	if stockCalls != 0 || len(store.memoryShadow.jobs) != 0 {
		t.Fatal("deterministic creation triggered inference")
	}
	edited["baseRevision"] = field(field(first, "event"), "revision")
	_, err = save(edited, ChangeOptions{Preview: true})
	if err != nil {
		t.Fatal(err)
	}
	if len(store.memoryShadow.jobs) != 0 {
		t.Fatal("unpublished preview was enqueued")
	}
	stockFailure = memoryUnavailable("jev_uncertain")
	if _, err = save(edited, ChangeOptions{}); err == nil || store.memoryShadow.uncertainAttempts.Load() != 1 {
		t.Fatal("authoritative uncertainty or failure accounting changed")
	}
	if len(store.memoryShadow.jobs) != 0 {
		t.Fatal("failed change was enqueued")
	}
	stockFailure = nil
	_, err = run(func(q *Queries) any {
		store.change(q, actor, edited, ChangeOptions{})
		q.Check(errors.New("fixture rollback"))
		return nil
	})
	if err == nil || len(store.memoryShadow.jobs) != 0 || store.memoryShadow.rolledBack.Load() != 1 {
		t.Fatal("rollback was enqueued or not recorded")
	}
	accepted, err := save(edited, ChangeOptions{})
	if err != nil {
		t.Fatal(err)
	}
	if len(store.memoryShadow.jobs) != 1 {
		t.Fatal("missing committed observation")
	}
	episode := <-store.memoryShadow.jobs
	if episode.key != Hash([]any{"memory_shadow_v1", project, actor, edited["id"]}) || !reflect.DeepEqual(episode.authoritative, []string{"accept_incoming"}) || len(episode.hunks) != 1 {
		t.Fatal("committed observation was not linked to its authoritative decision")
	}
	for _, s := range []string{project, actor, id, "Private fixture title", "fixture.md"} {
		if strings.Contains(Canonical(episode.hunks), s) {
			t.Fatal("metadata reached captured content")
		}
	}
	resolutions := array(field(field(accepted, "event"), "memoryResolutions"))
	if len(resolutions) != 1 || field(resolutions[0], "choice") != "accept_incoming" {
		t.Fatal("authoritative decision changed")
	}
	if field(array(field(field(field(accepted, "event"), "resource"), "files"))[0], "hash") != bytesHash([]byte("After\n")) {
		t.Fatal("authoritative bytes changed")
	}
	before := stockCalls
	retry, err := save(edited, ChangeOptions{})
	if err != nil || Canonical(retry) != Canonical(accepted) || stockCalls != before || len(store.memoryShadow.jobs) != 0 {
		t.Fatal("replayed upload changed or invoked inference again")
	}
}
