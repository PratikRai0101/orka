//go:build orka_managed

package server

import (
	"testing"
	"time"
)

func TestManagedMetricsAdminTeamAdoption(t *testing.T) {
	now := time.Date(2026, 12, 10, 12, 0, 0, 0, time.UTC)
	h := newMetricsTestHarness(t, now)
	alice, internalUser := newID(), newID()
	project := newID()
	hostedClient, hostedConn := newID(), newID()

	h.exec("insert into orka.env_profiles(user_id,label,email) values($1,'Alice','alice@beta.test'),($2,'Staff','staff@internal.test')", alice, internalUser)
	h.exec("insert into orka.projects(id,name,created_by) values($1,'Existing project',$2)", project, alice)
	h.exec("insert into orka.inbox_messages(id,request_id,author_id,project_id,title,body,created_at) values($1,$2,$3,$4,'Handoff','Body',$5)", newID(), newID(), alice, project, now.Add(-24*time.Hour))
	h.exec("insert into orka.private_cloud_items(owner_id,id,revision,kind,title,encoding,content,content_bytes,content_hash) values($1,$2,1,'memory','Note','gzip-v1',E'\\\\x01',1,repeat('a',64))", alice, newID())
	h.exec("insert into orka.hosted_mcp_clients(id,registration_hash,name,redirect_uris) values($1,repeat('b',64),'Claude',array['https://claude.ai/cb'])", hostedClient)
	h.exec("insert into orka.hosted_mcp_connections(id,user_id,client_id,redirect_uri,project_ids,data_types,personal_cloud,access_hash,refresh_hash,access_expires_at,expires_at) values($1,$2,$3,'https://claude.ai/cb',array[]::uuid[],array['memory'],true,repeat('c',64),repeat('d',64),$4,$4)", hostedConn, alice, hostedClient, now.Add(24*time.Hour))

	h.exec("insert into orka.inbox_messages(id,request_id,author_id,project_id,title,body,created_at) values($1,$2,$3,$4,'Internal','Body',$5)", newID(), newID(), internalUser, project, now)
	h.exec("insert into orka.inbox_messages(id,request_id,author_id,project_id,title,body,created_at) values($1,$2,$3,$4,'Older','Body',$5)", newID(), newID(), alice, project, now.AddDate(0, 0, -15))

	got := h.fetch("window=14d").Teams
	want := (metricsTeamAdoption{InboxMessages: 1, InboxActiveUsers: 1, PrivateCloudUsers: 1, PrivateCloudItems: 1, HostedMCPUsers: 1})
	if got != want {
		t.Fatalf("expected existing adoption counts %+v, got %+v", want, got)
	}
	inclusive := h.fetch("window=14d&excludeInternal=0").Teams
	if inclusive.InboxMessages != 2 || inclusive.InboxActiveUsers != 2 {
		t.Fatalf("unexpected adoption with internal accounts included: %+v", inclusive)
	}
}
