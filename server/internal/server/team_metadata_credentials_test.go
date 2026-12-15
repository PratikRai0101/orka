package server

import (
	"net/http"
	"strings"
	"testing"
)

func TestHostedMCPRefusesAgentKeyInTeamMemoryTitle(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.enableAgentSeats()
	seat := field(f.agentSeatAction(f.alice, "create", Object{
		"name": "Release assistant", "knowledgeRole": "contributor", "requestId": newID(),
	}, 200)["seat"], "id")
	issued := f.agentSeatAction(f.alice, "issue-key", Object{"seatId": seat, "requestId": newID(), "write": true}, 200)
	credential := text(issued["credential"])
	if !agentSeatKeyPattern.MatchString(credential) {
		t.Fatal("the fixture did not issue an agent key")
	}

	id := newID()
	args := Object{"projectId": f.project, "requestId": id, "title": "Release note " + credential, "text": "Verify the release."}
	_, message, failed := f.tool(credential, "create_memory", args)
	if !failed || !strings.Contains(message, "a thencee credential") || strings.Contains(message, credential) {
		t.Fatal("a Team memory title containing an agent key was not safely refused")
	}
	if row := f.intake(text(seat), id); row["status"] != intakeRejected || row["reason"] != credentialDetected ||
		row["secret_kind"] != "thencee_credential" || strings.Contains(Canonical(row), credential) {
		t.Fatal("the refused memory did not produce a safe intake receipt")
	}
	if f.count("select count(*) from orka.resources where project_id=$1 and id=$2", f.project, id) != 0 {
		t.Fatal("the refused memory was published")
	}

	const title = "Password: rotate the thencee_agent_ key"
	args["title"] = title
	result, _, failed := f.tool(credential, "create_memory", args)
	if failed || result["status"] != "published" || field(field(field(result["receipt"], "event"), "resource"), "title") != title {
		t.Fatal("ordinary credential-related prose was not preserved on a corrected retry")
	}
}

func TestTeamPublicationRefusesCredentialsInMetadata(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	credential := secretSamples()["github_token"]
	memory := func(topic, scope string) Object {
		id := newID()
		return Object{"kind": "memory", "source": "shared", "resourceId": id, "logicalPath": "knowledge/" + id + ".md",
			"title": "Release note", "deleted": false, "memory": Object{"topic": topic, "scope": scope, "provider": "manual"},
			"files": []any{f.upload(f.alice, f.project, "content.md", "Verify the release.", 200)}}
	}
	skill := func(name, path string) Object {
		resource := cliResource("skill", newID(), f.upload(f.alice, f.project, "SKILL.md", "# Release checklist\n", 200))
		resource["logicalPath"] = name
		resource["files"] = append(array(resource["files"]), f.upload(f.alice, f.project, path, "Release checklist.", 200))
		return resource
	}
	session := cliResource("session", newID(), f.upload(f.alice, f.project, "session.jsonl", "{\"type\":\"user\"}\n", 200))
	session["title"] = "Release discussion " + credential
	headers := map[string]string{"Authorization": "Bearer " + f.alice}
	for _, item := range []struct {
		field    string
		resource Object
	}{
		{"memory topic", memory("Release "+credential, "docs")},
		{"memory scope", memory("Release", "docs/"+credential)},
		{"skill name", skill("release-"+credential, "notes.md")},
		{"skill file path", skill("release", "docs/"+credential+".md")},
		{"session title", session},
	} {
		change := cliChange(f.project, device, item.resource)
		response := f.request(http.MethodPost, "/v2/sync/push?intake=1", headers, string(jsonBytes(change)))
		if response.Code != http.StatusUnprocessableEntity || strings.Contains(response.Body.String(), credential) {
			t.Errorf("%s was not safely refused, status %d", item.field, response.Code)
			continue
		}
		refusal, err := decode(response.Body.Bytes())
		if err != nil || field(refusal, "code") != credentialDetected || field(refusal, "secretKind") != "github_token" {
			t.Errorf("%s did not use the credential refusal contract", item.field)
		}
	}
}
