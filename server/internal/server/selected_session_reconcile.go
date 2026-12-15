package server

func (s *Store) reconcileSelectedSession(q *Queries, user string, input Object) Object {
	project, id, resourceID := text(input["projectId"]), text(input["id"]), text(input["resourceId"])
	// Both direct publication and governance submission take this project lock.
	q.One("select id from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	s.checkDevice(q, user, text(input["deviceId"]))

	// Approval is an accepted submission even before it has a publication receipt.
	// A later approval may leave both rows under the same request ID.
	review := q.One("select request_hash,payload,content from orka.review_requests where project_id=$1 and id=$2 and author=$3", project, id, user)
	if review != nil {
		request, content := object(review["payload"]), object(review["content"])
		original := object(content["change"])
		resource := object(original["resource"])
		if !q.Require(review["request_hash"] == input["reviewHash"] && request["type"] == "change" && request["resourceId"] == resourceID &&
			original["deviceId"] == input["deviceId"] && resource["kind"] == "session" && !flag(resource["deleted"]),
			409, "Request does not match the selected session") {
			return nil
		}
		p := s.projectAccess(q, project, user)
		if !q.Require(flag(p["governed"]), 409, "Activate resource permissions first") {
			return nil
		}
		current := s.resource(q, project, resourceID)
		target := current
		if target == nil {
			target = resource
		}
		s.requireAccess(q, user, project, target, "suggest", current == nil)
		if !q.Require(s.requestReadable(q, user, project, request, content), 403, "Request access denied") {
			return nil
		}
		if request["status"] == "pending" && (number(request["policyRevision"]) != number(p["policyRevision"]) ||
			number(request["baseRevision"]) != number(current["revision"])) {
			request = merge(request, Object{"status": "stale"})
		}
		switch request["status"] {
		case "pending":
			return Object{"status": "approval_required", "request": request}
		case "approved", "rejected", "stale":
			return Object{"status": "review_closed", "request": request}
		default:
			q.Require(false, 409, "Request does not match the selected session")
			return nil
		}
	}

	prior := q.One("select request_hash,payload from orka.receipts where project_id=$1 and author=$2 and id=$3", project, user, id)
	if prior == nil {
		return cancelSessionUpload(q, project, user, id, Object{
			"sessionUploadCancelled": true, "selectedSessionRequestHash": Hash(input),
		})
	}
	receipt := object(prior["payload"])
	if flag(receipt["sessionUploadCancelled"]) {
		if identity := receipt["selectedSessionRequestHash"]; !q.Require(identity == nil || identity == Hash(input),
			409, "Request does not match the selected session") {
			return nil
		}
		return Object{"status": "cancelled"}
	}
	if !q.Require(prior["request_hash"] == input["changeHash"], 409, "Request does not match the selected session") {
		return nil
	}
	event := object(receipt["event"])
	resource := object(event["resource"])
	status := "published"
	if flag(receipt["conflict"]) {
		status = "conflict"
		// A conflict receipt carries the attempted version in its candidate.
		for _, item := range array(event["conflicts"]) {
			if field(item, "id") == id {
				resource = object(field(item, "candidate"))
				break
			}
		}
	}
	if !q.Require(resource["kind"] == "session" && resource["resourceId"] == resourceID && !flag(resource["deleted"]),
		409, "Request does not match the selected session") {
		return nil
	}
	event = s.visibleEvent(q, user, project, event)
	if !q.Require(event != nil, 403, "Receipt access denied") {
		return nil
	}
	return Object{"status": status, "receipt": merge(receipt, Object{"event": event})}
}
