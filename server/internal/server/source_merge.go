package server

import "strings"

func (s *Store) mergeProjectSource(q *Queries, user string, input Object) any {
	project := text(input["projectId"])
	sourceID := strings.ToLower(text(input["sourceId"]))
	targetID := strings.ToLower(text(input["targetSourceId"]))
	q.One("select id from orka.projects where id=$1 for update", project)
	s.member(q, user, project)
	if !q.Require(q.One("select 1 from orka.members where project_id=$1 and user_id=$2 and role='owner'", project, user) != nil, 403, "Only project owners can merge source folders") {
		return nil
	}
	if !q.Require(sourceID != targetID, 400, "Choose a different source to merge into") {
		return nil
	}
	loadSource := func(id string) Object {
		return q.One(`select s.remote_key,s.removed_at,s.merged_into_source_id,r.repository
			from orka.project_sources s left join orka.source_repositories r on r.project_id=s.project_id and r.source_id=s.id
			where s.project_id=$1 and s.id=$2`, project, id)
	}
	source, target := loadSource(sourceID), loadSource(targetID)
	if !q.Require(source != nil && target != nil, 404, "Source folder does not belong to this project") {
		return nil
	}
	receipt := Object{"sourceId": sourceID, "mergedIntoSourceId": targetID}
	if text(source["merged_into_source_id"]) == targetID {
		return receipt
	}
	if !q.Require(source["removed_at"] == nil && target["removed_at"] == nil && source["merged_into_source_id"] == nil && target["merged_into_source_id"] == nil, 409, "Choose two active source folders") {
		return nil
	}
	if !q.Require(q.One("select 1 from orka.project_sources where project_id=$1 and merged_into_source_id=$2", project, sourceID) == nil, 409, "This source already contains merged history. Choose it as the destination.") {
		return nil
	}
	if !q.Require(sameMergeRepository(source, target), 409, "These source folders do not match the same linked GitHub repository") {
		return nil
	}
	// Keep the original source addressable for existing resources and pending
	// changes. The alias only groups their history with the destination.
	q.Exec("update orka.project_sources set merged_into_source_id=$3 where project_id=$1 and id=$2", project, sourceID, targetID)
	s.appendLog(q, project, Object{"action": "project.source_merged", "actor": user, "sourceId": sourceID, "targetSourceId": targetID}, true, nil)
	return receipt
}

func sameMergeRepository(source, target Object) bool {
	targetRepo := object(target["repository"])
	targetID := text(targetRepo["id"])
	if targetID == "" || text(targetRepo["cloneUrl"]) == "" {
		return false
	}
	if sourceID := text(field(source["repository"], "id")); sourceID != "" {
		return sourceID == targetID
	}
	pin := text(source["remote_key"])
	return pin != "" && githubRepositoryMatchesRemoteKey(targetRepo, pin)
}
