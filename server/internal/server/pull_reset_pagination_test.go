package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"strconv"
	"testing"
)

func TestParseResetPageCursor(t *testing.T) {
	validID := "12345678-1234-4123-8123-123456789012"
	got, ok := parseResetPageCursor("42:" + validID)
	if !ok || got.revision != 42 || got.id != validID {
		t.Fatalf("valid cursor parsed as (%+v, %v)", got, ok)
	}
	if roundtrip := got.String(); roundtrip != "42:"+validID {
		t.Fatalf("String() = %q, want %q", roundtrip, "42:"+validID)
	}

	for _, bad := range []string{
		"",
		"not-a-cursor",
		"42",
		"42:not-a-uuid",
		"-1:" + validID,
		"9007199254740992:" + validID,
		"abc:" + validID,
		"42:" + validID + ":extra",
	} {
		if parsed, ok := parseResetPageCursor(bad); ok {
			t.Fatalf("expected invalid cursor %q to be rejected, got %+v", bad, parsed)
		}
	}
}

func TestGovernedResetPullPaginatesResources(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed reset pagination test")
	}
	ctx := context.Background()
	store, err := Open(ctx, dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(ctx, false); err != nil {
		t.Fatal(err)
	}

	user := newID()
	var project string
	var firstResourceID, lastResourceID string
	if _, err := store.transaction(ctx, func(q *Queries) any {
		project, _ = store.createProject(q, user, "Reset Pagination Test", true, nil, nil, false)
		for revision := int64(1); revision <= 250; revision++ {
			id := newID()
			if revision == 1 {
				firstResourceID = id
			}
			if revision == 250 {
				lastResourceID = id
			}
			resource := Object{
				"resourceId":  id,
				"projectId":   project,
				"revision":    revision,
				"kind":        "memory",
				"source":      "shared",
				"logicalPath": "knowledge/reset-" + id + ".md",
				"title":       "Reset pagination resource",
				"files":       []any{},
				"deleted":     false,
				"owner":       user,
			}
			q.Exec("insert into orka.resources values($1,$2,$3,$4)", project, id, revision, string(jsonBytes(resource)))
		}
		for _, resourceID := range []string{firstResourceID, lastResourceID} {
			conflictID := newID()
			conflict := Object{
				"id":         conflictID,
				"resourceId": resourceID,
				"author":     user,
				"revision":   250,
			}
			q.Exec("insert into orka.conflicts(id,project_id,resource_id,payload,resolved) values($1,$2,$3,$4,false)", conflictID, project, resourceID, string(jsonBytes(conflict)))
		}
		q.Exec("update orka.projects set revision=250 where id=$1", project)
		return nil
	}); err != nil {
		t.Fatal(err)
	}

	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(context.Context, string) (string, error) { return user, nil }
	request := func(policyRevision int64, resetCursor string, paginate bool) *httptest.ResponseRecorder {
		path := "/v2/sync/pull?projectId=" + project + "&cursor=0&governance=1&policyRevision=" + strconv.FormatInt(policyRevision, 10)
		if paginate {
			path += "&resetPage=1"
		}
		if resetCursor != "" {
			path += "&resetCursor=" + resetCursor
		}
		req := httptest.NewRequest(http.MethodGet, path, nil)
		req.Header.Set("Authorization", "Bearer test-token")
		req.Header.Set("X-Orka-Governance", "1")
		res := httptest.NewRecorder()
		api.ServeHTTP(res, req)
		return res
	}
	pull := func(policyRevision int64, resetCursor string, paginate bool) Object {
		res := request(policyRevision, resetCursor, paginate)
		if res.Code != http.StatusOK {
			t.Fatalf("GET /v2/sync/pull failed: %d %s", res.Code, res.Body.String())
		}
		body, err := decode(res.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(body)
	}

	if invalid := request(0, "not-a-cursor", true); invalid.Code != http.StatusBadRequest {
		t.Fatalf("invalid resetCursor returned %d; expected 400", invalid.Code)
	}

	legacy := pull(0, "", false)
	if len(array(legacy["events"])) != 250 || legacy["hasMore"] != false || legacy["resetCursor"] != nil {
		t.Fatalf("legacy reset should return full snapshot: events=%d hasMore=%v resetCursor=%v", len(array(legacy["events"])), legacy["hasMore"], legacy["resetCursor"])
	}

	first := pull(0, "", true)
	firstEvents := array(first["events"])
	if len(firstEvents) != 200 {
		t.Fatalf("first reset page returned %d resources; expected 200", len(firstEvents))
	}
	if first["reset"] != true || first["hasMore"] != true {
		t.Fatal("first reset page did not report reset pagination with more resources")
	}
	resetCursor := text(first["resetCursor"])
	if _, ok := parseResetPageCursor(resetCursor); !ok {
		t.Fatalf("invalid reset cursor %q", resetCursor)
	}

	second := pull(1, resetCursor, true)
	secondEvents := array(second["events"])
	if len(secondEvents) != 50 {
		t.Fatalf("final reset page returned %d resources; expected 50", len(secondEvents))
	}
	if second["reset"] != true || second["hasMore"] != false || second["resetCursor"] != nil {
		t.Fatalf("final reset page returned unexpected pagination state: hasMore=%v resetCursor=%v", second["hasMore"], second["resetCursor"])
	}
	if number(second["cursor"]) != 250 {
		t.Fatalf("final reset page cursor = %d; expected 250", number(second["cursor"]))
	}

	seen := map[string]bool{}
	conflictsSeen := 0
	for _, raw := range append(firstEvents, secondEvents...) {
		ev := object(raw)
		id := text(object(ev["resource"])["resourceId"])
		if id == "" || seen[id] {
			t.Fatalf("reset pages returned duplicate or invalid resource %q", id)
		}
		seen[id] = true
		if id == firstResourceID || id == lastResourceID {
			if len(array(ev["conflicts"])) != 1 {
				t.Fatalf("resource %q returned %d conflicts; expected 1", id, len(array(ev["conflicts"])))
			}
			conflictsSeen++
		}
	}
	if len(seen) != 250 {
		t.Fatalf("reset pages returned %d unique resources; expected 250", len(seen))
	}
	if conflictsSeen != 2 {
		t.Fatalf("saw %d conflicted resources across reset pages; expected 2", conflictsSeen)
	}
}
