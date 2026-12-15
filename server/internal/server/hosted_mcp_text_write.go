package server

import (
	"context"
	"strings"
)

func (grant hostedMCPGrant) allowsPersonalTextWrite(name string) bool {
	_, allowed := grant.toolAccess(name)
	return !grant.agent && grant.personal && includes(grant.types, hostedMCPPrivateWritesType) && allowed
}

func (a *API) hostedMCPPersonalTextWrite(ctx context.Context, reader Reader, grant hostedMCPGrant, name string, input Object) (any, error) {
	if !grant.allowsPersonalTextWrite(name) {
		return nil, hostedMCPOnlyMeUnavailable()
	}
	for _, unsupported := range []string{"sourceId", "scope", "contextSources", "mirrorOf"} {
		if input[unsupported] != nil {
			return nil, bad("Repository and Team memory metadata only apply to Team writes")
		}
	}
	project := text(input["projectId"])
	upload := operationUpload(reader.User, name, input)
	upload.audience = audiencePersonal
	permitted := false
	result, err := a.Store.transaction(ctx, func(q *Queries) any {
		// Use the same account-first lock order as automatic Only me saves.
		// An account without saved preferences allows MCP access by default.
		q.Exec(`insert into orka.cloud_session_preferences(owner_id) values($1) on conflict do nothing`, grant.user)
		preferences := q.One(`select private_mcp_read from orka.cloud_session_preferences where owner_id=$1 for share`, grant.user)
		if !flag(preferences["private_mcp_read"]) {
			q.Check(hostedMCPOnlyMeUnavailable())
			return nil
		}
		q.One(`select id from orka.projects where id=$1 for update`, project)
		// Project access changes hold the same project lock. A revoked or
		// narrowed connection must not use a previously resolved grant.
		currentGrant := q.One(`select c.personal_cloud,c.data_types,`+hostedMCPActiveProjectIDs+` as projects
			from orka.hosted_mcp_connections c where c.id=$1 and c.user_id=$3 and c.revoked_at is null
			and c.access_expires_at>now() and c.expires_at>now() and c.write_access_hash=c.access_hash for share of c`,
			grant.connectionID, a.Settings.hostedMCP.projectIDs, grant.user)
		current := grant
		current.personal = flag(currentGrant["personal_cloud"])
		current.types = stringsOf(currentGrant["data_types"])
		current.projects = stringsOf(currentGrant["projects"])
		current.selfHostedTextWrite = current.selfHostedTextWrite && includes(current.types, hostedMCPSelfHostedTextConsent)
		if !current.allowsPersonalTextWrite(name) || !includes(current.projects, project) {
			q.Check(hostedMCPOnlyMeUnavailable())
			return nil
		}
		write := privateCloudWrite{
			ID: upload.resource, Kind: upload.kind, ProjectID: &project, ExpectedRevision: upload.base,
			Title: text(input["title"]), Content: jsonBytes(Object{"text": input["text"]}),
		}
		if !a.Store.privateSavingAllowed(q, grant.user, write, true) {
			return nil
		}
		permitted = true
		return reader.savePersonalText(q, name, input, upload, write)
	})
	if err != nil && permitted {
		a.Store.recordRefusal(ctx, grant.user, upload, err)
	}
	return result, err
}

func (r Reader) savePersonalText(q *Queries, name string, input Object, upload intakeUpload, write privateCloudWrite) any {
	item := q.One(`select kind,title,revision,project_id from orka.private_cloud_items where owner_id=$1 and id=$2 for update`, r.User, write.ID)
	live := item["title"] != nil && item["kind"] == write.Kind && text(item["project_id"]) == upload.project
	if name != "create_memory" && !q.Require(live, 404, "Only me item unavailable in this project") {
		return nil
	}
	if prior := r.priorOperation(q, input, name); prior != nil || q.Err() != nil {
		if prior != nil && q.Require(live, 404, "Only me item unavailable in this project") {
			return prior
		}
		return nil
	}
	if !q.RequireCode((name == "create_memory" && item == nil) || (live && number(item["revision"]) == write.ExpectedRevision),
		409, privateItemChanged, "Only me item changed; read the current revision before saving") {
		return nil
	}
	if write.Title == "" {
		write.Title = text(item["title"])
	}
	body := text(input["text"])
	if !q.Require(len(body) <= 1_000_000 && !strings.ContainsRune(body, 0), 413, "Text exceeds resource limit") {
		return nil
	}
	if kind := credentialKind(write.Title); kind != "" {
		q.Check(credentialRefusal(kind))
		return nil
	}
	write, plain, requiresPreference, err := validatedPrivateCloudWrite(jsonBytes(write))
	if !q.Check(err) {
		return nil
	}
	compressed, err := encodePrivateCloudContent(plain)
	if !q.Check(err) {
		return nil
	}
	metadata, outcome := r.Store.savePrivateCloudItem(q, r.User, write, plain, compressed, requiresPreference, true, write.ProjectID)
	if metadata == nil {
		return nil
	}
	receipt := r.Store.recordIntake(q, r.User, upload, outcome)
	return r.saveOperation(q, input, name, Object{"status": "saved", "audience": audiencePersonal, "item": metadata, "receipt": receipt})
}
