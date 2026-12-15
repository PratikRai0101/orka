package server

import (
	"context"
	"errors"
	"io/fs"
	"net/http"
	"reflect"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5/pgconn"
)

func TestSharedResourceRetention(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) {
			f := newCLIFixture(t, mode)
			f.store.Resolver = memoryResolverFunc(func(_ context.Context, state Object) ([]Object, error) {
				answers := []Object{}
				for range array(state["conflicts"]) {
					answers = append(answers, memoryAnswer("accept_incoming"))
				}
				return answers, nil
			})
			const pushPath = "/v2/sync/push"
			admin, reader, outsider := newID(), newID(), newID()
			f.exec("insert into orka.members values($1,$2,'member'),($1,$3,'admin'),($1,$4,'member')", f.project, f.bob, admin, reader)
			f.exec("insert into orka.devices(id,owner,name) values($1,$1,'Fixture'),($2,$2,'Fixture'),($3,$3,'Fixture')", f.alice, f.bob, reader)
			f.api.Authenticate = func(_ context.Context, token string) (string, error) {
				return token, nil // The fixture only supplies its disposable accounts.
			}
			access, _ := f.connect(f.alice, []string{"context", "sessions", "skills"}, []string{f.project}, false, false)
			list := func(user string, status int) []any {
				return array(f.call(http.MethodGet, deletedResourcesPath+"?projectId="+f.project, user, nil, status)["items"])
			}
			publish := func(resource Object, author string, base int64) (Object, Object) {
				t.Helper()
				change := Object{"version": 2, "id": newID(), "projectId": f.project, "deviceId": author, "baseRevision": base, "resource": resource}
				return change, f.call(http.MethodPost, pushPath, author, change, 200)
			}
			upload := func(author, content, path string) Object {
				t.Helper()
				hash := bytesHash([]byte(content))
				response := f.request(http.MethodPut, "/v2/blobs/"+f.project+"/"+hash, map[string]string{"Authorization": "Bearer " + author}, content)
				if response.Code != 200 {
					t.Fatalf("upload -> %d: %s", response.Code, response.Body)
				}
				return Object{"hash": hash, "size": len(content), "path": path, "executable": false}
			}
			memory := func(id, title string, file Object) Object {
				return Object{"kind": "memory", "source": "shared", "logicalPath": "knowledge/" + id + ".md", "resourceId": id,
					"title": title, "files": []any{file}, "deleted": false,
					"memory": Object{"topic": title, "scope": "", "provider": "manual", "supersedes": []any{}}}
			}
			blobStatus := func(file Object, user string, status int) {
				t.Helper()
				response := f.request(http.MethodGet, "/v2/blobs/"+f.project+"/"+text(file["hash"]), map[string]string{"Authorization": "Bearer " + user}, "")
				if response.Code != status {
					t.Fatalf("blob GET -> %d, want %d", response.Code, status)
				}
			}
			uniqueTitle := "Fixture retention alpha " + newID()
			id := newID()
			oldFile := upload(f.bob, "Earlier unique version "+id, "content.md")
			sharedFile := upload(f.bob, uniqueTitle, "content.md")
			originalChange, original := publish(memory(id, uniqueTitle, oldFile), f.bob, 0)
			_, latest := publish(memory(id, uniqueTitle, sharedFile), f.bob, receiptRevision(original))
			deletion := merge(memory(id, uniqueTitle, sharedFile), Object{"files": []any{}, "deleted": true})
			change, deleted := publish(deletion, f.alice, receiptRevision(latest))
			if replay := f.call(http.MethodPost, pushPath, f.alice, change, 200); !reflect.DeepEqual(replay, deleted) {
				t.Fatalf("delete retry changed the ACK: %v vs %v", replay, deleted)
			}
			priorRetry := f.call(http.MethodPost, pushPath, f.bob, originalChange, 200)
			if field(priorRetry["event"], "revision") != field(original["event"], "revision") ||
				!flag(field(field(priorRetry["event"], "resource"), "deleted")) {
				t.Fatalf("original write retry should acknowledge its revision with the current tombstone: %v", priorRetry)
			}
			if f.count(`select count(*) from orka.deleted_resources where project_id=$1 and resource_id=$2
				and purge_after-deleted_at=interval '30 days'`, f.project, id) != 1 {
				t.Fatal("deletion did not record the default retention window")
			}
			for _, user := range []string{f.bob, f.alice, admin} {
				if items := list(user, 200); len(items) != 1 || field(items[0], "resourceId") != id || field(items[0], "title") != uniqueTitle {
					t.Fatalf("authorized list = %v", items)
				}
			}
			if items := list(reader, 200); len(items) != 0 {
				t.Fatalf("unauthorized list disclosed an item: %v", items)
			}
			list(outsider, 403)
			args := Object{"projectId": f.project, "resourceId": id}
			if _, _, failed := f.tool(access, "fetch_resource", args); !failed {
				t.Fatal("Hosted MCP could fetch the deleted item")
			}
			if answer, message, failed := f.tool(access, "search_resources", Object{"projectId": f.project, "query": uniqueTitle}); failed || len(array(answer["items"])) != 0 {
				t.Fatalf("Hosted MCP search showed deleted content: %v %s", answer, message)
			}
			blobStatus(oldFile, f.bob, 404)
			blobStatus(sharedFile, f.alice, 404)
			pull := f.call(http.MethodGet, "/v2/sync/pull?governance=1&projectId="+f.project, reader, nil, 200)
			events := array(pull["events"])
			if len(events) != 1 || !flag(field(field(events[0], "resource"), "deleted")) || len(array(field(field(events[0], "resource"), "files"))) != 0 {
				t.Fatalf("sync should only deliver the deletion marker: %v", events)
			}
			restore := merge(args, Object{"expectedRevision": receiptRevision(deleted)})
			f.call(http.MethodPost, restoreResourcePath, reader, restore, 404)
			f.call(http.MethodPost, restoreResourcePath, outsider, restore, 403)
			f.call(http.MethodPost, pushPath, reader, merge(change, Object{"id": newID(), "deviceId": reader, "baseRevision": receiptRevision(deleted), "resource": memory(id, uniqueTitle, sharedFile)}), 409)
			f.call(http.MethodPost, pushPath, f.bob, merge(change, Object{"id": newID(), "deviceId": f.bob, "baseRevision": receiptRevision(latest), "resource": memory(id, uniqueTitle, sharedFile)}), 409)
			restored := f.call(http.MethodPost, restoreResourcePath, f.bob, restore, 200)
			blobStatus(sharedFile, reader, 200)
			if answer, message, failed := f.tool(access, "fetch_resource", args); failed || !strings.Contains(string(jsonBytes(answer)), uniqueTitle) {
				t.Fatalf("restore did not return intact content to Hosted MCP: %v %s", answer, message)
			}
			_, deleted = publish(deletion, f.alice, number(restored["revision"]))
			f.call(http.MethodPost, restoreResourcePath, admin, merge(args, Object{"expectedRevision": receiptRevision(deleted)}), 200)
			_, copyReceipt := publish(memory(newID(), "Independent same bytes", sharedFile), f.bob, 0)
			if receiptRevision(copyReceipt) <= receiptRevision(deleted) {
				t.Fatal("project revision did not advance")
			}
			current := f.count("select revision from orka.resources where project_id=$1 and id=$2", f.project, id)
			_, deleted = publish(deletion, f.alice, int64(current))
			restore = merge(args, Object{"expectedRevision": receiptRevision(deleted)})
			f.exec("update orka.deleted_resources set purge_after=now()-interval '1 second' where project_id=$1 and resource_id=$2", f.project, id)
			if items := list(admin, 200); len(items) != 0 {
				t.Fatalf("expired items are not restorable: %v", items)
			}
			f.call(http.MethodPost, restoreResourcePath, admin, restore, 404)
			if count, err := f.store.purgeExpiredResources(t.Context()); err != nil || count != 1 {
				t.Fatalf("scheduled purge: %d %v", count, err)
			}
			if _, err := f.store.Blobs.Read(f.project, text(oldFile["hash"])); !errors.Is(err, fs.ErrNotExist) {
				t.Fatalf("purge did not unlink a unique historical file: %v", err)
			}
			blobStatus(sharedFile, reader, 200)
			if f.count("select count(*) from orka.snapshots where project_id=$1 and resource_id=$2", f.project, id) != 0 ||
				f.count("select count(*) from orka.events where project_id=$1 and strpos(payload::text,$2)>0", f.project, uniqueTitle) != 0 {
				t.Fatal("purge left historical resource data")
			}
			if f.count("select count(*) from orka.management_logs where project_id=$1 and payload->>'resourceId'=$2 and payload->>'action'='resource.restored'", f.project, id) != 2 ||
				f.count("select count(*) from orka.management_logs where project_id=$1 and payload->>'resourceId'=$2 and payload->>'actorType'='system'", f.project, id) != 1 {
				t.Fatal("missing restoration or purge audit events")
			}
			immediateID := newID()
			immediateFile := upload(f.alice, "permanent fixture "+immediateID, "content.md")
			_, published := publish(memory(immediateID, "Permanent fixture", immediateFile), f.alice, 0)
			permanent := Object{"projectId": f.project, "resourceId": immediateID, "expectedRevision": receiptRevision(published)}
			f.call(http.MethodPost, eraseResourcePath, reader, permanent, 404)
			f.call(http.MethodPost, eraseResourcePath, f.alice, permanent, 200)
			f.call(http.MethodPost, eraseResourcePath, f.alice, permanent, 200)
			blobStatus(immediateFile, f.alice, 404)
			if _, err := f.store.Blobs.Read(f.project, text(immediateFile["hash"])); !errors.Is(err, fs.ErrNotExist) {
				t.Fatalf("permanent deletion did not unlink the unique file: %v", err)
			}
			if items := list(f.alice, 200); len(items) != 0 {
				t.Fatalf("permanent deletion entered the recoverable list: %v", items)
			}
			planID := newID()
			firstPlanFile := upload(f.alice, "Plan in an earlier UUID spelling "+planID, "content.md")
			planFile := upload(f.alice, "Current plan "+planID, "content.md")
			plan := Object{"kind": "plan", "source": "codex", "logicalPath": "codex/" + planID + ".md",
				"resourceId": strings.ToUpper(planID), "title": "Plan", "files": []any{firstPlanFile}, "deleted": false}
			_, firstPlan := publish(plan, f.alice, 0)
			_, planUpdated := publish(merge(plan, Object{"resourceId": planID, "files": []any{planFile}}), f.alice, receiptRevision(firstPlan))
			f.call(http.MethodPost, eraseResourcePath, f.alice, Object{"projectId": f.project, "resourceId": planID,
				"expectedRevision": receiptRevision(planUpdated)}, 200)
			for _, file := range []Object{firstPlanFile, planFile} {
				if _, err := f.store.Blobs.Read(f.project, text(file["hash"])); !errors.Is(err, fs.ErrNotExist) {
					t.Fatalf("permanent deletion did not unlink a plan version under another UUID spelling: %v", err)
				}
			}

			sessionID := newID()
			sessionFile := upload(f.alice, `{"type":"session_meta","payload":{"id":"`+sessionID+`"}}`+"\n", "session.jsonl")
			session := Object{"kind": "session", "source": "codex", "logicalPath": "codex/" + sessionID,
				"resourceId": sessionID, "title": "Recoverable session", "files": []any{sessionFile}, "deleted": false}
			sessionChange, sessionCreated := publish(session, f.alice, 0)
			f.call(http.MethodPost, eraseResourcePath, admin, Object{"projectId": f.project, "resourceId": sessionID,
				"expectedRevision": receiptRevision(sessionCreated)}, 403)
			_, sessionDeleted := publish(merge(session, Object{"files": []any{}, "deleted": true}), f.alice, receiptRevision(sessionCreated))
			f.call(http.MethodPost, pushPath, f.alice, merge(sessionChange, Object{"id": newID(), "baseRevision": receiptRevision(sessionCreated)}), 409)
			f.call(http.MethodPost, "/v2/presence", f.alice, Object{"projectId": f.project, "deviceId": f.alice, "sessions": []any{sessionID}}, 200)
			if f.count("select count(*) from orka.presence where project_id=$1 and resource_id=$2", f.project, sessionID) != 0 {
				t.Fatal("a delayed heartbeat recreated a deleted session's presence")
			}
			f.exec("update orka.blobs set created_at=now()-interval '2 days' where project_id=$1 and hash=$2", f.project, sessionFile["hash"])
			// A pre-upgrade collector does not query the retention table. The
			// migration must still prevent it from removing this blob catalog row.
			_, err := f.store.Pool.Exec(t.Context(), "delete from orka.blobs where project_id=$1 and hash=$2", f.project, sessionFile["hash"])
			var databaseError *pgconn.PgError
			if !errors.As(err, &databaseError) || databaseError.Code != "23503" {
				t.Fatalf("retained blob was unprotected at the database boundary: %v", err)
			}
			if _, err := f.store.PruneSessionHistory(t.Context(), true); err != nil {
				t.Fatal(err)
			}
			blobStatus(sessionFile, f.alice, 404)
			f.call(http.MethodPost, restoreResourcePath, f.alice, Object{"projectId": f.project, "resourceId": sessionID,
				"expectedRevision": receiptRevision(sessionDeleted)}, 200)
			blobStatus(sessionFile, f.alice, 200)

			f.exec("update orka.projects set governed=true,policy_revision=1 where id=$1", f.project)
			skillID := newID()
			skillFile := upload(f.alice, "---\nname: fixture\ndescription: Example\n---\n", "SKILL.md")
			skill := Object{"kind": "skill", "source": "shared", "logicalPath": "fixture-" + skillID,
				"resourceId": skillID, "title": "Restricted skill", "files": []any{skillFile}, "deleted": false}
			_, skillCreated := publish(skill, f.alice, 0)
			f.exec("insert into orka.resource_access values($1,$2,$3,$4)", f.project, skillID, reader, Object{"mode": "hidden", "canShare": false})
			blobStatus(skillFile, reader, 404)
			_, skillDeleted := publish(merge(skill, Object{"files": []any{}, "deleted": true}), f.alice, receiptRevision(skillCreated))
			f.call(http.MethodPost, restoreResourcePath, admin, Object{"projectId": f.project, "resourceId": skillID,
				"expectedRevision": receiptRevision(skillDeleted)}, 200)
			blobStatus(skillFile, f.alice, 200)
			blobStatus(skillFile, reader, 404)
		})
	}
}

func receiptRevision(receipt Object) int64 {
	return number(field(field(receipt["event"], "resource"), "revision"))
}
