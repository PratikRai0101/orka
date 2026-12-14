package server

import (
	"context"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"
)

func TestPullSucceedsEvenIfLastSyncUpdateFails(t *testing.T) {
	databaseURL := os.Getenv("TEST_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("TEST_DATABASE_URL is not set")
	}
	store, err := Open(t.Context(), databaseURL, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}

	owner := newID()
	var project, trigger string
	if _, err := store.transaction(t.Context(), func(q *Queries) any {
		project, _ = store.createProject(q, owner, "Last sync test", false, nil, nil, false)
		trigger = "test_last_sync_" + strings.ReplaceAll(project, "-", "")
		q.Exec(fmt.Sprintf(`create function orka.%s() returns trigger language plpgsql as $$
			begin raise exception 'test last_sync_at update failure'; end;
		$$`, trigger))
		q.Exec(fmt.Sprintf(`create trigger %[1]s before update of last_sync_at on orka.projects
			for each row when (new.id = '%[2]s'::uuid) execute function orka.%[1]s()`, trigger, project))
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	defer func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if _, err := store.transaction(ctx, func(q *Queries) any {
			q.Exec("drop trigger " + trigger + " on orka.projects")
			q.Exec("drop function orka." + trigger + "()")
			q.Exec("delete from orka.projects where id=$1", project)
			return nil
		}); err != nil {
			t.Errorf("clean up last sync test: %v", err)
		}
	}()

	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	r := httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/v2/sync/pull?projectId="+project, nil)
	r.Header.Set("Authorization", "Bearer "+owner)
	w := httptest.NewRecorder()
	api.ServeHTTP(w, r)
	if w.Code != http.StatusOK {
		t.Fatalf("pull returned %d, want %d: %s", w.Code, http.StatusOK, w.Body)
	}
	result, err := decode(w.Body.Bytes())
	if err != nil {
		t.Fatal(err)
	}
	if events, ok := object(result)["events"].([]any); !ok || len(events) != 0 {
		t.Fatalf("pull did not return an empty event list: %s", w.Body)
	}
}
