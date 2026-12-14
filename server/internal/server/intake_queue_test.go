package server

import (
	"fmt"
	"net/http"
	"strings"
	"testing"
)

const queuePush = "/v2/sync/push?intake=2"

func (f *cliFixture) processQueuedIntake(want bool) {
	f.t.Helper()
	if worked, err := f.store.processIntake(f.t.Context()); err != nil || worked != want {
		f.t.Fatalf("process intake = %v, %v, want work=%v", worked, err, want)
	}
}

func TestIntakeQueueDurabilityAndDelivery(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) {
			f := newCLIFixture(t, mode)
			device := f.desktop(f.alice, "Studio")
			resource := newID()
			change := f.memory(f.alice, f.project, device, resource, "Original", 0)
			other := f.memory(f.alice, f.otherProject, device, newID(), "Independent", 0)
			other["id"] = change["id"]
			if got := f.call(http.MethodGet, "/v2/instance", "", nil, 200); number(got[intakeQueueCapability]) != 1 {
				t.Fatalf("missing queue capability: %v", got)
			}
			queued := f.call(http.MethodPost, queuePush, f.alice, change, http.StatusAccepted)
			expectSummary(t, "queued", queued, intakeQueued, nil)
			if _, err := ValidateContract("intakeQueueSummary", queued); err != nil {
				t.Fatalf("queued summary violates contract: %v", err)
			}
			if retry := f.call(http.MethodPost, queuePush, f.alice, change, http.StatusAccepted); retry["id"] != queued["id"] {
				t.Fatalf("admission retry changed the receipt ID: %v", retry)
			}
			if conflict := f.call(http.MethodPost, queuePush, f.alice, merge(change, Object{"baseRevision": 1}), 409); conflict["error"] != "Retry ID reused with different content" {
				t.Fatalf("changed input reused a queued request: %v", conflict)
			}
			if direct := f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, change, 409); direct["code"] != "upload_queued" {
				t.Fatalf("an immediate replay bypassed the queue: %v", direct)
			}
			otherReceipt := f.call(http.MethodPost, queuePush, f.alice, other, http.StatusAccepted)
			if otherReceipt["id"] == queued["id"] {
				t.Fatal("the same request ID collided across projects")
			}
			query := "ids=" + text(queued["id"])
			pending := f.call(http.MethodGet, syncReceiptsPath+"?"+query+"&intake=2", f.alice, nil, 200)
			if _, err := ValidateContract("intakeQueueReceiptsResponse", pending); err != nil {
				t.Fatalf("pending receipts violate the queue contract: %v", err)
			}
			if got := array(pending["receipts"]); len(got) != 1 || field(got[0], "outcome") != intakeQueued {
				t.Fatalf("expected a pending receipt, got %v", got)
			}
			if got := f.receipts(f.alice, query, 200); len(got) != 0 {
				t.Fatalf("old receipt client received a new outcome: %v", got)
			}
			if got := f.receipts(f.bob, query+"&intake=2", 200); len(got) != 0 {
				t.Fatalf("another account could see the queued receipt: %v", got)
			}
			if got := f.count("select count(*) from orka.resources where project_id=$1 and id=$2", f.project, resource); got != 0 {
				t.Fatal("acceptance leaked an unpublished resource")
			}

			// Process the data persisted by the HTTP handler through another Store.
			worker := &Store{Pool: f.store.Pool, Blobs: f.store.Blobs, Resolver: f.store.Resolver}
			if worked, err := worker.processIntake(t.Context()); err != nil || !worked {
				t.Fatalf("restarted worker could not recover the upload: %v, %v", worked, err)
			}
			f.processQueuedIntake(true)
			f.processQueuedIntake(false)
			if decided := f.call(http.MethodPost, queuePush, f.alice, change, 200); decided["outcome"] != intakeKept || decided["id"] != queued["id"] {
				t.Fatalf("completion retry lost the receipt: %v", decided)
			}
			if replay := f.call(http.MethodPost, "/v2/sync/push?intake=1", f.alice, change, 200); replay["id"] != queued["id"] || eventRevision(replay) != 1 {
				t.Fatalf("the original request could not recover its immutable event: %v", replay)
			}
			if row := f.row("select input, next_attempt_at, result_revision, attempts from orka.intake where id=$1", queued["id"]); row["input"] != nil || row["next_attempt_at"] != nil || number(row["result_revision"]) != 1 || number(row["attempts"]) != 1 {
				t.Fatalf("queued state was not atomically finalized: %v", row)
			}
			beat := Object{"deviceId": device, "projects": []any{}}
			delivered := array(f.call(http.MethodPost, syncHeartbeatPath+"?intake=1", f.alice, beat, 200)["receipts"])
			if len(delivered) != 2 || field(delivered[0], "outcome") != intakeKept || field(delivered[1], "outcome") != intakeKept {
				t.Fatalf("heartbeat missed the completed decisions: %v", delivered)
			}
			beat["receiptAcks"] = []any{field(delivered[0], "ackToken"), field(delivered[1], "ackToken")}
			if afterAck := f.call(http.MethodPost, syncHeartbeatPath+"?intake=1", f.alice, beat, 200); len(array(afterAck["receipts"])) != 0 {
				t.Fatalf("acknowledged queued receipts repeated: %v", afterAck)
			}
		})
	}
}

func TestIntakeQueueRevalidatesProjectAccess(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	resource := newID()
	change := f.memory(f.alice, f.otherProject, device, resource, "Previously permitted", 0)
	queued := f.call(http.MethodPost, queuePush, f.alice, change, http.StatusAccepted)
	f.exec("delete from orka.members where project_id=$1 and user_id=$2", f.otherProject, f.alice)
	f.processQueuedIntake(true)
	got := f.receipts(f.alice, "ids="+text(queued["id"]), 200)
	if len(got) != 1 || field(got[0], "outcome") != intakeRejected || field(got[0], "reason") != string(deniedNotMember) {
		t.Fatalf("worker accepted an upload after membership vanished: %v", got)
	}
	if n := f.count("select count(*) from orka.resources where project_id=$1 and id=$2", f.otherProject, resource); n != 0 {
		t.Fatal("worker published after membership vanished")
	}
}

func TestIntakeQueueSkipsLockedProjectAndRetainsReferencedSessionBlob(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.teamCompactSessions = true
	device := f.desktop(f.alice, "Studio")
	resource, request := newID(), newID()
	staged := f.call(http.MethodPost, teamSessionBlobsPath, f.alice, Object{"projectId": f.project, "resourceId": resource, "requestId": request,
		"deviceId": device, "title": "Session", "content": Object{"format": cloudTranscriptFormat, "provider": "codex",
			"turns": []Object{{"role": "user", "text": "Start"}, {"role": "assistant", "text": "Done"}}}}, 200)
	queuedSession := f.call(http.MethodPost, queuePush, f.alice, Object{"version": 2, "id": request, "projectId": f.project, "deviceId": device, "baseRevision": 0,
		"resource": Object{"resourceId": resource, "kind": "session", "source": "codex", "logicalPath": "codex/" + resource,
			"title": "Session", "sessionFormat": cloudTranscriptFormat, "files": []any{staged["file"]}, "deleted": false}}, http.StatusAccepted)
	independent := f.memory(f.alice, f.otherProject, device, newID(), "Independent", 0)
	other := f.call(http.MethodPost, queuePush, f.alice, independent, http.StatusAccepted)

	// A published session remains eligible for cleanup when no live manifest
	// refers to its blob. A queued session must keep its staged bytes.
	hash := field(staged["file"], "hash")
	f.exec("update orka.blobs set created_at=now()-interval '2 days' where project_id=$1 and hash=$2", f.project, hash)
	if n := f.count("select count(*) from ("+sessionRetentionCandidates+") expired where hash=$2", f.project, hash); n != 0 {
		t.Fatal("retention can remove a blob referenced by queued work")
	}

	tx, err := f.store.Pool.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback(t.Context())
	if _, err := tx.Exec(t.Context(), "select id from orka.projects where id=$1 for update", f.project); err != nil {
		t.Fatal(err)
	}
	f.processQueuedIntake(true)
	f.processQueuedIntake(false)
	if row := f.row("select status from orka.intake where id=$1", other["id"]); row["status"] != intakeKept {
		t.Fatalf("a locked project blocked an unrelated queue: %v", row)
	}
	if err := tx.Commit(t.Context()); err != nil {
		t.Fatal(err)
	}
	if worked, err := f.store.processIntake(teamCompactSessionContext(t.Context())); err != nil || !worked {
		t.Fatalf("could not process staged session: %v, %v", worked, err)
	}
	if row := f.row("select status from orka.intake where id=$1", queuedSession["id"]); row["status"] != intakeKept {
		t.Fatalf("worker did not honor the current compact session capability: %v", row)
	}
}

func TestIntakeQueueRefusesCredentialBeforePersistingManifest(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	change := f.memory(f.alice, f.project, device, newID(), "Safe content", 0)
	secret := "ghp_" + strings.Repeat("A", 36)
	object(change["resource"])["title"] = secret
	if refused := f.call(http.MethodPost, queuePush, f.alice, change, 422); refused["code"] != credentialDetected || strings.Contains(string(jsonBytes(refused)), secret) {
		t.Fatalf("queue admission gave an unexpected credential refusal: %v", refused)
	}
	row := f.row("select input,status,protocol,secret_kind from orka.intake where project_id=$1 and request_id=$2 and author=$3", f.project, change["id"], f.alice)
	if row["input"] != nil || row["protocol"] != nil || row["status"] != intakeRejected || row["secret_kind"] != "github_token" {
		t.Fatalf("refused credential was not reduced to a receipt: %v", row)
	}
}

func TestIntakeQueueRetryDoesNotReorderOrBlockAnotherProject(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	resource := newID()
	first := f.memory(f.alice, f.project, device, resource, "First", 0)
	second := f.memory(f.alice, f.project, device, newID(), "Second", 0)
	independent := f.memory(f.alice, f.otherProject, device, newID(), "Independent", 0)
	a := f.call(http.MethodPost, queuePush, f.alice, first, http.StatusAccepted)
	b := f.call(http.MethodPost, queuePush, f.alice, second, http.StatusAccepted)
	c := f.call(http.MethodPost, queuePush, f.alice, independent, http.StatusAccepted)

	// Fail during publication after the request has been admitted. Other
	// fixture projects are unaffected by this project-specific fault.
	f.exec(fmt.Sprintf(`create or replace function orka.test_intake_retry() returns trigger language plpgsql as $$
	begin
		if new.project_id='%s' then raise exception 'temporary test failure' using errcode='serialization_failure'; end if;
		return new;
	end;
	$$`, f.project))
	defer f.exec("drop function if exists orka.test_intake_retry() cascade")
	f.exec("create trigger test_intake_retry after insert on orka.events for each row execute function orka.test_intake_retry()")
	// Ensure admission order is explicit even on systems with low-clock resolution.
	f.exec("update orka.intake set next_attempt_at=now()-interval '10 seconds' where id=$1", a["id"])
	f.processQueuedIntake(true)
	if row := f.row("select attempts,status,input from orka.intake where id=$1", a["id"]); number(row["attempts"]) != 1 || row["status"] != intakeQueued || row["input"] == nil {
		t.Fatalf("transient failure did not retain the queued work: %v", row)
	}
	if n := f.count("select count(*) from orka.resources where project_id=$1 and id=$2", f.project, resource); n != 0 {
		t.Fatal("failed attempt left a partial publication")
	}
	f.processQueuedIntake(true)
	f.processQueuedIntake(false)
	if row := f.row("select status from orka.intake where id=$1", c["id"]); row["status"] != intakeKept {
		t.Fatalf("one project's retry blocked another: %v", row)
	}
	if row := f.row("select status from orka.intake where id=$1", b["id"]); row["status"] != intakeQueued {
		t.Fatalf("later work passed the retrying upload: %v", row)
	}

	f.exec("update orka.intake set attempts=$2,next_attempt_at=now()-interval '1 second' where id=$1", a["id"], intakeQueueAttempts-1)
	f.processQueuedIntake(true)
	final := f.call(http.MethodPost, queuePush, f.alice, first, 200)
	if final["id"] != a["id"] || final["outcome"] != intakeRejected || final["reason"] != "intake_retries_exhausted" {
		t.Fatalf("retry exhaustion changed or lost its receipt: %v", final)
	}
	f.exec("drop trigger test_intake_retry on orka.events")
	f.processQueuedIntake(true)
	f.processQueuedIntake(false)
	if row := f.row("select status from orka.intake where id=$1", b["id"]); row["status"] != intakeKept {
		t.Fatalf("exhausted work prevented the next upload: %v", row)
	}
}
