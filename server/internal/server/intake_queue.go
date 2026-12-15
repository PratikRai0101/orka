package server

import (
	"context"
	"errors"
	"log"
	"net/http"
	"time"

	"github.com/jackc/pgx/v5"
)

const (
	intakeQueueCapability = "intakeQueue"
	intakeQueueQuery      = "2"
	intakeQueueProtocol   = 2
	intakeQueued          = "queued"
	intakeQueueLimit      = 100
	intakeQueueAttempts   = 5
	intakeQueueBatch      = 20
)

// Enqueue a registered desktop's team push. Authorization is checked again
// when it runs, using the account and device IDs rather than a saved token.
func (s *Store) enqueueIntake(ctx context.Context, user string, change Object, edit memoryEditTime) (any, error) {
	return s.transaction(ctx, func(q *Queries) any {
		upload := changeUpload(change, true)
		q.One("select id from orka.projects where id=$1 for update", upload.project)
		s.member(q, user, upload.project)
		syncDevice(q, user, upload.device)
		input := Object{"change": change, "editedAtMs": edit.ms, "preferNewest": edit.preferNewest}
		prior := q.One(`select `+intakeSummary+`,request_hash,input from orka.intake
			where author=$1 and project_id=$2 and request_id=$3 and audience='team'`, user, upload.project, upload.id)
		if prior != nil {
			sameInput := prior["outcome"] != intakeQueued || Hash(prior["input"]) == Hash(input)
			if !q.Require(prior["request_hash"] == upload.hash && sameInput, http.StatusConflict, "Retry ID reused with different content") {
				return nil
			}
			return Object{"id": prior["id"], "outcome": prior["outcome"], "reason": prior["reason"]}
		}
		resource := object(change["resource"])
		if !s.requireActiveSource(q, upload.project, resource["sourceId"]) {
			return nil
		}
		current := s.resource(q, upload.project, upload.resource)
		target := resource
		if current != nil {
			target = current
		}
		access := s.requireAccess(q, user, upload.project, target, "publish", current == nil)
		if flag(resource["deleted"]) && !q.Require(deleteAllowed(s.projectAccess(q, upload.project, user), access),
			http.StatusForbidden, "Only the Owner or an Admin with write access can delete shared content") {
			return nil
		}
		if !s.validateTeamSessionPublication(q, user, change, current, resource, false) {
			return nil
		}
		s.verifyFiles(q, upload.project, user, array(resource["files"]))
		s.refuseCredentials(q, upload.project, resource)
		pending := number(q.One("select count(*) as size from orka.intake where project_id=$1 and status='queued'", upload.project)["size"])
		if !q.RequireCode(pending < intakeQueueLimit, http.StatusTooManyRequests, "intake_queue_full", "Project upload queue is full. Try again soon.") {
			return nil
		}
		name := text(q.One("select coalesce(private_name,name) as name from orka.devices where id=$1 and owner=$2", upload.device, user)["name"])
		return q.One(`insert into orka.intake(author,project_id,request_id,audience,resource_id,kind,base_revision,request_hash,
			via_kind,via_id,via_client,status,created_at,decided_at,next_attempt_at,input,protocol)
			values($1,$2,$3,'team',$4,$5,$6,$7,'device',$8,nullif($9,''),'queued',clock_timestamp(),clock_timestamp(),now(),$10,$11)
			returning `+intakeSummary, user, upload.project, upload.id, upload.resource, upload.kind, upload.base, upload.hash,
			upload.device, shortenUTF16(name, syncClientLimit), input, intakeQueueProtocol)
	})
}

// Select each project's first job before checking when it can run. A backoff
// keeps later changes for that project in order and leaves other projects free.
// Lock the project before its job, following the ordering in direct uploads.
const nextIntakeJob = `select i.id from orka.intake i join orka.projects p on p.id=i.project_id
	where i.status='queued' and i.next_attempt_at<=now() and not exists (
		select 1 from orka.intake older where older.project_id=i.project_id and older.status='queued'
		and (older.created_at,older.id)<(i.created_at,i.id))
	order by i.next_attempt_at,i.created_at,i.id limit 1 for update of p skip locked`

func (s *Store) workIntake(ctx context.Context) {
	timer := time.NewTicker(time.Second)
	defer timer.Stop()
	for ctx.Err() == nil {
		for range intakeQueueBatch {
			worked, err := s.processIntake(ctx)
			if err != nil && ctx.Err() == nil {
				log.Print("intake_queue_pending")
			}
			if err != nil || !worked || ctx.Err() != nil {
				break
			}
		}
		select {
		case <-ctx.Done():
			return
		case <-timer.C:
		}
	}
}

// A worker crash before commit leaves the upload available. The project
// mutation and its final receipt commit together in the same transaction.
func (s *Store) processIntake(ctx context.Context) (bool, error) {
	worked, err := s.transaction(ctx, func(q *Queries) any {
		claim := q.One(nextIntakeJob)
		if claim == nil {
			// A purged project has no row to claim. Settle its remaining queued
			// uploads without retaining their manifests.
			lost := q.One(`select i.id from orka.intake i where i.status='queued'
				and not exists(select 1 from orka.projects p where p.id=i.project_id)
				order by i.created_at,i.id limit 1 for update of i skip locked`)
			if lost != nil {
				finishIntake(q, text(lost["id"]), intakeOutcome{status: intakeRejected, reason: string(deniedProjectDeleted)})
			}
			return lost != nil
		}
		job := q.One(`select id,author,project_id,request_id,request_hash,via_id,input,protocol,attempts
			from orka.intake where id=$1 and status='queued' for update`, claim["id"])
		if job == nil {
			return false
		}
		id, attempts := text(job["id"]), number(job["attempts"])+1
		err := s.attemptIntake(q, job)
		if err == nil {
			return true
		}
		if reason, secret, permanent := intakeFailure(err); permanent {
			finishIntake(q, id, intakeOutcome{status: intakeRejected, reason: reason, secretKind: secret})
		} else if attempts >= intakeQueueAttempts {
			finishIntake(q, id, intakeOutcome{status: intakeRejected, reason: "intake_retries_exhausted"})
		} else {
			q.Exec(`update orka.intake set attempts=$2,next_attempt_at=now()+($3::integer*interval '1 second') where id=$1`, id, attempts, 1<<attempts)
		}
		return true
	})
	return flag(worked), err
}

// A savepoint rolls back any partial mutation before the outer transaction
// records a refusal or retry. Only successful changes contribute signals.
func (s *Store) attemptIntake(q *Queries, job Object) error {
	if number(job["protocol"]) != intakeQueueProtocol {
		return &HTTPError{Status: http.StatusBadRequest, Code: "unsupported_intake_protocol"}
	}
	input := object(job["input"])
	validated, err := ValidateContract("change", input["change"])
	if err != nil {
		return err
	}
	change := object(validated)
	if change["projectId"] != job["project_id"] || change["id"] != job["request_id"] || change["deviceId"] != job["via_id"] || Hash(change) != job["request_hash"] {
		return &HTTPError{Status: http.StatusBadRequest, Code: "invalid_intake_manifest"}
	}
	user, id := text(job["author"]), text(job["id"])
	attempt, err := q.db.(pgx.Tx).Begin(q.ctx)
	if err != nil {
		return err
	}
	defer attempt.Rollback(q.ctx)

	work := &Queries{ctx: q.ctx, db: attempt}
	work.Exec("set local lock_timeout='3s'")
	work.Exec("set local statement_timeout='15s'")
	syncDevice(work, user, text(job["via_id"]))
	options := ChangeOptions{memoryEdit: memoryEditTime{ms: number(input["editedAtMs"]), preferNewest: flag(input["preferNewest"])}, DropUnchanged: true, MergeSkills: true, ProcessingIntake: id}
	receipt := s.change(work, user, change, options)
	if work.Require(receipt != nil, http.StatusInternalServerError, "Intake completion has no receipt") {
		finishIntake(work, id, changeOutcome(work, change, receipt))
	}
	for i := 0; i < len(work.memoryChanges) && work.err == nil; i++ {
		s.reconcileMemoryHolds(work, work.memoryChanges[i])
	}
	if work.err != nil {
		if err := attempt.Rollback(q.ctx); err != nil {
			q.Check(err)
		}
		if len(work.shadowEpisodes) > 0 {
			s.memoryShadow.rolledBack.Add(uint64(len(work.shadowEpisodes)))
		}
		return work.err
	}
	if err := attempt.Commit(q.ctx); err != nil {
		q.Check(err)
		return err
	}
	q.productSignals = append(q.productSignals, work.productSignals...)
	q.shadowEpisodes = append(q.shadowEpisodes, work.shadowEpisodes...)
	return nil
}

func intakeFailure(err error) (reason, secret string, permanent bool) {
	failure, ok := errors.AsType[*HTTPError](err)
	if !ok || failure.Status >= 500 || failure.Status == http.StatusRequestTimeout || failure.Status == http.StatusTooManyRequests {
		return "", "", false
	}
	reason = failure.Code
	if reason == "" {
		switch failure.Status {
		case http.StatusForbidden, http.StatusUnauthorized:
			reason = "upload_forbidden"
		case http.StatusConflict:
			reason = "upload_conflict"
		default:
			reason = "invalid_upload"
		}
	}
	return reason, text(failure.Detail["secretKind"]), true
}

func finishIntake(q *Queries, id string, outcome intakeOutcome) {
	q.Exec(`update orka.intake set status=$2,reason=nullif($3,''),secret_kind=nullif($4,''),
		result_revision=nullif($5::bigint,0),review_request=nullif($6,'')::uuid,attempts=attempts+1,
		input=null,next_attempt_at=null,decided_at=clock_timestamp(),notify_device=via_id,ack_token=gen_random_uuid(),acknowledged_at=null
		where id=$1 and status='queued'`, id, outcome.status, outcome.reason, outcome.secretKind, outcome.revision, outcome.request)
}
