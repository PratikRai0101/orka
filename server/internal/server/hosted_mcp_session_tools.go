package server

import (
	"net/http"
	"strings"
)

func (a *API) hostedMCPSessionTool(r *http.Request, origin string, grant hostedMCPGrant, input Object) (any, error) {
	if !grant.allowsSessionTools() {
		return nil, &HTTPError{Status: 404, Message: "Session tool details are unavailable for this connection"}
	}
	revision, offset, valid := hostedMCPPageArguments(input)
	id := text(input["resourceId"])
	if !valid || revision <= 0 || !validUUID(id) {
		return nil, bad("Choose a session and its exact revision")
	}
	for key := range input {
		if !includes([]string{"audience", "projectId", "resourceId", "expectedRevision", "offset"}, key) {
			return nil, bad("Invalid session tool arguments")
		}
	}
	switch input["audience"] {
	case "personal":
		if !grant.personal || input["projectId"] != nil {
			return nil, &HTTPError{Status: 404, Message: "Personal session unavailable for this connection"}
		}
		return a.Store.read(r.Context(), func(q *Queries) any {
			if !q.Require(privateCloudMCPRead(q, grant.user), 404, "Personal session unavailable for this connection") {
				return nil
			}
			item := a.Store.privateCloudItem(q, grant.user, id, revision)
			if !q.Require(item != nil && item["kind"] == "session", 404, "Personal session unavailable") {
				return nil
			}
			var transcript cloudTranscript
			if !q.Require(decodeStrictJSON(jsonBytes(item["content"]), &transcript) && transcript.Format == cloudTranscriptFormat, 422, "Invalid readable session transcript") {
				return nil
			}
			return hostedMCPToolPage(q, &transcript, id, revision, offset)
		})
	case "team":
		project := strings.ToLower(text(input["projectId"]))
		if !validUUID(project) || !includes(grant.projects, project) {
			return nil, &HTTPError{Status: 404, Message: "Project unavailable for this connection"}
		}
		reader := Reader{a.Store, grant.user, origin}
		return reader.scoped(r.Context(), project, func(q *Queries) any {
			resource := reader.resource(q, project, id)
			if !q.Require(resource != nil && resource["kind"] == "session", 404, "Team session unavailable") ||
				!q.Require(number(resource["revision"]) == revision, 409, "Session changed. Read the current revision before retrying.") {
				return nil
			}
			if resource["sessionFormat"] != cloudTranscriptFormat {
				return hostedMCPToolPage(q, nil, id, revision, offset)
			}
			return hostedMCPToolPage(q, a.Store.readTeamSessionTranscript(q, resource), id, revision, offset)
		})
	default:
		return nil, bad("Choose the personal or team audience")
	}
}

func hostedMCPToolPage(q *Queries, transcript *cloudTranscript, id string, revision, offset int64) Object {
	tools := []Object{}
	var next any
	var seen int64
	if transcript != nil && transcript.IncludeToolCalls {
	pages:
		for turnIndex, turn := range transcript.Turns {
			for toolIndex, tool := range turn.Tools {
				if seen > offset {
					next = seen
					break pages
				}
				if seen == offset {
					tools = append(tools, Object{"turnIndex": turnIndex, "toolIndex": toolIndex, "name": tool.Name, "input": tool.Input, "output": tool.Output, "isError": tool.IsError})
				}
				seen++
			}
		}
	}
	if !q.Require(offset <= seen, 400, "Offset exceeds the number of recorded tool calls") {
		return nil
	}
	return Object{"resourceId": id, "revision": revision, "tools": tools, "offset": offset, "nextOffset": next}
}
