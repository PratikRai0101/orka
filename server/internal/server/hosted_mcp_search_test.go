package server

import (
	"fmt"
	"reflect"
	"slices"
	"testing"
)

func checkHostedContextRanking(t *testing.T, store *Store, project, owner string, call func(string, Object) Object) {
	t.Helper()
	write := func(id string, revision int, title, body string, metadata Object) {
		t.Helper()
		hash, err := store.Blobs.Put(project, []byte(body))
		if err != nil {
			t.Fatal(err)
		}
		// Two resources can share both their revision and their timestamp.
		payload := Object{"kind": "memory", "source": "shared", "resourceId": id, "projectId": project,
			"deleted": false, "owner": owner, "title": title, "logicalPath": "knowledge/" + id + ".md",
			"revision": revision, "updatedAt": "2026-12-06T10:00:00.000Z",
			"files": []Object{{"path": "content.md", "hash": hash, "size": len(body), "executable": false}}}
		if metadata != nil {
			payload["memory"] = metadata
		}
		if _, err := store.Pool.Exec(t.Context(), "insert into orka.resources values($1,$2,$3,$4) on conflict(project_id,id) do update set revision=excluded.revision,payload=excluded.payload", project, id, revision, payload); err != nil {
			t.Fatal(err)
		}
	}
	checkPage := func(tool string, args Object, cursor any) ([]string, any) {
		t.Helper()
		if cursor != nil {
			args = merge(args, Object{"cursor": cursor})
		}
		reply := call(tool, args)
		page := object(field(reply["result"], "structuredContent"))
		if page == nil || flag(field(reply["result"], "isError")) {
			t.Fatalf("%s failed with cursor %v: %v", tool, cursor, reply)
		}
		ids := []string{}
		for _, item := range array(page["items"]) {
			ids = append(ids, text(field(item, "id")))
		}
		next := page["nextCursor"]
		if next != nil && reflect.DeepEqual(next, cursor) {
			t.Fatalf("%s repeated cursor %v", tool, next)
		}
		return ids, next
	}
	rule, legacy, authored := newID(), newID(), newID()
	write(rule, 50, "Current worktree rule", "Preserve existing edits in a disposable checkout.", nil)
	write(legacy, 51, "2026-12-06T10-00-00-Test-legacy_policy.md", "Current worktree rule for legacy projects.", nil)
	authoredTitle := "2026-12-06T10-00-00-Test-worktree_policy.md"
	write(authored, 52, authoredTitle, "Current worktree rule approved by the owner.",
		Object{"topic": authoredTitle, "provider": "codex", "scope": "", "supersedes": []string{}})
	summaryBody := "thread_id: 00000000-0000-4000-8000-000000000001\nrollout_path: /synthetic/rollout-2026-12-06.jsonl\n\n" +
		"Historical worktree notes. The old procedure used a shared checkout. rolloutexclusive"
	summaries := []string{}
	for i := range 22 {
		id := newID()
		summaries = append(summaries, id)
		title := fmt.Sprintf("2026-12-06T10-00-00-Test-stale_worktree_%d.md", i)
		write(id, 54, title, summaryBody,
			Object{"topic": title, "provider": "codex", "scope": "", "supersedes": []string{}})
	}
	slices.Sort(summaries)
	slices.Reverse(summaries)
	for _, tool := range []string{"get_project_context", "search_resources"} {
		args := Object{"projectId": project, "query": "worktree"}
		curated, cursor := checkPage(tool, args, nil)
		if len(curated) != 3 || !slices.Contains(curated, rule) || !slices.Contains(curated, legacy) || !slices.Contains(curated, authored) || cursor == nil {
			t.Fatalf("%s should return the three curated rules ahead of stale notes: %v, %v", tool, curated, cursor)
		}

		// A legacy-filtered summary-only query can cross tiers in one page
		// when no curated match uses up the scan budget.
		args = Object{"projectId": project, "query": "rolloutexclusive"}
		if tool == "search_resources" {
			args["limit"] = 20
		}
		initial, continuation := checkPage(tool, args, nil)
		if !slices.Equal(initial, summaries[:20]) || continuation == nil {
			t.Fatalf("%s summary-only first page = %v, cursor = %v", tool, initial, continuation)
		}
		boundary := initial[len(initial)-1]
		// Reclassify the row that issued the cursor. The continuation must
		// keep its tier and its tie-breaker instead of looking the row up.
		write(boundary, 55, "Edited note", "This summary was replaced by an authored observation.", nil)
		tail, done := checkPage(tool, args, continuation)
		if !slices.Equal(tail, summaries[20:]) || done != nil {
			t.Fatalf("%s summary-only tail = %v, cursor = %v", tool, tail, done)
		}
		index := slices.Index(summaries, boundary)
		title := fmt.Sprintf("2026-12-06T10-00-00-Test-restored_worktree_%d.md", index)
		write(boundary, 54, title, summaryBody,
			Object{"topic": title, "provider": "codex", "scope": "", "supersedes": []string{}})
	}

	// A bounded scan may still return an empty page. Continue with its
	// opaque cursor and the same query, then terminate on a null cursor.
	for i := range 500 {
		write(newID(), 100+i, "Unrelated fixture", "Irrelevant project documentation.", nil)
	}
	for _, tool := range []string{"get_project_context", "search_resources"} {
		args := Object{"projectId": project, "query": "rolloutexclusive"}
		first, cursor := checkPage(tool, args, nil)
		if len(first) != 0 || cursor == nil {
			t.Fatalf("%s should have an empty first scan and a continuation, got %v, %v", tool, first, cursor)
		}
		found := []string{}
		for i := 0; cursor != nil; i++ {
			if i == 8 {
				t.Fatalf("%s failed to terminate: %v", tool, cursor)
			}
			ids, next := checkPage(tool, args, cursor)
			found = append(found, ids...)
			cursor = next
		}
		if !slices.Equal(found, summaries) {
			t.Fatalf("%s lost results across the empty page: %v", tool, found)
		}
	}
}
