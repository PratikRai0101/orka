package server

import (
	"context"
	"errors"
	"fmt"
	"log"
	"net/http"
	"slices"
	"strings"
	"time"
)

// Every upload path records a receipt for each item it handles: team pushes
// and selected sharing, suggestions, Hosted MCP and thencee writes, and Only
// me saves. A receipt says whether the item was kept, merged with a newer
// version, held, dropped or rejected, and what sent it. A client that sends
// ?intake=1 also gets the receipt in the answer and through its heartbeat, and
// its push of exactly what an item already holds is dropped.
const (
	intakeCapability = "intake"
	syncReceiptsPath = "/v2/sync/receipts"
	// Receipts read by ID, read since a time, handed to one heartbeat, and
	// listed by get_sync_status.
	intakeIDsLimit          = 100
	intakeListLimit         = 200
	intakeHeartbeatLimit    = 200
	intakeContributionLimit = 50
	// Cleanup deletes up to this many batches of 500 rows a minute.
	intakeCleanupBatches = 10
)

// intakeKinds are the kinds of item a receipt can name.
var intakeKinds = []string{"memory", "instructions", "plan", "skill", "session"}

// The outcomes of an upload, and why it was held or dropped. A rejected
// upload's reason is the code of the error that refused it.
const (
	intakeKept     = "kept"
	intakeMerged   = "merged"
	intakeHeld     = "held"
	intakeDropped  = "dropped"
	intakeRejected = "rejected"

	reasonUnchanged        = "unchanged"
	reasonReview           = "review"
	reasonMemoryHold       = "memory_hold"
	reasonConflict         = "conflict"
	reasonRejectedInReview = "rejected_in_review"
	reasonStaleInReview    = "stale_in_review"
	reasonSuperseded       = "superseded"
)

// intakeColumns reads a receipt as the protocol names its fields.
const intakeColumns = `id,case when audience='team' then request_id end as "requestId",project_id as "projectId",audience,resource_id as "resourceId",kind,status as outcome,reason,
	secret_kind as "secretKind",result_revision as revision,review_request as "reviewRequestId",via_kind,via_id,via_client,
	created_at as "createdAt",decided_at as "decidedAt"`

// intakeSummary is the part of a receipt an upload's answer carries.
const intakeSummary = "id,status as outcome,reason"

// intakeUpload is one item an upload path handled.
type intakeUpload struct {
	id, project, audience, resource, kind, hash string
	base                                        int64
	// device sent the upload. notify is set when its app asked for receipts.
	device string
	notify bool
}

type intakeOutcome struct {
	status, reason, secretKind, request string
	revision                            int64
}

// changeUpload describes a team change as an upload.
func changeUpload(input Object, notify bool) intakeUpload {
	resource := object(input["resource"])
	return intakeUpload{id: text(input["id"]), project: text(input["projectId"]), audience: audienceTeam, resource: text(resource["resourceId"]),
		kind: policyClass(resource), hash: Hash(input), base: number(input["baseRevision"]), device: text(input["deviceId"]), notify: notify}
}

// privateUpload describes an Only me save as an upload. A save has no request
// ID, so each one gets a receipt of its own.
func privateUpload(write privateCloudWrite, raw []byte, project string) intakeUpload {
	if project == "" && write.ProjectID != nil {
		project = *write.ProjectID
	}
	return intakeUpload{id: newID(), project: project, audience: audiencePersonal, resource: write.ID, kind: write.Kind,
		hash: bytesHash(raw), base: write.ExpectedRevision}
}

// changeOutcome reads what change decided from its receipt. An upload is
// merged when the files stored differ from the files it sent.
func changeOutcome(q *Queries, input, receipt Object) intakeOutcome {
	if receipt["outcome"] == intakeDropped {
		return intakeOutcome{status: intakeDropped, reason: text(receipt["reason"])}
	}
	event := object(receipt["event"])
	revision := number(event["revision"])
	if heldMemoryReceipt(receipt) {
		// Evidence can settle a hold in the transaction that made it.
		hold := q.One("select payload from orka.review_requests where project_id=$1 and id=$2", input["projectId"], input["id"])
		return memoryHoldOutcome(object(hold["payload"]), text(input["id"]), revision)
	}
	for _, conflict := range array(event["conflicts"]) {
		if field(conflict, "id") == input["id"] {
			return intakeOutcome{status: intakeHeld, reason: reasonConflict}
		}
	}
	resource := object(event["resource"])
	if !flag(resource["deleted"]) && Hash(resource["files"]) != Hash(field(input["resource"], "files")) {
		return intakeOutcome{status: intakeMerged, revision: revision}
	}
	return intakeOutcome{status: intakeKept, revision: revision}
}

// memoryHoldOutcome reads a held memory upload's outcome from its hold. Once
// evidence settles the hold, the upload was kept, merged with the current
// version, or superseded by it.
func memoryHoldOutcome(hold Object, request string, revision int64) intakeOutcome {
	switch hold["resolvedAlternative"] {
	case "proposal":
		return intakeOutcome{status: intakeKept, revision: revision}
	case "combined":
		return intakeOutcome{status: intakeMerged, revision: revision}
	case "current":
		return intakeOutcome{status: intakeDropped, reason: reasonSuperseded}
	}
	return intakeOutcome{status: intakeHeld, reason: reasonMemoryHold, request: request}
}

// submitOutcome reads a suggestion's outcome from the review request that
// governance submit answered with. A retry can find it decided.
func submitOutcome(request Object) intakeOutcome {
	id := text(request["id"])
	if flag(request["retained"]) {
		return memoryHoldOutcome(request, id, 0)
	}
	switch request["status"] {
	case "approved":
		return intakeOutcome{status: intakeKept}
	case "rejected":
		return intakeOutcome{status: intakeDropped, reason: reasonRejectedInReview}
	case "stale":
		return intakeOutcome{status: intakeDropped, reason: reasonStaleInReview}
	}
	return intakeOutcome{status: intakeHeld, reason: reasonReview, request: id}
}

// hostedMCPCallerKey holds the Hosted MCP grant a tool call runs for, so an
// upload the call makes names its connection.
type hostedMCPCallerKey struct{}

func withHostedMCPCaller(ctx context.Context, grant hostedMCPGrant) context.Context {
	return context.WithValue(ctx, hostedMCPCallerKey{}, &grant)
}

type intakeVia struct{ kind, id, parent, client string }

// uploadVia names what sent an upload for user: a thencee sign-in, a Hosted
// MCP connection, or a device. The Orka plugin's operations run as a device.
func uploadVia(q *Queries, user, device string) intakeVia {
	if cli := q.cliCaller(user); cli != nil {
		return intakeVia{kind: "cli", id: cli.credentialID, parent: cli.connectionID, client: cli.clientLabel}
	}
	if q.ctx != nil {
		if grant, _ := q.ctx.Value(hostedMCPCallerKey{}).(*hostedMCPGrant); grant != nil && strings.EqualFold(grant.user, user) {
			return intakeVia{kind: "mcp", id: grant.connectionID, client: grant.clientLabel}
		}
	}
	return intakeVia{kind: "device", id: device}
}

// recordIntake records what an upload path decided for an item and returns
// the receipt's summary. A later attempt with the same request ID replaces
// only a rejected or dropped attempt. Any other receipt is returned as it
// stands, and a held upload is settled by settleIntake.
func (s *Store) recordIntake(q *Queries, user string, upload intakeUpload, outcome intakeOutcome) Object {
	if q.err != nil {
		return nil
	}
	via := uploadVia(q, user, upload.device)
	if via.kind == "device" && via.id != "" {
		via.client = text(q.One("select coalesce(private_name,name) as name from orka.devices where id=$1 and owner=$2", via.id, user)["name"])
	}
	row := q.One(`insert into orka.intake(author,request_id,project_id,audience,resource_id,kind,base_revision,request_hash,via_kind,via_id,via_parent,
			via_client,status,reason,secret_kind,result_revision,review_request,notify_device)
		values($1,$2,nullif($3,'')::uuid,$4,$5,$6,$7,$8,$9,nullif($10,'')::uuid,nullif($11,'')::uuid,nullif($12,''),$13,nullif($14,''),nullif($15,''),nullif($16::bigint,0),nullif($17,'')::uuid,$18::uuid)
		on conflict(author,project_id,audience,request_id) do update set base_revision=excluded.base_revision,request_hash=excluded.request_hash,status=excluded.status,
			reason=excluded.reason,secret_kind=excluded.secret_kind,result_revision=excluded.result_revision,review_request=excluded.review_request,
			notify_device=coalesce(excluded.notify_device,orka.intake.notify_device),ack_token=gen_random_uuid(),acknowledged_at=null,decided_at=now()
		where orka.intake.status in ('rejected','dropped') and orka.intake.protocol is null
		returning `+intakeSummary,
		user, upload.id, upload.project, upload.audience, upload.resource, upload.kind, upload.base, upload.hash, via.kind, via.id, via.parent,
		shortenUTF16(via.client, syncClientLimit), outcome.status, outcome.reason, outcome.secretKind, outcome.revision, outcome.request, receiptDevice(upload, via))
	if row == nil {
		row = q.One("select "+intakeSummary+" from orka.intake where author=$1 and request_id=$2 and project_id is not distinct from nullif($3,'')::uuid and audience=$4", user, upload.id, upload.project, upload.audience)
	}
	return row
}

// receiptDevice is the device whose heartbeat collects an upload's receipts:
// the Orka app that sent it, when the app asked for them.
func receiptDevice(upload intakeUpload, via intakeVia) any {
	if upload.notify && via.kind == "device" && upload.device != "" {
		return upload.device
	}
	return nil
}

// askForReceipts hands an upload's receipt, and its later decisions, to the
// app that asked for them when another path recorded it: a selected share
// that becomes a suggestion is recorded by governance submit.
func askForReceipts(q *Queries, user string, upload intakeUpload) {
	if device := receiptDevice(upload, uploadVia(q, user, upload.device)); device != nil {
		q.Exec("update orka.intake set notify_device=$3 where author=$1 and request_id=$2 and notify_device is null and project_id=$4 and audience='team'", user, upload.id, device, upload.project)
	}
}

// recordChange records what change decided for a team upload and returns the
// receipt's summary.
func (s *Store) recordChange(q *Queries, user string, input, receipt Object, notify bool) Object {
	if receipt == nil || q.err != nil {
		return nil
	}
	return s.recordIntake(q, user, changeUpload(input, notify), changeOutcome(q, input, receipt))
}

// recordSubmit records a suggestion that governance submit answered with
// request, and returns the receipt's summary.
func (s *Store) recordSubmit(q *Queries, user string, change, request Object) Object {
	if request == nil || q.err != nil {
		return nil
	}
	return s.recordIntake(q, user, changeUpload(change, false), submitOutcome(request))
}

// latestIntake adds the current summary of an upload's receipt to an answer
// that a retry repeats, so it shows a decision made since.
func latestIntake(q *Queries, user, project, request string, result Object) Object {
	summary := q.One("select "+intakeSummary+" from orka.intake where author=$1 and project_id=$2 and request_id=$3 and audience='team'", user, project, request)
	if summary == nil {
		return result
	}
	return merge(result, Object{"receipt": merge(object(result["receipt"]), summary)})
}

// settleIntake records a later decision on a held upload: a review's, or the
// evidence that settled a memory hold. An app that asked for the receipt gets
// it again.
func settleIntake(q *Queries, author, project, request string, outcome intakeOutcome) {
	q.Exec(`update orka.intake set status=$4,reason=nullif($5,''),result_revision=nullif($6::bigint,0),decided_at=now(),
		ack_token=gen_random_uuid(),acknowledged_at=null
		where author=$1 and project_id=$2 and request_id=$3 and audience='team' and status='held'`,
		author, project, request, outcome.status, outcome.reason, outcome.revision)
}

// recordRefusal records a refused upload in a transaction of its own, since
// the upload's was rolled back. Only a refusal with a code is recorded, and for
// a team item only when the author is a member of its project. An Only me save
// that another of the author's machines changed first is held as a conflict.
func (s *Store) recordRefusal(ctx context.Context, user string, upload intakeUpload, err error) {
	failure, ok := errors.AsType[*HTTPError](err)
	// Some routes refuse before reading the input, so check what it names.
	if !ok || failure.Code == "" || failure.Status < 400 || failure.Status >= 500 || failure.Status == http.StatusUnauthorized ||
		!validUUID(upload.id) || !validUUID(upload.resource) || upload.project != "" && !validUUID(upload.project) || !slices.Contains(intakeKinds, upload.kind) {
		return
	}
	if !validUUID(upload.device) {
		upload.device = ""
	}
	outcome := intakeOutcome{status: intakeRejected, reason: failure.Code, secretKind: text(failure.Detail["secretKind"])}
	if failure.Code == privateItemChanged {
		outcome = intakeOutcome{status: intakeHeld, reason: reasonConflict}
	}
	_, failed := s.transaction(ctx, func(q *Queries) any {
		if upload.audience == audienceTeam && q.One("select 1 from orka.members where project_id=$1 and user_id=$2", upload.project, user) == nil {
			return nil
		}
		return s.recordIntake(q, user, upload, outcome)
	})
	if failed != nil {
		log.Print("intake_refusal_unrecorded")
	}
}

// intakeReceipts shapes rows read with intakeColumns as receipts.
func intakeReceipts(rows []Object) []Object {
	receipts := make([]Object, 0, len(rows))
	for _, row := range rows {
		receipt := Object{"via": Object{"kind": row["via_kind"], "id": row["via_id"], "client": row["via_client"]}}
		for name, value := range row {
			if !strings.HasPrefix(name, "via_") && ((name != "secretKind" && name != "requestId") || value != nil) {
				receipt[name] = value
			}
		}
		receipts = append(receipts, receipt)
	}
	return receipts
}

// intakeScope limits receipts to a connection's kinds and projects, starting
// at parameter next. Only me receipts need its Only me access, and a project
// narrows them to one project.
func intakeScope(next int, kinds, projects []string, personal bool, project string) (string, []any) {
	return fmt.Sprintf(` and kind=any($%d::text[]) and (audience='team' and project_id=any($%d::text[]::uuid[]) or audience='personal' and $%d::boolean)
		and ($%[4]d='' or project_id=nullif($%[4]d,'')::uuid)`, next, next+1, next+2, next+3), []any{kinds, projects, personal, project}
}

// deliverReceipts repeats decisions until their device acknowledges them.
// A decision's token changes when it is settled, so a delayed acknowledgement
// cannot hide a newer outcome.
func deliverReceipts(q *Queries, user, device string, acknowledgements []string) []Object {
	if len(acknowledgements) > 0 {
		q.Exec(`update orka.intake set acknowledged_at=now() where notify_device=$1 and author=$2 and acknowledged_at is null
			and ack_token=any($3::text[]::uuid[])`, device, user, acknowledgements)
	}
	return intakeReceipts(q.Rows(`select `+intakeColumns+`,ack_token as "ackToken" from orka.intake
		where notify_device=$1 and author=$2 and acknowledged_at is null and status<>'queued' order by decided_at,id limit $3`, device, user, intakeHeartbeatLimit))
}

// syncReceipts reads the caller's receipts by ID, or those decided after a
// time, oldest first. A receipt decided in the same millisecond as since can
// repeat. A thencee sign-in reads only its grant's projects and kinds.
func (a *API) syncReceipts(r *http.Request, user string) (any, error) {
	query := r.URL.Query()
	ids, since := query.Get("ids"), query.Get("since")
	sql, args := "select "+intakeColumns+" from orka.intake where author=$1", []any{user}
	if query.Get("intake") != intakeQueueQuery || cliGrantFrom(r.Context()) != nil {
		sql += " and status<>'queued'"
	}
	switch {
	case ids != "" && since == "":
		list := strings.Split(strings.ToLower(ids), ",")
		if len(list) > intakeIDsLimit || slices.ContainsFunc(list, func(id string) bool { return !validUUID(id) }) {
			return nil, bad("Choose up to 100 receipt IDs")
		}
		sql, args = sql+" and id=any($2::text[]::uuid[])", append(args, list)
	case since != "" && ids == "":
		after, err := time.Parse(time.RFC3339Nano, since)
		if err != nil {
			return nil, bad("Choose a time in RFC 3339 format")
		}
		sql, args = sql+" and decided_at>$2", append(args, after)
	default:
		return nil, bad("Choose receipts by ids or since")
	}
	if cli := cliGrantFrom(r.Context()); cli != nil {
		where, scope := intakeScope(3, cli.privateKinds(false), cli.projects, cli.personal, "")
		sql, args = sql+where, append(args, scope...)
	}
	return a.Store.read(r.Context(), func(q *Queries) any {
		return Object{"receipts": intakeReceipts(q.Rows(sql+fmt.Sprintf(" order by decided_at,id limit %d", intakeListLimit), args...))}
	})
}

// syncContributions lists the account's latest receipts, from any of its
// devices and connections, in the projects and kinds the connection can use.
func syncContributions(q *Queries, grant hostedMCPGrant, project string) Object {
	where, scope := intakeScope(2, grant.kinds(), grant.projects, grant.personal, project)
	rows := q.Rows("select "+intakeColumns+" from orka.intake where author=$1 and status<>'queued'"+where+
		fmt.Sprintf(" order by decided_at desc,id desc limit %d", intakeContributionLimit), append([]any{grant.user}, scope...)...)
	return Object{"available": true, "items": intakeReceipts(rows)}
}

// cleanupIntake deletes receipts decided more than 90 days ago.
func (s *Store) cleanupIntake(ctx context.Context) error {
	for range intakeCleanupBatches {
		var deleted int64
		_, err := s.transaction(ctx, func(q *Queries) any {
			deleted = q.Exec(`delete from orka.intake where id in (select id from orka.intake
				where status<>'queued' and decided_at<now()-interval '90 days' order by decided_at limit 500 for update skip locked)`)
			return nil
		})
		if err != nil || deleted < 500 {
			return err
		}
	}
	return nil
}
