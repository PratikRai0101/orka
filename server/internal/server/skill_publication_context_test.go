package server

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"slices"
	"testing"
)

func TestSkillPublicationWithPreviouslyDerivedContext(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL for PostgreSQL-backed skill publication")
	}
	store, err := Open(t.Context(), dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	run := func(fn func(*Queries) any) any {
		t.Helper()
		result, err := store.transaction(t.Context(), fn)
		if err != nil {
			t.Fatal(err)
		}
		return result
	}
	owner, member, device := newID(), newID(), newID()
	var project string
	run(func(q *Queries) any {
		project, _ = store.createProject(q, owner, "Skill publication fixture", true, nil, nil, false)
		q.Exec("insert into orka.members values($1,$2,'member')", project, member)
		store.device(q, owner, device, "Fixture Mac", nil)
		return nil
	})
	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(_ context.Context, bearer string) (string, error) { return bearer, nil }
	request := func(user, path string, body Object, status int) Object {
		t.Helper()
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, path, bytes.NewReader(jsonBytes(body)))
		req.Header.Set("Authorization", "Bearer "+user)
		req.Header.Set("X-Orka-Governance", "1")
		res := httptest.NewRecorder()
		api.ServeHTTP(res, req)
		if res.Code != status {
			t.Fatalf("%s status %d, want %d: %s", path, res.Code, status, res.Body.String())
		}
		decoded, err := decode(res.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(decoded)
	}
	file := func(path, content string, executable bool) any {
		t.Helper()
		return run(func(q *Queries) any {
			hash := store.putBlob(q, project, []byte(content))
			q.Exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3) on conflict do nothing", project, hash, len(content))
			q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", project, hash, owner)
			return Object{"path": path, "hash": hash, "size": len(content), "executable": executable}
		})
	}
	change := func(resource Object, base int64) Object {
		return Object{"version": 2, "projectId": project, "id": newID(), "deviceId": device, "baseRevision": base, "resource": resource}
	}
	accepted := func(id string) Object {
		t.Helper()
		return object(run(func(q *Queries) any { return store.resource(q, project, id) }))
	}
	const selectedPath = "/v2/sharing/selected"
	const pushPath = "/v2/sync/push"
	publish := func(change Object) Object {
		t.Helper()
		receipt := request(owner, selectedPath, change, 200)
		if receipt["status"] != "published" {
			t.Fatalf("expected publication, got %v", receipt)
		}
		return receipt
	}
	skill, derived, leaf := newID(), newID(), newID()
	skillInput := Object{"resourceId": skill, "kind": "skill", "source": "shared", "logicalPath": "fixture-skill",
		"title": "Fixture skill", "deleted": false, "files": []any{file("SKILL.md", "# Original instructions", false)}}
	plan := func(id string, refs ...string) Object {
		input := Object{"resourceId": id, "kind": "plan", "source": "codex", "logicalPath": "codex/" + id + ".md",
			"title": "Fixture plan", "deleted": false, "files": []any{file("content.md", "Fixture plan\n", false)}}
		if len(refs) > 0 {
			input["contextSources"] = refs
		}
		return input
	}
	request(owner, selectedPath, change(merge(skillInput, Object{"contextSources": []string{skill}}), 0), 400)
	publish(change(skillInput, 0))
	base := number(accepted(skill)["revision"])
	leafInput := plan(leaf)
	request(owner, pushPath, change(leafInput, 0), 200)
	derivedInput := plan(derived, skill, leaf)
	request(owner, pushPath, change(derivedInput, 0), 200)
	badPlan := merge(leafInput, Object{"contextSources": []string{derived}})
	request(owner, pushPath, change(badPlan, number(accepted(leaf)["revision"])), 400)

	updatedFiles := []any{file("SKILL.md", "# Updated instructions\n", false), file("scripts/check.sh", "#!/bin/sh\n", true)}
	update := merge(skillInput, Object{"contextSources": []string{skill, derived}, "files": updatedFiles})
	publication := change(update, base)
	first := publish(publication)
	if again := publish(publication); !bytes.Equal(jsonBytes(first), jsonBytes(again)) {
		t.Fatal("retry changed the publication receipt")
	}
	current := accepted(skill)
	if !slices.Equal(stringsOf(current["contextSources"]), []string{derived}) ||
		!bytes.Equal(jsonBytes(current["files"]), jsonBytes(updatedFiles)) || number(current["revision"]) <= base {
		t.Fatalf("updated skill lost its manifest or retained a self-reference: %v", current)
	}
	request(owner, selectedPath, change(update, base), 409)
	readable := func(want bool, ids ...string) {
		t.Helper()
		run(func(q *Queries) any {
			q.pullPermissions = &pullPermissions{user: member, project: project, resources: map[string]Object{},
				resourceRules: map[string]Object{}, memberRules: map[string]Object{}, decisions: map[accessInput]Object{}}
			for _, id := range ids {
				if store.canRead(q, member, project, id) != want {
					t.Errorf("member read access for %s: want %v", id, want)
				}
			}
			return nil
		})
	}
	readable(true, derived, skill)
	request(owner, pushPath, change(derivedInput, number(accepted(derived)["revision"])), 200)
	run(func(q *Queries) any {
		store.setRule(q, project, leaf, member, Object{"mode": "hidden", "canShare": false})
		return nil
	})
	readable(false, skill, derived, leaf)
	stricter := newID()
	stricterInput := plan(stricter)
	request(owner, pushPath, change(stricterInput, 0), 200)
	run(func(q *Queries) any {
		q.Exec("delete from orka.resource_access where project_id=$1 and resource_id=$2 and user_id=$3", project, leaf, member)
		store.setRule(q, project, stricter, member, Object{"mode": "hidden", "canShare": false})
		return nil
	})
	readable(true, skill, derived, leaf)
	restricted := merge(update, Object{"contextSources": []string{derived, stricter}})
	request(owner, selectedPath, change(restricted, number(current["revision"])), 403)
	readable(true, skill, derived)
}
