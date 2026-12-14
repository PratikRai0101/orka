package server

// Only a designated, readable source can authorize a write. Citations can
// corroborate a frozen alternative, but two ordinary notes can repeat a mistake.
func (s *Store) memoryCitationEvidence(q *Queries, project string, target, proposal, keep Object) (int, string) {
	var supported string
	proposalHash, keepHash := memoryFileHash(proposal), memoryFileHash(keep)
	var disputed map[string]bool
	for _, id := range stringsOf(proposal["contextSources"]) {
		citation := s.resource(q, project, id)
		if policyClass(citation) != "memory" || citation["sourceId"] != target["sourceId"] ||
			text(field(citation["memory"], "scope")) != text(field(target["memory"], "scope")) {
			continue
		}
		h := memoryFileHash(citation)
		if h == "" || h != proposalHash && h != keepHash {
			continue
		}
		if disputed == nil {
			disputed = map[string]bool{}
			for _, held := range s.contextHoldIDs(q, project) {
				disputed[held] = true
			}
		}
		if disputed[id] {
			continue
		}
		if supported != "" && h != supported {
			return 0, "conflicting_citations"
		}
		supported = h
	}
	if supported != "" {
		return 1, "corroborating_citation"
	}
	return 0, "no_verified_evidence"
}

func (s *Store) inspectMemoryHold(q *Queries, project string, request, content Object) Object {
	// The author's standing decides the evidence, whoever is asking.
	defer q.asAccount()()
	if !passiveMemory(request) || request["status"] == "reconciled" {
		return request
	}
	proposal, keep := object(content["resource"]), object(content["keepResource"])
	user := text(request["author"])
	target := s.resource(q, project, text(request["resourceId"]))
	score, reason := 0, "no_verified_evidence"
	var proof Object
	var alternative string
	// The project is locked. Recheck visibility of the frozen versions, active
	// source, and current repository/scope before consulting any linked bytes.
	if target != nil && target["sourceId"] == proposal["sourceId"] && !flag(target["deleted"]) &&
		text(field(target["memory"], "scope")) == text(field(proposal["memory"], "scope")) &&
		q.One("select 1 from orka.members where project_id=$1 and user_id=$2", project, user) != nil &&
		(target["sourceId"] == nil || q.One("select 1 from orka.project_sources where project_id=$1 and id=$2 and removed_at is null", project, target["sourceId"]) != nil) &&
		s.requestReadable(q, user, project, request, content) {
		targetHash := memoryFileHash(target)
		mirror := text(field(proposal["memory"], "mirrorOf"))
		if mirror == "" && !flag(target[memoryTimeDerived]) && targetHash != "" && targetHash == memoryFileHash(proposal) && number(target["revision"]) > number(request["baseRevision"]) {
			// A publisher already accepted these exact bytes on the original target.
			proof, alternative, reason = target, "proposal", "accepted_target_revision"
		} else if mirror != "" {
			source := s.memoryMirrorSource(q, user, project, target, proposal)
			if source != nil {
				proof, alternative = s.verifyHeldMirror(q, project, user, request, content, source, target)
				switch {
				case proof != nil:
					reason = "verified_source_revision"
					if alternative == "combined" {
						reason = "verified_source_and_target"
					}
				case memoryFileHash(source) == memoryFileHash(keep) || memoryFileHash(source) == memoryFileHash(proposal):
					score, reason = 1, "source_matches_without_proof"
				}
			}
		} else {
			score, reason = s.memoryCitationEvidence(q, project, target, proposal, keep)
		}
	}
	fields := Object{"evidenceScore": score, "evidenceReason": reason}
	if proof != nil {
		// Clearing a hold can make this resource usable as evidence elsewhere,
		// even when the confirmed bytes were already the current version.
		q.memoryChanges = append(q.memoryChanges, target)
		fields = Object{"evidenceScore": 2, "evidenceReason": reason, "status": "reconciled", "resolvedByResource": proof["resourceId"], "resolvedByRevision": proof["revision"], "resolvedAlternative": alternative}
	} else if request["evidenceScore"] != nil && number(request["evidenceScore"]) == int64(score) && request["evidenceReason"] == reason {
		return request
	}
	q.Exec("update orka.review_requests set payload=payload || $3::jsonb where project_id=$1 and id=$2", project, request["id"], fields)
	if proof != nil {
		// Evidence decided the held upload: its receipt shows the version that holds now.
		revision := number(s.resource(q, project, text(request["resourceId"]))["revision"])
		settleIntake(q, user, project, text(request["id"]), memoryHoldOutcome(fields, text(request["id"]), revision))
	}
	return merge(request, fields)
}

// Find the qualifying publication of the current bytes. A rename can preserve
// an earlier confirmation, but does not reaffirm file content by itself.
func (s *Store) confirmedSourceRevision(q *Queries, project string, head Object, floor int64) Object {
	if floor <= 0 || number(head["revision"]) <= floor {
		return nil
	}
	candidate := head
	for _, row := range q.Rows("select payload from orka.snapshots where project_id=$1 and resource_id=$2 and revision<$3 order by revision desc limit 16", project, head["resourceId"], head["revision"]) {
		previous := object(row["payload"])
		if number(candidate["revision"]) <= floor || memoryFileHash(previous) == "" || previous["sourceId"] != head["sourceId"] ||
			text(field(previous["memory"], "scope")) != text(field(head["memory"], "scope")) {
			break
		}
		if memoryFileHash(previous) != memoryFileHash(candidate) {
			if flag(candidate[memoryTimeDerived]) {
				return nil
			}
			return candidate
		}
		if !flag(candidate[memoryTimeDerived]) && Hash(resourceInputOnly(previous)) == Hash(resourceInputOnly(candidate)) && s.exactMemoryRepublication(q, project, previous, candidate) {
			return candidate
		}
		candidate = previous
	}
	return nil
}

// Identical snapshots can also result from a rejected or stale edit. Match the
// immutable input digest to an explicit exact re-publication against the previous
// revision. Missing devices or a different historical input remain inconclusive.
func (s *Store) exactMemoryRepublication(q *Queries, project string, previous, candidate Object) bool {
	receipt := q.One(`select id,request_hash from orka.receipts where project_id=$1 and author=$2 and
        (payload->'event'->>'revision')=($3::bigint)::text and payload->'event'->'resource'->>'kind'='memory' and not (payload ? 'memoryDecision') limit 1`,
		project, candidate["updatedBy"], number(candidate["revision"]))
	if receipt == nil {
		return false
	}
	change := Object{"version": 2, "projectId": project, "id": receipt["id"], "baseRevision": previous["revision"], "resource": resourceInputOnly(candidate)}
	for _, device := range q.Rows("select id from orka.devices where owner=$1 order by last_seen desc,id limit 16", candidate["updatedBy"]) {
		change["deviceId"] = device["id"]
		if Hash(change) == receipt["request_hash"] {
			return true
		}
	}
	return false
}

func (s *Store) verifyHeldMirror(q *Queries, project, user string, request, content, source, target Object) (Object, string) {
	if flag(content["suggestion"]) || s.access(q, user, project, target)["mode"] != "publish" {
		return nil, ""
	}
	sourceRevision, targetRevision := number(source["revision"]), number(target["revision"])
	pinned := targetRevision == number(request["baseRevision"])
	// The pre-score server froze the source head at upload time. If the target
	// is still pinned, its recorded binding can prove a source reaffirmation
	// that occurred between the target publication and the competing upload.
	attested := object(target["memorySource"])
	reaffirmed := pinned && attested["resourceId"] == source["resourceId"] &&
		number(attested["revision"]) > 0 && number(attested["revision"]) < targetRevision && sourceRevision > targetRevision
	floor := number(content["sourceRevision"])
	if reaffirmed {
		floor = targetRevision
	}
	proof := s.confirmedSourceRevision(q, project, source, floor)
	if proof == nil {
		return nil, ""
	}
	proposal, keep := object(content["resource"]), object(content["keepResource"])
	hash, current := memoryFileHash(source), memoryFileHash(target)
	if !pinned {
		// The target moved. Never overwrite it with a frozen upload. Independent
		// post-hold agreement can close a dispute already resolved on both sides.
		if targetRevision > number(request["baseRevision"]) && hash == current && memoryFileHash(keep) != "" && memoryFileHash(proposal) != "" &&
			attested["resourceId"] == source["resourceId"] && number(attested["revision"]) > 0 && number(attested["revision"]) <= sourceRevision {
			if hash == memoryFileHash(proposal) {
				return proof, "proposal"
			}
			if hash == memoryFileHash(keep) {
				return proof, "current"
			}
			accepted := s.memoryDecisionText(q, project, target)
			a, b := s.memoryDecisionText(q, project, keep), s.memoryDecisionText(q, project, proposal)
			if a != "" && b != "" && (accepted == bothTexts(a, b) || accepted == bothTexts(b, a)) {
				return proof, "combined"
			}
		}
		return nil, ""
	}
	if hash == current && hash == memoryFileHash(keep) {
		return proof, "current"
	}
	if hash != memoryFileHash(proposal) {
		return nil, ""
	}
	// Publish only the proved content against the frozen target revision.
	update := resourceInputOnly(target)
	files := array(update["files"])
	if len(files) != 1 {
		return nil, ""
	}
	file := object(files[0])
	update["files"] = []any{merge(file, Object{"hash": hash, "size": field(array(proposal["files"])[0], "size")})}
	update["contextSources"] = unique(append(stringsOf(update["contextSources"]), stringsOf(proposal["contextSources"])...))
	change := merge(object(content["change"]), Object{"id": newID(), "baseRevision": target["revision"], "resource": update})
	if !s.applyProvedMemory(q, user, change) {
		return nil, ""
	}
	return proof, "proposal"
}

// Changing a target, designated source or cited resource revisits its affected
// holds in the same transaction. Unrelated project publications do no inference.
func (s *Store) reconcileMemoryHolds(q *Queries, accepted Object) {
	project, id := text(accepted["projectId"]), text(accepted["resourceId"])
	for _, row := range q.Rows("select payload,content from orka.review_requests where project_id=$1 and "+openMemoryHold+" and (payload->>'resourceId'=$2 or content->'resource'->'memory'->>'mirrorOf'=$2 or content->'resource'->'contextSources' ? $2) order by (payload->>'resourceId'=$2) desc,id for update", project, id) {
		s.inspectMemoryHold(q, project, object(row["payload"]), object(row["content"]))
	}
}

// On upgrade, ordinary sync picks up a bounded page of old holds. Check for
// work before acquiring a writer lock so concurrent readers still share pulls.
func (s *Store) scoreLegacyMemoryHolds(q *Queries, user, project string) {
	const eligible = "project_id=$1 and " + openMemoryHold + " and not (payload ? 'evidenceScore')"
	if q.One("select 1 from orka.review_requests where "+eligible+" limit 1", project) == nil {
		return
	}
	q.Exec("select id from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	for _, row := range q.Rows("select payload,content from orka.review_requests where "+eligible+" order by id limit 16 for update", project) {
		s.inspectMemoryHold(q, project, object(row["payload"]), object(row["content"]))
	}
}
