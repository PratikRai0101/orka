package server

import (
	"fmt"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"testing"
)

func TestThenceePackageSetting(t *testing.T) {
	env := func(enabled, value string) map[string]string {
		return map[string]string{"PUBLIC_URL": "https://sync.example.test", "ORKA_HOSTED_MCP_ENABLED": enabled,
			"ORKA_HOSTED_MCP_REDIRECT_URIS": "https://agent.example.test/callback", "ORKA_THENCEE_PACKAGE": value}
	}
	for _, value := range []string{"", "thencee", "thencee@^0.2", "thencee@0.2.0-beta.1", "@thencee/cli@~0.2.1", "thencee@latest", "thencee@0.x"} {
		settings, err := SettingsFromEnv(env("true", value), false)
		if err != nil || settings.hostedMCP.thenceePackage != value {
			t.Fatalf("ORKA_THENCEE_PACKAGE=%q: %v %v", value, settings.hostedMCP, err)
		}
	}
	for _, value := range []string{"Thencee", "thencee@^0.2; id", "thencee@>=0.2", "thencee@0.2 || 0.3", "thencee@$(id)", "../thencee", "-y",
		"@thencee", "@thencee/", "https://example.test/thencee.tgz", "git+ssh://example.test/thencee.git", "thencee@", " thencee", "~thencee"} {
		if _, err := SettingsFromEnv(env("true", value), false); err == nil {
			t.Fatalf("accepted ORKA_THENCEE_PACKAGE=%q", value)
		}
	}
	if _, err := SettingsFromEnv(env("false", "thencee@^0.2"), false); err == nil {
		t.Fatal("accepted a thencee package without Hosted MCP")
	}
}

// The sync command asks thencee for JSON, so thencee never stops at a
// question, such as whether to allow a changed skill script.
func TestSyncCommand(t *testing.T) {
	const (
		server  = "https://api.example.test"
		user    = "0d6f3a2b-7c1e-4f5a-9b8c-1d2e3f4a5b6c"
		project = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f"
	)
	for _, test := range []struct {
		pkg, project string
		full         bool
		want         string
	}{
		{"thencee@^0.2", "", false, `npx -y "thencee@^0.2" sync --json --server ` + server + " --account " + user},
		{"thencee@^0.2", project, true, `npx -y "thencee@^0.2" sync --json --server ` + server + " --account " + user + " --project " + project + " --full"},
		{"@thencee/cli@0.2.1", project, false, "npx -y @thencee/cli@0.2.1 sync --json --server " + server + " --account " + user + " --project " + project},
		{"thencee", "", true, "npx -y thencee sync --json --server " + server + " --account " + user + " --full"},
	} {
		if command := syncCommand(test.pkg, server, user, test.project, test.full); command != test.want {
			t.Fatalf("%s with project %q and full %v: got %s, want %s", test.pkg, test.project, test.full, command, test.want)
		}
	}
}

// The instructions read thencee's JSON and leave held skill scripts to the
// user. What to do stays in the first 512 characters, because some clients
// keep only those.
func TestSyncInstructions(t *testing.T) {
	valid := func(instructions string) {
		t.Helper()
		answer := Object{"signalled": []any{}, "notSignalled": []any{}, "commandAvailable": false, "publishes": false, "instructions": instructions}
		if _, err := ValidateContract("syncToolResult", answer); err != nil {
			t.Fatalf("the instructions break the contract: %v", err)
		}
	}
	for _, signIn := range []bool{true, false} {
		instructions := syncInstructions(true, signIn)
		valid(instructions)
		first := []string{"Run `command`", "prints JSON", "`signalled`", "`held`", "`thencee approve <skill>` in their own terminal",
			"never approve them yourself", "`sign_in_required`"}
		if signIn {
			first = append(first, "call `create_cli_login` once", "Never paste a ticket into chat, files or commits.")
		} else {
			first = append(first, "can't sign thencee in")
		}
		prefix := instructions[:min(512, len(instructions))]
		for _, part := range first {
			if !strings.Contains(prefix, part) {
				t.Fatalf("sign-in %v: the first 512 characters leave out %q: %s", signIn, part, prefix)
			}
		}
		if !strings.Contains(instructions, "Exit code 4") || !strings.Contains(instructions, "`error.message`") ||
			!signIn && strings.Contains(instructions, "create_cli_login") {
			t.Fatalf("sign-in %v: %s", signIn, instructions)
		}
	}
	// Without a command there is no thencee output to read.
	none := syncInstructions(false, true)
	valid(none)
	if !strings.Contains(none, "no command") || strings.Contains(none, "JSON") || strings.Contains(none, "thencee approve") {
		t.Fatalf("without a command: %s", none)
	}
}

// syncTool calls the sync tool, checks its answer against the protocol and
// returns it with the tool's text.
func (f *cliFixture) syncTool(access string, args Object) (Object, string) {
	f.t.Helper()
	answer, message, failed := f.tool(access, hostedMCPSyncTool, args)
	if failed {
		f.t.Fatalf("sync failed: %s", message)
	}
	if _, err := ValidateContract("syncToolResult", answer); err != nil {
		f.t.Fatalf("sync answer breaks the contract: %v %v", answer, err)
	}
	if strings.Contains(message, cliTicketPrefix) || answer["ticket"] != nil {
		f.t.Fatal("sync returned a ticket")
	}
	return answer, message
}

func (f *cliFixture) toolError(access, name string, args Object) string {
	f.t.Helper()
	_, message, failed := f.tool(access, name, args)
	if !failed {
		f.t.Fatalf("%s %v succeeded", name, args)
	}
	return message
}

// toolNames lists the tools a connection sees.
func (f *cliFixture) toolNames(access string) []string {
	f.t.Helper()
	listed := f.call(http.MethodPost, hostedMCPPath, access, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 200)
	names := []string{}
	for _, tool := range array(field(listed["result"], "tools")) {
		names = append(names, text(field(tool, "name")))
	}
	return names
}

func signalledRequest(t *testing.T, answer Object, device string) string {
	t.Helper()
	for _, raw := range array(answer["signalled"]) {
		if field(raw, "executorId") == device {
			return text(field(raw, "requestId"))
		}
	}
	t.Fatalf("%s was not signalled: %v", device, answer)
	return ""
}

func TestHostedMCPSyncTool(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) { testHostedMCPSyncTool(t, newCLIFixture(t, mode)) })
	}
}

func testHostedMCPSyncTool(t *testing.T, f *cliFixture) {
	// A connection without write access keeps a read-only catalog.
	read, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	if includes(f.toolNames(read), hostedMCPSyncTool) {
		t.Fatal("a read-only connection lists sync")
	}
	refused := f.call(http.MethodPost, hostedMCPPath, read, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": Object{"name": hostedMCPSyncTool}}, 200)
	if field(refused["error"], "message") != "Tool unavailable for this Orka connection. Check the project's access and the connection's permissions." {
		t.Fatalf("a read-only connection called sync: %v", refused)
	}

	access, connection := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project, f.otherProject}, false, true)
	listed := f.call(http.MethodPost, hostedMCPPath, access, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 200)
	annotations := ""
	for _, tool := range array(field(listed["result"], "tools")) {
		if field(tool, "name") == hostedMCPSyncTool {
			annotations = Canonical(field(tool, "annotations"))
		}
	}
	if annotations != Canonical(Object{"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}) {
		t.Fatalf("sync annotations %s", annotations)
	}

	// Only this account's desktops that heartbeat are asked. An app too old to
	// heartbeat needs an update, and thencee and the plugin's device are never listed.
	studio, air, old, gone := f.desktop(f.alice, "Studio"), f.desktop(f.alice, "MacBook Air"), f.desktop(f.alice, "Old Mac"), f.desktop(f.alice, "Gone Mac")
	bobs := f.desktop(f.bob, "Bob's Mac")
	cli, thencee := f.signIn(access), newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": thencee, "name": "thencee on macOS", "platform": "macos"}, 200)
	plugin, err := f.store.transaction(t.Context(), func(q *Queries) any { return Reader{Store: f.store, User: f.alice}.operationDevice(q) })
	if err != nil {
		t.Fatal(err)
	}
	f.exec("update orka.devices set heartbeat_at=now() where id=any($1::text[]::uuid[])", []string{studio, bobs, thencee, text(plugin)})
	f.exec("update orka.devices set heartbeat_at=now()-interval '10 minutes' where id=$1", air)
	f.exec("update orka.devices set last_seen=now()-interval '3 days' where id=$1", gone)
	if f.count("select count(*) from orka.devices where id=$1 and kind='thencee'", thencee) != 1 || f.count("select count(*) from orka.devices where id=$1 and kind='desktop'", studio) != 1 {
		t.Fatal("device kinds were not recorded")
	}
	answer, _ := f.syncTool(access, nil)
	signalled := array(answer["signalled"])
	if len(signalled) != 1 || field(signalled[0], "name") != "Studio" || field(signalled[0], "platform") != "macos" || text(field(signalled[0], "lastHeartbeatAt")) == "" {
		t.Fatalf("signalled %v", signalled)
	}
	reasons := map[string]string{}
	for _, raw := range array(answer["notSignalled"]) {
		reasons[text(field(raw, "executorId"))] = text(field(raw, "reason"))
	}
	if len(reasons) != 2 || reasons[air] != "offline" || reasons[old] != "update_required" {
		t.Fatalf("not signalled %v", answer["notSignalled"])
	}
	projects := []string{f.project, f.otherProject}
	slices.Sort(projects)
	request := signalledRequest(t, answer, studio)
	if f.count(`select count(*) from orka.sync_requests where id=$1 and user_id=$2 and device_id=$3 and connection_id=$4 and project_ids=$5::text[]::uuid[]
		and not full_sync and expires_at>now()+interval '9 minutes' and expires_at<=now()+interval '10 minutes' and collected_at is null and outcome is null`,
		request, f.alice, studio, connection, projects) != 1 ||
		f.count("select count(*) from orka.sync_requests where user_id in ($1,$2) and id<>$3", f.alice, f.bob, request) != 0 {
		t.Fatal("the request was not stored for the online desktop only")
	}

	// An open request that covers the ask is returned. A broader one replaces
	// the open requests it covers, and a narrower one leaves them alone.
	for _, args := range []Object{nil, {"projectId": strings.ToUpper(f.project)}, {"full": false}} {
		if answer, _ := f.syncTool(access, args); signalledRequest(t, answer, studio) != request {
			t.Fatalf("%v created a second request", args)
		}
	}
	answer, _ = f.syncTool(access, Object{"full": true})
	full := signalledRequest(t, answer, studio)
	if full == request || f.count("select count(*) from orka.sync_requests where id=$1 and outcome='superseded' and completed_at is not null", request) != 1 {
		t.Fatal("a full sync did not replace the open request")
	}
	f.heartbeat(f.alice, Object{"deviceId": studio, "projects": []any{}}, 200)
	answer, _ = f.syncTool(access, Object{"projectId": f.project})
	first := signalledRequest(t, answer, studio)
	answer, _ = f.syncTool(access, Object{"projectId": f.otherProject})
	second := signalledRequest(t, answer, studio)
	if first == full || second == first || f.count("select count(*) from orka.sync_requests where id=any($1::text[]::uuid[]) and outcome is null", []string{full, first, second}) != 3 {
		t.Fatal("a narrower request replaced another")
	}
	answer, _ = f.syncTool(access, nil)
	if all := signalledRequest(t, answer, studio); f.count("select count(*) from orka.sync_requests where id=any($1::text[]::uuid[]) and outcome='superseded'", []string{first, second}) != 2 || all == first {
		t.Fatal("a request for every project did not replace the narrower ones")
	}
	// A request that isn't full never replaces a full one, even a narrower one.
	f.heartbeat(f.alice, Object{"deviceId": studio, "projects": []any{}}, 200)
	answer, _ = f.syncTool(access, Object{"projectId": f.project, "full": true})
	full = signalledRequest(t, answer, studio)
	answer, _ = f.syncTool(access, nil)
	if signalledRequest(t, answer, studio) == full || f.count("select count(*) from orka.sync_requests where id=$1 and outcome is null", full) != 1 {
		t.Fatal("a request that isn't full replaced a full one")
	}

	// A connection asks only for its own projects.
	narrow, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, true)
	if message := f.toolError(narrow, hostedMCPSyncTool, Object{"projectId": f.otherProject}); message != "Choose a projectId returned by list_projects" {
		t.Fatalf("a project outside the grant: %s", message)
	}
	for _, args := range []Object{{"projectId": "nope"}, {"full": "yes"}, {"device": studio}} {
		if message := f.toolError(narrow, hostedMCPSyncTool, args); message != "Invalid tool arguments. Check the tool schema." {
			t.Fatalf("%v: %s", args, message)
		}
	}
	f.exec("update orka.sync_requests set collected_at=now() where device_id=$1", studio)
	answer, _ = f.syncTool(narrow, nil)
	if f.count("select count(*) from orka.sync_requests where id=$1 and project_ids=$2::text[]::uuid[]", signalledRequest(t, answer, studio), []string{f.project}) != 1 {
		t.Fatal("a narrow connection asked for projects outside its grant")
	}
}

func TestHostedMCPSyncCommand(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin, hostedMCPCLIWrites}, []string{f.project, f.otherProject}, false, true)
	studio := f.desktop(f.alice, "Studio")
	f.exec("update orka.devices set heartbeat_at=now() where id=$1", studio)

	// GET /v2/instance names the package exactly while the tool offers a command.
	advertised := func() any {
		t.Helper()
		return field(f.call(http.MethodGet, "/v2/instance", "", nil, 200)["hostedMcpServer"], "thenceePackage")
	}
	// No command until the operator names a published thencee package.
	answer, message := f.syncTool(access, nil)
	if flag(answer["commandAvailable"]) || answer["command"] != nil || !strings.Contains(text(answer["instructions"]), "no command") || answer["publishes"] != "app_settings" ||
		advertised() != nil {
		t.Fatalf("without a package: %v", answer)
	}
	if decoded, err := decode([]byte(message)); err != nil || Canonical(decoded) != Canonical(answer) {
		t.Fatalf("the text is not the answer's JSON: %s", message)
	}
	// The sign-in command runs the same package as the sync command, so the
	// thencee that signs in is the one that syncs.
	login := func() string {
		t.Helper()
		answer, message, failed := f.tool(access, hostedMCPCLILoginTool, nil)
		ticket := text(answer["ticket"])
		if failed || !cliTicketPattern.MatchString(ticket) {
			t.Fatalf("create_cli_login failed: %s", message)
		}
		return strings.Replace(text(answer["command"]), ticket, "TICKET", 1)
	}
	if command := login(); command != "npx thencee login --server https://api.example.test --ticket TICKET" {
		t.Fatalf("sign-in command without a package: %s", command)
	}
	config := f.api.Settings.hostedMCP
	config.thenceePackage = "thencee@^0.2"
	// Double quotes keep a range literal in POSIX shells, PowerShell and cmd.exe.
	if command := login(); command != `npx -y "thencee@^0.2" login --server https://api.example.test --ticket TICKET` {
		t.Fatalf("sign-in command with a range: %s", command)
	}
	answer, _ = f.syncTool(access, Object{"projectId": f.project, "full": true})
	want := `npx -y "thencee@^0.2" sync --json --server https://api.example.test --account ` + f.alice + " --project " + f.project + " --full"
	instructions := text(answer["instructions"])
	if !flag(answer["commandAvailable"]) || answer["command"] != want || !strings.Contains(instructions, "call `create_cli_login` once") || advertised() != "thencee@^0.2" {
		t.Fatalf("with a package: %v", answer)
	}
	if prefix := instructions[:min(512, len(instructions))]; !strings.Contains(prefix, "Run `command`") || !strings.Contains(prefix, "`signalled`") {
		t.Fatalf("the first 512 characters leave out how to sync: %s", prefix)
	}
	config.thenceePackage = "@thencee/cli@0.2.1"
	if answer, _ = f.syncTool(access, nil); answer["command"] != "npx -y @thencee/cli@0.2.1 sync --json --server https://api.example.test --account "+f.alice {
		t.Fatalf("pinned package: %v", answer["command"])
	}
	if command := login(); command != "npx -y @thencee/cli@0.2.1 login --server https://api.example.test --ticket TICKET" {
		t.Fatalf("sign-in command with a pinned package: %s", command)
	}
	// A connection that can't sign thencee in says so instead of calling create_cli_login.
	narrow, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, true)
	if answer, _ = f.syncTool(narrow, nil); strings.Contains(text(answer["instructions"]), "create_cli_login") || !strings.Contains(text(answer["instructions"]), "can't sign thencee in") {
		t.Fatalf("instructions without sign-in: %v", answer["instructions"])
	}
	// thencee can't sign in while the server has CLI sign-in off.
	config.cliLogin = false
	if answer, _ = f.syncTool(narrow, nil); flag(answer["commandAvailable"]) || answer["command"] != nil || advertised() != nil {
		t.Fatalf("CLI sign-in off: %v", answer)
	}
	config.cliLogin = true

	// A sync publishes nothing only when the account is a consumer in every
	// requested project, or when no app was asked.
	f.exec("update orka.projects set knowledge_roles=true where id=$1", f.otherProject)
	if answer, _ = f.syncTool(access, Object{"projectId": f.otherProject}); answer["publishes"] != false {
		t.Fatalf("a consumer's sync publishes: %v", answer["publishes"])
	}
	if answer, _ = f.syncTool(access, Object{"projectId": f.project}); answer["publishes"] != "app_settings" {
		t.Fatalf("a sync without knowledge roles: %v", answer["publishes"])
	}
	if answer, _ = f.syncTool(access, nil); answer["publishes"] != "app_settings" {
		t.Fatalf("a sync without knowledge roles in one project and as a consumer in another: %v", answer["publishes"])
	}
	f.exec("update orka.projects set knowledge_roles=true where id=$1", f.project)
	if answer, _ = f.syncTool(access, nil); answer["publishes"] != "app_settings" {
		t.Fatalf("a contributor in one project and a consumer in another: %v", answer["publishes"])
	}
	f.exec("update orka.devices set heartbeat_at=now()-interval '1 hour' where id=$1", studio)
	if answer, _ = f.syncTool(access, Object{"projectId": f.project}); answer["publishes"] != false || len(array(answer["signalled"])) != 0 {
		t.Fatalf("nothing was signalled: %v", answer)
	}
}

func TestHostedMCPSyncRateLimit(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, connection := f.connect(f.alice, []string{"context"}, []string{f.project}, false, true)
	other, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, true)
	studio := f.desktop(f.alice, "Studio")
	f.exec("update orka.devices set heartbeat_at=now() where id=$1", studio)
	// 29 earlier calls in the last hour, each with its own requests.
	f.exec(`insert into orka.sync_requests(user_id,device_id,project_ids,connection_id,created_at,expires_at,collected_at)
		select $1,$2,'{}',$3,now()-make_interval(mins=>g),now(),now() from generate_series(1,29) g`, f.alice, studio, connection)
	f.exec(`insert into orka.sync_requests(user_id,device_id,project_ids,connection_id,created_at,expires_at,collected_at)
		values($1,$2,'{}',$3,now()-interval '61 minutes',now(),now())`, f.alice, studio, connection)
	f.syncTool(access, nil)
	f.exec("update orka.sync_requests set collected_at=now() where device_id=$1", studio)
	if message := f.toolError(access, hostedMCPSyncTool, nil); message != "Orka already asked your devices to sync. Check get_sync_status in a minute." {
		t.Fatalf("the 31st call: %s", message)
	}
	// The limit is per connection.
	f.syncTool(other, nil)
}

func (f *cliFixture) syncStatus(access string, args Object) Object {
	f.t.Helper()
	answer, message, failed := f.tool(access, hostedMCPSyncStatusTool, args)
	if failed {
		f.t.Fatalf("get_sync_status failed: %s", message)
	}
	if _, err := ValidateContract("syncStatusResult", answer); err != nil {
		f.t.Fatalf("status breaks the contract: %v %v", answer, err)
	}
	return answer
}

// sessionConflict stores a session with an open conflict for each candidate
// time and returns the session's ID.
func (f *cliFixture) sessionConflict(project, owner, title string, candidates ...string) string {
	f.t.Helper()
	id := newID()
	f.exec("insert into orka.resources values($1,$2,1,$3)", project, id, string(jsonBytes(Object{"resourceId": id, "projectId": project, "revision": 1,
		"kind": "session", "source": "codex", "logicalPath": "sessions/" + id + ".jsonl", "title": title, "files": []any{}, "deleted": false, "owner": owner})))
	for _, at := range candidates {
		conflict, candidate := newID(), Object{"kind": "session"}
		if at != "" {
			candidate["updatedAt"] = at
		}
		f.exec("insert into orka.conflicts(id,project_id,resource_id,payload) values($1,$2,$3,$4)", conflict, project, id,
			string(jsonBytes(Object{"id": conflict, "resourceId": id, "author": owner, "revision": 2, "candidate": candidate})))
	}
	return id
}

func byKey(items any, key string) map[string]Object {
	result := map[string]Object{}
	for _, item := range array(items) {
		result[text(field(item, key))] = object(item)
	}
	return result
}

func TestHostedMCPSyncStatus(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context", "sessions", hostedMCPCLILogin}, []string{f.project, f.otherProject}, false, false)
	listed := f.call(http.MethodPost, hostedMCPPath, access, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 200)
	if tool := byKey(field(listed["result"], "tools"), "name")[hostedMCPSyncStatusTool]; !flag(object(field(tool, "annotations"))["readOnlyHint"]) {
		t.Fatalf("get_sync_status is not read-only: %v", tool)
	}

	// Executors are this account's apps and thencee machines, never the
	// plugin's device. Each shows its latest run and its last 5 requests.
	studio := f.desktop(f.alice, "Studio")
	f.desktop(f.bob, "Bob's Mac")
	cli, thencee := f.signIn(access), newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": thencee, "name": "thencee on Linux", "platform": "linux"}, 200)
	if _, err := f.store.transaction(t.Context(), func(q *Queries) any { return Reader{Store: f.store, User: f.alice}.operationDevice(q) }); err != nil {
		t.Fatal(err)
	}
	run := Object{"finishedAt": "2026-12-10T09:59:30.000Z", "outcome": "synced", "trigger": "request", "projects": 2, "error": nil}
	f.heartbeat(f.alice, Object{"deviceId": studio, "projects": []any{}, "lastRun": run}, 200)
	f.call(http.MethodPost, syncReportPath, cli, Object{"deviceId": thencee, "outcome": "failed", "error": "The network is unavailable.",
		"projects": []any{Object{"projectId": f.project, "written": 0, "unchanged": 0, "held": 0, "failed": 1}}}, 200)
	requests := []string{}
	for age := 20; age > 13; age-- {
		requests = append(requests, f.syncRequest(f.alice, studio, "", []string{f.project}, strconv.Itoa(age)+" minutes"))
	}
	f.exec(`update orka.sync_requests set collected_at=created_at+interval '30 seconds',completed_at=created_at+interval '1 minute',outcome='failed',
		detail='{"error":"Disk full"}' where id=$1`, requests[6])

	status := f.syncStatus(access, nil)
	executors := byKey(status["executors"], "id")
	desktop, machine := executors[studio], executors[thencee]
	if len(executors) != 2 || desktop == nil || machine == nil {
		t.Fatalf("executors %v", status["executors"])
	}
	if desktop["kind"] != "desktop" || desktop["platform"] != "macos" || !flag(desktop["online"]) || text(desktop["lastHeartbeatAt"]) == "" || Canonical(desktop["lastRun"]) != Canonical(run) {
		t.Fatalf("desktop %v", desktop)
	}
	recent := array(desktop["requests"])
	if len(recent) != 5 || field(recent[0], "id") != requests[6] || field(recent[0], "outcome") != "failed" || field(recent[0], "error") != "Disk full" ||
		field(recent[4], "id") != requests[2] || field(recent[1], "collectedAt") != nil {
		t.Fatalf("desktop requests %v", recent)
	}
	if machine["kind"] != "thencee" || machine["platform"] != "linux" || flag(machine["online"]) || machine["lastHeartbeatAt"] != nil ||
		field(machine["lastRun"], "outcome") != "failed" || field(machine["lastRun"], "trigger") != "manual" || len(array(machine["requests"])) != 0 {
		t.Fatalf("thencee %v", machine)
	}
	// Nothing was uploaded yet, so there are no receipts.
	if field(status["contributions"], "available") != true || len(array(field(status["contributions"], "items"))) != 0 {
		t.Fatalf("contributions %v", status["contributions"])
	}

	// Each project shows the seat, open session conflicts the user can read,
	// pending reviews and held memories.
	f.exec("update orka.projects set governed=true where id=$1", f.project)
	review := newID()
	f.exec("insert into orka.review_requests values($1,$2,$3,$2::uuid::text,$4,'{}')", f.project, review, f.bob, Object{"id": review, "projectId": f.project,
		"author": f.bob, "type": "access", "title": "Memory access", "requestedClass": "memory", "status": "pending", "policyRevision": 0, "createdAt": stamp()})
	skill := newID()
	f.exec("insert into orka.review_requests values($1,$2,$3,$2::uuid::text,$4,'{}')", f.project, skill, f.bob, Object{"id": skill, "projectId": f.project,
		"author": f.bob, "type": "access", "title": "Skill access", "requestedClass": "skill", "status": "pending", "policyRevision": 0, "createdAt": stamp()})
	mine := f.sessionConflict(f.project, f.alice, "Release notes", "2026-12-10T08:00:00.000Z", "2026-12-10T07:00:00.000Z")
	theirs := f.sessionConflict(f.otherProject, f.bob, "Migration plan", "2026-12-10T09:00:00.000Z")
	closed := f.sessionConflict(f.project, f.alice, "Closed", "2026-12-10T06:00:00.000Z")
	f.exec("update orka.conflicts set resolved=true where resource_id=$1", closed)
	memory := newID()
	f.exec("insert into orka.resources values($1,$2,1,$3)", f.otherProject, memory, string(jsonBytes(Object{"resourceId": memory, "projectId": f.otherProject,
		"revision": 1, "kind": "memory", "source": "shared", "logicalPath": "knowledge/held.md", "title": "Held", "files": []any{}, "deleted": false, "owner": f.bob})))
	hold := newID()
	f.exec("insert into orka.review_requests values($1,$2,$3,$2::uuid::text,$4,$5)", f.otherProject, hold, f.bob, Object{"id": hold, "projectId": f.otherProject,
		"resourceId": memory, "author": f.bob, "decisionKind": memoryConflict, "status": "held", "title": "Held", "createdAt": stamp()},
		Object{"resource": Object{"kind": "memory", "resourceId": memory}})
	f.exec("update orka.projects set knowledge_roles=true where id=$1", f.otherProject)

	projects := byKey(f.syncStatus(access, nil)["projects"], "projectId")
	own, other := projects[f.project], projects[f.otherProject]
	if len(projects) != 2 || own["role"] != "owner" || own["knowledgeRole"] != nil || other["role"] != "member" || other["knowledgeRole"] != "consumer" {
		t.Fatalf("projects %v", projects)
	}
	conflicts := array(own["conflicts"])
	if len(conflicts) != 1 || field(conflicts[0], "resourceId") != mine || field(conflicts[0], "since") != "2026-12-10T07:00:00.000Z" ||
		!flag(field(conflicts[0], "canResolve")) || field(conflicts[0], "kind") != "session" || field(conflicts[0], "title") != "Release notes" {
		t.Fatalf("own conflicts %v", conflicts)
	}
	if conflicts = array(other["conflicts"]); len(conflicts) != 1 || field(conflicts[0], "resourceId") != theirs || flag(field(conflicts[0], "canResolve")) {
		t.Fatalf("other conflicts %v", conflicts)
	}
	reviews := array(own["reviews"])
	if len(reviews) != 1 || field(reviews[0], "requestId") != review || field(reviews[0], "status") != "pending" || !flag(field(reviews[0], "canReview")) {
		t.Fatalf("reviews %v", reviews)
	}
	if number(other["heldMemories"]) != 1 || number(own["heldMemories"]) != 0 || len(array(other["reviews"])) != 0 {
		t.Fatalf("held memories %v %v", own, other)
	}

	// A connection sees only its projects and the kinds it was granted.
	narrow, _ := f.connect(f.alice, []string{"skills"}, []string{f.project}, false, false)
	if message := f.toolError(narrow, hostedMCPSyncStatusTool, Object{"projectId": f.otherProject}); message != "Choose a projectId returned by list_projects" {
		t.Fatalf("a project outside the grant: %s", message)
	}
	if message := f.toolError(narrow, hostedMCPSyncStatusTool, Object{"full": true}); message != "Invalid tool arguments. Check the tool schema." {
		t.Fatalf("an unknown argument: %s", message)
	}
	projects = byKey(f.syncStatus(narrow, nil)["projects"], "projectId")
	if own = projects[f.project]; len(projects) != 1 || len(array(own["conflicts"])) != 0 || len(array(own["reviews"])) != 1 ||
		field(array(own["reviews"])[0], "requestId") != skill || number(own["heldMemories"]) != 0 {
		t.Fatalf("narrow connection %v", projects)
	}
}

// A device that collected a request and never reported on it ends it an hour
// later as timed_out. get_sync_status shows that, a late report doesn't change
// it, and the device takes the next request as usual.
func TestSyncRequestTimesOut(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, true)
	studio := f.desktop(f.alice, "Studio")
	beat := func(completed ...any) []any {
		t.Helper()
		body := Object{"deviceId": studio, "projects": []any{}}
		if completed != nil {
			body["completed"] = completed
		}
		return array(f.heartbeat(f.alice, body, 200)["requests"])
	}
	beat()
	answer, _ := f.syncTool(access, nil)
	request := signalledRequest(t, answer, studio)
	if collected := beat(); len(collected) != 1 || field(collected[0], "id") != request {
		t.Fatalf("collected %v", collected)
	}
	waiting := f.syncRequest(f.alice, studio, "", []string{f.project}, "59 minutes")
	f.exec("update orka.sync_requests set collected_at=created_at where id=$1", waiting)
	f.exec("update orka.sync_requests set collected_at=now()-interval '61 minutes' where id=$1", request)
	if err := f.store.cleanupSyncRequests(t.Context()); err != nil {
		t.Fatal(err)
	}
	if f.count("select count(*) from orka.sync_requests where id=$1 and outcome='timed_out' and completed_at is not null", request) != 1 ||
		f.count("select count(*) from orka.sync_requests where id=$1 and outcome is null and completed_at is null", waiting) != 1 {
		t.Fatal("cleanup didn't end the one request left unreported for an hour")
	}

	beat(Object{"requestId": request, "outcome": "synced"})
	requests := byKey(byKey(f.syncStatus(access, nil)["executors"], "id")[studio]["requests"], "id")
	if timedOut := requests[request]; timedOut["outcome"] != "timed_out" || timedOut["collectedAt"] == nil || timedOut["completedAt"] == nil {
		t.Fatalf("status %v", requests)
	}
	answer, _ = f.syncTool(access, nil)
	if next := signalledRequest(t, answer, studio); next == request || len(beat()) != 1 {
		t.Fatal("the device didn't take the next request")
	}
}

// get_sync_status lists the 20 oldest conflicts the user can read, however
// many older ones they can't.
func TestHostedMCPSyncStatusSkipsUnreadableConflicts(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"sessions"}, []string{f.otherProject}, false, false)
	f.exec("update orka.projects set governed=true where id=$1", f.otherProject)
	hidden := func(at string) {
		f.exec("insert into orka.resource_access values($1,$2,$3,jsonb_build_object('mode','hidden'))", f.otherProject,
			f.sessionConflict(f.otherProject, f.bob, "Hidden", at), f.alice)
	}
	readable := func(at string) string { return f.sessionConflict(f.otherProject, f.bob, "Readable", at) }
	at := func(minute int) string { return fmt.Sprintf("2026-12-10T%02d:%02d:00.000Z", 7+minute/60, minute%60) }
	listed := func() []string {
		t.Helper()
		ids := []string{}
		for _, conflict := range array(byKey(f.syncStatus(access, nil)["projects"], "projectId")[f.otherProject]["conflicts"]) {
			ids = append(ids, text(field(conflict, "resourceId")))
		}
		return ids
	}

	for minute := range 25 {
		hidden(at(minute))
	}
	want := []string{}
	for minute := 25; minute < 46; minute++ {
		want = append(want, readable(at(minute)))
	}
	if got := listed(); !slices.Equal(got, want[:20]) {
		t.Fatalf("listed %d conflicts: %v", len(got), got)
	}

	// The conflicts are read 100 at a time, and undated ones come last.
	f.exec("update orka.conflicts set resolved=true where project_id=$1", f.otherProject)
	for minute := range 95 {
		hidden(at(minute))
	}
	for range 10 {
		hidden("")
	}
	dated, undated := readable(at(200)), []string{readable(""), readable("")}
	slices.Sort(undated)
	if got := listed(); !slices.Equal(got, append([]string{dated}, undated...)) {
		t.Fatalf("listed across pages: %v", got)
	}
}
